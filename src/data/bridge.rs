//! Market-data bridge: the single seam every market pane reads through.
//!
//! Two sources feed the same four broadcast channels, chosen per request by
//! [`crate::data::local_market::MarketSource`]:
//!
//! - **Local**: the venue through ccxt — WebSocket subscriptions where this build
//!   has a socket adapter ([`crate::data::pro_stream`]), REST polling otherwise
//!   ([`crate::data::local_feed`]). This is what makes Guest Mode work with no
//!   backend.
//! - **Feed**: a declared custom feed ([`crate::data::feed_stream`]), by id.
//!
//! Either way the channels and their semantics are identical:
//! - `ticker`    → [`UnifiedTick`] stream (real-time price updates)
//! - `trades`    → [`UnifiedTick`] stream (may arrive as batches)
//! - `orderbook` → [`OrderBook`] snapshot stream
//! - `ohlcv`     → [`OhlcvCandle`] stream
//!
//! OHLCV history is fetched once (paged `fetch_ohlcv` locally, one request for a
//! feed) so the chart has more context than a snapshot; live candle updates then
//! merge on top. No market data comes from the CoinWatch backend: panes are served
//! by the shared hub or by the feed the operator declared.
//!
//! Dropping the handle cancels the supervision loop (a shared subscription or a
//! feed's own stream).
use std::sync::Arc;

use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::data::client::tokio_runtime;
use crate::data::local_market::{self, MarketRoute, MarketSource};
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::OrderBook;
use crate::data::tick::UnifiedTick;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Depth of the trade broadcast ring buffer.
pub(crate) const TICK_BROADCAST_CAPACITY: usize = 1024;

/// Depth of the order book broadcast ring buffer.
pub(crate) const OB_BROADCAST_CAPACITY: usize = 64;

/// Depth of the OHLCV broadcast ring buffer.
pub(crate) const OHLCV_BROADCAST_CAPACITY: usize = 64;

/// One ticker snapshot for a pane, as a JSON body.
///
/// Dispatches on the resolved source: the venue through ccxt, or the declared feed.
/// **Nothing here is metered** — no CoinWatch request is made, so
/// [`crate::data::credits::CreditStore`] is deliberately untouched on either path.
pub async fn fetch_ticker_snapshot(
    config: &BridgeConfig,
    module: &str,
) -> Option<serde_json::Value> {
    if let MarketRoute::Feed(id) = config.market_route() {
        let registry = crate::data::feed_sources::registry();
        let Some(spec) = registry.resolve(&id) else {
            warn!(
                "feed {id} is not declared in {}; no ticker snapshot for {module}",
                crate::data::feed_sources::config_path().display()
            );
            return None;
        };
        // Not metered: a declared feed is the operator's own endpoint, not CoinWatch,
        // so `CreditStore` is deliberately not touched on this path.
        return crate::data::feed_stream::fetch_ticker(spec, config)
            .await
            .map(|tick| {
                serde_json::json!({
                    "exchange": tick.exchange,
                    "symbol": tick.symbol,
                    "last": tick.price,
                    "price": tick.price,
                    "open": tick.open_24h,
                    "high": tick.high_24h,
                    "low": tick.low_24h,
                    "changePercent": tick.change_24h_percent,
                    "quoteVolume": tick.quote_volume_24h,
                    "timestamp": tick.timestamp_ms,
                    "source": "feed",
                })
            });
    }
    fetch_local_ticker_snapshot(config, module).await
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Runtime configuration for one market pane's bridge.
///
/// The same config drives either source: [`BridgeConfig::source`] decides whether
/// the venue through ccxt or a declared feed answers, and everything else (exchange,
/// symbol, product, timeframe, channel flags) means the same thing to both.
#[derive(Clone, Debug)]
pub struct BridgeConfig {
    /// Exchange ID (e.g. `"binance"`, `"binanceusdm"`).
    pub exchange: String,
    /// Trading pair symbol (e.g. `"BTC/USDT"`).
    pub symbol: String,
    /// Catalog product family (`spot`, `swap`, or `future`) advertised by the
    /// venue. `None` lets the venue infer it from the symbol.
    pub market_type: Option<String>,
    /// Use sandbox/testnet.
    pub sandbox: bool,
    /// Kline timeframe (e.g. `"1m"`, `"5m"`, `"1h"`).
    pub timeframe: String,
    /// Number of historical candles to fetch via REST on startup.
    pub ohlcv_limit: u32,
    /// Only subscribe to channels required by the owning dashboard pane.
    pub ticker: bool,
    pub trades: bool,
    pub orderbook: bool,
    pub kline: bool,
    pub fetch_history: bool,
    /// Trade snapshot size requested at subscribe time.
    pub trade_limit: u32,
    /// Request the trade snapshot from the current bar's open when connecting.
    pub trade_since_current_bar: bool,
    /// Order-book depth requested at subscribe time.
    pub orderbook_depth: u32,
    /// Market-data source for this bridge.
    ///
    /// Defaults to [`MarketSource::Auto`], which is the venue through ccxt (socket
    /// where this build has one, REST otherwise). `FINTER_MARKET_SOURCE=local` forces
    /// the venue and `feed:<id>` a declared feed; no value selects a backend relay.
    pub source: MarketSource,
}

impl BridgeConfig {
    pub fn default_dev(exchange: &str, symbol: &str) -> Self {
        Self {
            exchange: exchange.to_string(),
            symbol: symbol.to_string(),
            market_type: None,
            sandbox: false,
            timeframe: "1m".to_string(),
            ohlcv_limit: 500,
            ticker: true,
            trades: true,
            orderbook: true,
            kline: true,
            fetch_history: true,
            trade_limit: 100,
            trade_since_current_bar: false,
            orderbook_depth: 20,
            source: MarketSource::Auto,
        }
    }

    pub fn production(exchange: &str, symbol: &str) -> Self {
        Self::default_dev(exchange, symbol)
    }

    /// Where this bridge's market data comes from.
    ///
    /// [`MarketSource::Auto`] — the default — is the venue through ccxt, whether or
    /// not a backend origin is stored: the CoinWatch backend is not a market-data
    /// source. `feed:<id>` selects a declared feed.
    ///
    /// Resolved per request rather than stored, so a pane that outlives a settings
    /// change follows it on the next poll.
    pub fn market_route(&self) -> MarketRoute {
        match &self.source {
            // `Auto` is "whatever this process is configured to use": the settings
            // page can change the source without a restart, and a pane that kept the
            // default follows the new choice on its next route decision.
            MarketSource::Auto => local_market::route(),
            source => source.resolve(),
        }
    }

    /// Attach the catalog product family for a resolved execution/pane market.
    pub fn set_market_type(&mut self, market_type: crate::data::trade_store::DeskMarket) {
        self.market_type = Some(
            market_type
                .catalog_type(&self.exchange, &self.symbol)
                .to_string(),
        );
    }

    /// Attach the catalog product family the venue infers from the pair.
    pub fn set_inferred_market_type(&mut self) {
        self.market_type = Some(
            crate::data::products::infer_product(&self.exchange, &self.symbol, None)
                .as_str()
                .to_string(),
        );
    }

    /// Milliseconds in one bar of `timeframe`, used for paging and bar alignment.
    pub fn timeframe_to_ms(timeframe: &str) -> i64 {
        let mut num = 0;
        let mut unit = "";
        if let Some(idx) = timeframe.find(|c: char| c.is_alphabetic()) {
            let (n, u) = timeframe.split_at(idx);
            num = n.parse::<i64>().unwrap_or(1);
            unit = u;
        }
        match unit {
            "s" => num * 1000,
            "m" => num * 60 * 1000,
            "h" => num * 60 * 60 * 1000,
            "d" => num * 24 * 60 * 60 * 1000,
            "w" => num * 7 * 24 * 60 * 60 * 1000,
            "M" => num * 30 * 24 * 60 * 60 * 1000,
            _ => 60 * 1000, // fallback 1m
        }
    }
}

// ---------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------

/// Live handle to one pane's market data.
///
/// Dropping this releases the subscription: a local-route pane leaves its shared
/// market stream, and a feed pane cancels its own loop.
pub struct Bridge {
    source: BridgeSource,
}

/// Where this bridge's frames come from.
///
/// The local route is shared: every pane on the same market subscribes to one
/// [`crate::data::stream_hub::MarketStream`], so two panes see identical frames and the
/// venue sees one upstream. A declared feed keeps its own stream per bridge, because
/// each of those connections is one connection by design.
enum BridgeSource {
    /// The process-wide stream for this market (local ccxt).
    Shared(crate::data::stream_hub::HubHandle),
    /// A stream this bridge owns (a declared feed).
    Owned(OwnedStream),
}

struct OwnedStream {
    tick_sender: broadcast::Sender<Arc<UnifiedTick>>,
    trade_sender: broadcast::Sender<Arc<UnifiedTick>>,
    ob_sender: broadcast::Sender<Arc<OrderBook>>,
    ohlcv_sender: broadcast::Sender<Arc<Vec<OhlcvCandle>>>,
    /// Cached full OHLCV history — replayed to new subscribers immediately.
    last_ohlcv_history: Arc<std::sync::Mutex<Option<Arc<Vec<OhlcvCandle>>>>>,
    last_tick: Arc<std::sync::Mutex<Option<Arc<UnifiedTick>>>>,
    last_orderbook: Arc<std::sync::Mutex<Option<Arc<OrderBook>>>>,
    cancel_token: CancellationToken,
    _supervisor: JoinHandle<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let BridgeSource::Owned(owned) = &self.source {
            owned.cancel_token.cancel();
            info!("market bridge: supervision loop cancelled");
        }
    }
}

/// Owned form of [`MarketRoute`].
///
/// [`Bridge::start`] moves `config` into the supervision task, so the borrowed route
/// cannot be carried along; resolving it once here also freezes the choice for the
/// lifetime of the bridge, which is what a stream needs.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Dispatch {
    Local,
    Feed(String),
}

impl Dispatch {
    fn for_config(config: &BridgeConfig) -> Self {
        match config.market_route() {
            MarketRoute::Local => Dispatch::Local,
            MarketRoute::Feed(id) => Dispatch::Feed(id.to_string()),
        }
    }
}

impl Bridge {
    /// Start the market-data supervision loop for `config`.
    ///
    /// The route is decided once, here, from the config's [`MarketSource`]: a declared
    /// feed reconnects automatically on any disconnect, and the local path polls until
    /// the handle is dropped. Either way the returned handle owns the same four
    /// broadcast channels.
    pub fn start(config: BridgeConfig) -> anyhow::Result<Self> {
        let dispatch = Dispatch::for_config(&config);
        if dispatch == Dispatch::Local {
            // One upstream per market, every pane a subscriber: this is what keeps
            // two panes on the same pair identical and the venue's request rate flat.
            let channels = crate::data::stream_hub::channels_for(&config);
            let handle = crate::data::stream_hub::global().acquire(&config, channels);
            return Ok(Self {
                source: BridgeSource::Shared(handle),
            });
        }

        let (tick_sender, _) = broadcast::channel(TICK_BROADCAST_CAPACITY);
        let (trade_sender, _) = broadcast::channel(TICK_BROADCAST_CAPACITY);
        let (ob_sender, _) = broadcast::channel(OB_BROADCAST_CAPACITY);
        let (ohlcv_sender, _) = broadcast::channel(OHLCV_BROADCAST_CAPACITY);
        let cancel_token = CancellationToken::new();
        let last_ohlcv_history: Arc<std::sync::Mutex<Option<Arc<Vec<OhlcvCandle>>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let last_tick: Arc<std::sync::Mutex<Option<Arc<UnifiedTick>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let last_orderbook: Arc<std::sync::Mutex<Option<Arc<OrderBook>>>> =
            Arc::new(std::sync::Mutex::new(None));

        let tick_tx = tick_sender.clone();
        let trade_tx = trade_sender.clone();
        let ob_tx = ob_sender.clone();
        let ohlcv_tx = ohlcv_sender.clone();
        let token = cancel_token.clone();
        let history_cache = Arc::clone(&last_ohlcv_history);
        let tick_cache = Arc::clone(&last_tick);
        let ob_cache = Arc::clone(&last_orderbook);

        let supervisor = tokio_runtime().spawn(async move {
            match dispatch {
                // Handled before this task existed: the hub owns the local route.
                Dispatch::Local => {}
                Dispatch::Feed(id) => {
                    // A declared feed speaks FinTer's own frame contract, so it fills
                    // the same channels as the local source.
                    match crate::data::feed_sources::registry().resolve(&id) {
                        Some(spec) => {
                            crate::data::feed_stream::supervise(
                                crate::data::local_feed::PollContext {
                                    config,
                                    tick_tx,
                                    trade_tx,
                                    ob_tx,
                                    ohlcv_tx,
                                    history: history_cache,
                                    last_tick: tick_cache,
                                    last_book: ob_cache,
                                },
                                spec.clone(),
                                token,
                            )
                            .await;
                        }
                        None => {
                            warn!(
                                "market data source is feed:{id} but the feed file does not \
                                 declare it ({}); no market data will arrive",
                                crate::data::feed_sources::config_path().display()
                            );
                        }
                    }
                }
            }
        });

        Ok(Self {
            source: BridgeSource::Owned(OwnedStream {
                tick_sender,
                trade_sender,
                ob_sender,
                ohlcv_sender,
                last_ohlcv_history,
                last_tick,
                last_orderbook,
                cancel_token,
                _supervisor: supervisor,
            }),
        })
    }

    /// Subscribe to the trade tick stream.
    ///
    /// If a tick (e.g. from ticker snapshot) is already cached, it is replayed
    /// immediately so new subscribers do not miss the initial price — and on a shared
    /// stream it is the very frame the other panes already painted.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<UnifiedTick>> {
        match &self.source {
            BridgeSource::Shared(stream) => {
                // Asking for the ticker is also how a pane that started without it
                // joins the running stream.
                stream.ensure(crate::data::stream_hub::HubChannel::Ticker);
                stream.stream().subscribe_tick()
            }
            BridgeSource::Owned(owned) => {
                let rx = owned.tick_sender.subscribe();
                if let Some(tick) = owned.last_tick.lock().unwrap().clone() {
                    let _ = owned.tick_sender.send(tick);
                }
                rx
            }
        }
    }

    /// Return the most recently cached tick, if any.
    pub fn latest_tick(&self) -> Option<Arc<UnifiedTick>> {
        match &self.source {
            BridgeSource::Shared(stream) => stream.stream().latest_tick(),
            BridgeSource::Owned(owned) => owned.last_tick.lock().unwrap().clone(),
        }
    }

    /// Subscribe to actual executed market trades stream.
    pub fn subscribe_trades(&self) -> broadcast::Receiver<Arc<UnifiedTick>> {
        match &self.source {
            BridgeSource::Shared(stream) => {
                stream.ensure(crate::data::stream_hub::HubChannel::Trades);
                stream.stream().subscribe_trades()
            }
            BridgeSource::Owned(owned) => owned.trade_sender.subscribe(),
        }
    }

    /// Subscribe to the order book snapshot stream.
    ///
    /// If an order book snapshot is already cached, it is replayed immediately — and a
    /// pane that did not ask for the book at start joins the shared stream here, which
    /// is what makes "ask later" work without restarting anything else.
    pub fn subscribe_orderbook(&self) -> broadcast::Receiver<Arc<OrderBook>> {
        match &self.source {
            BridgeSource::Shared(stream) => {
                stream.ensure(crate::data::stream_hub::HubChannel::Orderbook);
                stream.stream().subscribe_orderbook()
            }
            BridgeSource::Owned(owned) => {
                let rx = owned.ob_sender.subscribe();
                if let Some(book) = owned.last_orderbook.lock().unwrap().clone() {
                    let _ = owned.ob_sender.send(book);
                }
                rx
            }
        }
    }

    /// Return the most recently cached orderbook, if any.
    pub fn latest_orderbook(&self) -> Option<Arc<OrderBook>> {
        match &self.source {
            BridgeSource::Shared(stream) => stream.stream().latest_orderbook(),
            BridgeSource::Owned(owned) => owned.last_orderbook.lock().unwrap().clone(),
        }
    }

    /// Subscribe to the OHLCV candle stream.
    ///
    /// If history is already cached, it is replayed immediately so the chart
    /// renders data without waiting for the next WS push.
    pub fn subscribe_ohlcv(&self) -> broadcast::Receiver<Arc<Vec<OhlcvCandle>>> {
        match &self.source {
            BridgeSource::Shared(stream) => {
                stream.ensure(stream.candle_channel());
                stream.stream().subscribe_ohlcv()
            }
            BridgeSource::Owned(owned) => {
                let rx = owned.ohlcv_sender.subscribe();
                if let Some(history) = owned.last_ohlcv_history.lock().unwrap().clone() {
                    info!(
                        "market bridge: replaying {} cached candles to new subscriber",
                        history.len()
                    );
                    match owned.ohlcv_sender.send(history) {
                        Ok(_) => info!("market bridge: cache replay successful"),
                        Err(e) => warn!("market bridge: cache replay failed: {}", e),
                    }
                } else {
                    info!("market bridge: no cached history yet — arrives with the first poll");
                }
                rx
            }
        }
    }

    /// Number of active trade tick subscribers.
    pub fn subscriber_count(&self) -> usize {
        match &self.source {
            BridgeSource::Shared(stream) => stream.stream().tick_receivers(),
            BridgeSource::Owned(owned) => owned.tick_sender.receiver_count(),
        }
    }
}

/// Lowercase a symbol and strip the separators exchanges disagree about.
pub(crate) fn normalize_symbol_key(symbol: &str) -> String {
    symbol
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

///
/// Field names are the ones ticker panes already read (`last`, `changePercent`,
/// `quoteVolume`, `open`, `high`, `low`, `timestamp`), so a caller needs no second
/// parsing path. Nothing here touches [`crate::data::credits::CreditStore`]: a venue
/// request FinTer makes itself is not a metered request.
async fn fetch_local_ticker_snapshot(
    config: &BridgeConfig,
    module: &str,
) -> Option<serde_json::Value> {
    let venue = local_market::Venue::new(
        &config.exchange,
        &config.symbol,
        crate::data::local_feed::product_for(config),
    );
    match local_market::ticker(venue).await {
        Ok(tick) => {
            debug!(
                "local market: ticker snapshot for {module} ({} {})",
                config.exchange, config.symbol
            );
            Some(serde_json::json!({
                "exchange": tick.exchange,
                "symbol": tick.symbol,
                "last": tick.price,
                "price": tick.price,
                "open": tick.open_24h,
                "high": tick.high_24h,
                "low": tick.low_24h,
                "changePercent": tick.change_24h_percent,
                "quoteVolume": tick.quote_volume_24h,
                "timestamp": tick.timestamp_ms,
                "source": "local",
            }))
        }
        Err(err) => {
            warn!(
                "local market: ticker snapshot for {module} ({} {}) failed: {err}",
                config.exchange, config.symbol
            );
            None
        }
    }
}

pub async fn fetch_ohlcv_history(
    config: &BridgeConfig,
    until: Option<i64>,
) -> anyhow::Result<Vec<OhlcvCandle>> {
    // Exhaustive on purpose: a route that does not name a source here would otherwise
    // be the one place a pane silently gets no history.
    if let MarketRoute::Feed(id) = config.market_route() {
        // A feed's history comes from its own `rest.ohlcv` template. When it has none
        // the error names both ways out, because the chart shows this text verbatim.
        let registry = crate::data::feed_sources::registry();
        let Some(spec) = registry.resolve(&id) else {
            anyhow::bail!(
                "feed {id} is not declared in {}",
                crate::data::feed_sources::config_path().display()
            );
        };
        return crate::data::feed_stream::fetch_history(spec, config, until).await;
    }
    // Nothing to page and nothing to meter: the window comes straight from the venue.
    // Two chart panes on the same pair and timeframe ask for the same bytes, so the page
    // is fetched once and shared.
    let venue = local_market::Venue::new(
        &config.exchange,
        &config.symbol,
        crate::data::local_feed::product_for(config),
    );
    crate::data::stream_hub::global()
        .history(config, until, || async move {
            local_market::candles(venue, &config.timeframe, config.ohlcv_limit, until).await
        })
        .await
}
