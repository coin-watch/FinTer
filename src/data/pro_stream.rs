//! Venue WebSockets through `ccxt-pro`: the `watch_*` source behind the bridge.
//!
//! [`crate::data::local_market`] answers REST requests; this module subscribes. It
//! fills the *same* broadcast senders and replay caches as
//! [`crate::data::local_feed`], so a pane cannot tell whether a tick arrived from a
//! poll or a push. `ccxt` (the REST crate) has no `watch_*` surface at all — the
//! socket venues live in `ccxt-pro`, which shares `ccxt-base` with it, so the unified
//! `Ticker` / `OrderBook` / `Trade` / `OHLCV` types here are the same types the REST
//! path maps.
//!
//! # One client per (venue, account type, channel)
//!
//! The typed `watch_*` methods take `&mut self` and resolve with the *next* update, so
//! one client object can only carry one outstanding subscription: sharing it between
//! the four channel loops would serialise them — the ticker would hold the lock until
//! its next trade and the book would starve. Each channel therefore owns its own
//! client (and its own socket), which is the granularity the binding can actually
//! multiplex. Clients are cached and reused for the life of the process.
//!
//! # Falling back is normal, failing is not
//!
//! Not every build compiles every venue's socket adapter, and a venue can refuse a
//! subscription at any time. Rather than leaving a pane empty, [`supervise`] hands the
//! whole pane to [`crate::data::local_feed::supervise`] — the REST pollers — in three
//! cases: the venue has no pro adapter in this build, the client cannot be created, or
//! one channel fails [`MAX_WATCH_FAILURES`] times in a row (with backoff and one
//! `warn`). The reverse never happens: a REST pane does not upgrade to a socket.
//!
//! # What is still REST
//!
//! Chart history and the symbol catalog stay REST (`fetch_ohlcv` paging and
//! `load_markets`): a socket only carries the forming candle, and symbols were never
//! pushed. The chart's bootstrap is therefore a REST request even when every live
//! update afterwards arrives over the socket.
//!
//! # Transport override
//!
//! `FINTER_MARKET_TRANSPORT=rest` forces the pollers even on a venue that has a socket
//! adapter; `ws` asks for the socket and silently keeps REST where the build has none.
//! Unset means "socket when the venue has it".

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ccxt::types::{OHLCV, OrderBook as CcxtOrderBook, Ticker as CcxtTicker, Trade as CcxtTrade};
use ccxt::{Config, Params};
use ccxt_pro::{TypedExchange as ProExchange, TypedExchangeExt as ProExchangeExt};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::data::bridge::BridgeConfig;
use crate::data::local_feed::{self, PollContext};
use crate::data::local_market::{self, Venue};
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::OrderBook;
use crate::data::products::MarketType;
use crate::data::tick::UnifiedTick;
use crate::data::trade_store::DeskMarket;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Environment variable that forces one transport for the local source.
///
/// `ws` (default where the venue has a socket adapter) or `rest`; anything else keeps
/// the default so a typo cannot disable live data.
pub const TRANSPORT_ENV: &str = "FINTER_MARKET_TRANSPORT";

/// Consecutive failed `watch_*` calls before the pane falls back to REST polling.
///
/// Three is enough to ride out one venue hiccup and a reconnect, and small enough that
/// a venue which simply does not implement a channel is detected in seconds instead of
/// leaving the pane stale.
pub(crate) const MAX_WATCH_FAILURES: u32 = 3;

/// Pause after a failed `watch_*` call, stretched by the shared backoff.
const RETRY_BASE: Duration = Duration::from_millis(500);

/// Socket timeout for creating a venue adapter.
const CONNECT_TIMEOUT_MS: i64 = 15_000;

/// Trade ids remembered to keep the tape exact across a reconnect replay.
const MAX_TRACKED_TRADES: usize = 8_192;

// ---------------------------------------------------------------------------
// Transport choice
// ---------------------------------------------------------------------------

/// How the local ccxt source delivers live updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transport {
    /// `watch_*` subscriptions in [`supervise`].
    Ws,
    /// The REST pollers in [`crate::data::local_feed`].
    Rest,
}

impl Transport {
    /// Parse a [`TRANSPORT_ENV`] value. `None` means "no explicit choice".
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ws" | "websocket" | "socket" => Some(Self::Ws),
            "rest" | "http" | "poll" => Some(Self::Rest),
            _ => None,
        }
    }

    /// The environment's choice, read once.
    ///
    /// Cached because the bridge asks on every start and `std::env::var` allocates;
    /// an unrecognised value keeps the default and says so once.
    pub(crate) fn configured() -> Option<Self> {
        static CHOICE: OnceLock<Option<Transport>> = OnceLock::new();
        *CHOICE.get_or_init(|| match std::env::var(TRANSPORT_ENV) {
            Ok(raw) if raw.trim().is_empty() => None,
            Ok(raw) => {
                let parsed = Transport::parse(&raw);
                if parsed.is_none() {
                    warn!(
                        "market transport `{}` is not one of ws|rest; using the default \
                         (websocket when the venue has one)",
                        raw.trim()
                    );
                }
                parsed
            }
            Err(_) => None,
        })
    }
}

/// Decide how a pane's live updates are delivered.
///
/// Pure over the forced choice and whether this build has a socket adapter for the
/// venue, so the matrix is testable without a build-time feature dance:
///
/// - `rest` forced → REST, even where a socket exists;
/// - `ws` forced → WS where the venue has one, REST where it does not (asking for a
///   transport the build cannot provide must not leave the pane empty);
/// - unset → WS where the venue has one, REST otherwise.
pub(crate) fn choose_transport(forced: Option<Transport>, pro_available: bool) -> Transport {
    match forced {
        Some(Transport::Rest) => Transport::Rest,
        Some(Transport::Ws) | None => {
            if pro_available {
                Transport::Ws
            } else {
                Transport::Rest
            }
        }
    }
}

/// True when this build can stream `exchange` over a socket.
///
/// Asks `ccxt-pro` itself, so the answer can never drift from the features Cargo
/// enabled: a venue whose `ccxt-pro/<venue>` feature is off has no adapter to build.
pub(crate) fn pro_available(exchange: &str) -> bool {
    let id = exchange.trim().to_ascii_lowercase();
    !id.is_empty() && ccxt_pro::from_id(&id, None).is_some()
}

// ---------------------------------------------------------------------------
// Client cache
// ---------------------------------------------------------------------------

/// Cache key: one socket client per (venue, ccxt account type, channel).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ProKey {
    exchange: String,
    account_type: &'static str,
    channel: Channel,
}

struct ProClient {
    exchange: String,
    account_type: &'static str,
    client: Box<dyn ProExchange>,
    markets_loaded: bool,
}

type ProHandle = Arc<tokio::sync::Mutex<ProClient>>;

static PRO_CLIENTS: OnceLock<Mutex<HashMap<ProKey, ProHandle>>> = OnceLock::new();

fn with_clients<T>(f: impl FnOnce(&mut HashMap<ProKey, ProHandle>) -> T) -> T {
    let mut cache = PRO_CLIENTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut cache)
}

/// The cached socket client for one (venue, account type, channel).
async fn client_for(
    exchange: &str,
    product: MarketType,
    channel: Channel,
) -> anyhow::Result<ProHandle> {
    let exchange = exchange.trim().to_ascii_lowercase();
    if exchange.is_empty() {
        anyhow::bail!("No exchange selected");
    }
    let account_type = DeskMarket::from_product(product).ccxt_type(&exchange);
    let key = ProKey {
        exchange: exchange.clone(),
        account_type,
        channel,
    };
    if let Some(handle) = with_clients(|cache| cache.get(&key).cloned()) {
        return Ok(handle);
    }
    let client = new_client(&exchange, account_type).ok_or_else(|| {
        anyhow::anyhow!(
            "{} has no websocket adapter in this build of ccxt-pro",
            exchange.to_uppercase()
        )
    })?;
    let created = Arc::new(tokio::sync::Mutex::new(ProClient {
        exchange: exchange.clone(),
        account_type,
        client,
        markets_loaded: false,
    }));
    Ok(with_clients(|cache| {
        cache.entry(key).or_insert(created).clone()
    }))
}

fn new_client(exchange: &str, account_type: &'static str) -> Option<Box<dyn ProExchange>> {
    let mut config = Config::new().timeout_ms(CONNECT_TIMEOUT_MS);
    // Same rule the REST client uses: a unified venue decides the market family from
    // `defaultType`, a dedicated derivative adapter already knows its own.
    if !DeskMarket::is_dedicated_futures_exchange(exchange) {
        config = config.option_str("defaultType", account_type);
    }
    ccxt_pro::from_id(exchange, config.into_option())
}

/// `load_markets` once per client: `watch_*` needs the unified symbol to exist.
async fn ensure_markets(entry: &mut ProClient) -> anyhow::Result<()> {
    if entry.markets_loaded && !entry.client.markets().is_empty() {
        return Ok(());
    }
    entry.client.load_markets(false).await;
    if entry.client.markets().is_empty() {
        anyhow::bail!(
            "{} ({}) returned no markets",
            entry.exchange.to_uppercase(),
            entry.account_type
        );
    }
    entry.markets_loaded = true;
    Ok(())
}

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

/// One subscription this module can carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Channel {
    Ticker,
    Trades,
    Orderbook,
    Ohlcv,
}

impl Channel {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Channel::Ticker => "ticker",
            Channel::Trades => "trades",
            Channel::Orderbook => "orderbook",
            Channel::Ohlcv => "ohlcv",
        }
    }
}

/// Channels this pane's flags ask for.
///
/// Mirrors [`local_feed::supervise`] exactly, so a WS pane and a REST pane cover the
/// same surface: the falling back pollers never add a channel the pane did not want.
pub(crate) fn channels_for(config: &BridgeConfig) -> Vec<Channel> {
    let mut channels = Vec::new();
    if config.ticker {
        channels.push(Channel::Ticker);
    }
    if config.orderbook {
        channels.push(Channel::Orderbook);
    }
    if config.trades {
        channels.push(Channel::Trades);
    }
    if config.kline || config.fetch_history {
        channels.push(Channel::Ohlcv);
    }
    channels
}

// ---------------------------------------------------------------------------
// Pure mapping helpers
// ---------------------------------------------------------------------------

/// Map one pushed ticker onto a tick, keeping the 24-hour statistics.
pub(crate) fn ticker_tick(
    exchange: &str,
    symbol: &str,
    ticker: &CcxtTicker,
) -> Option<UnifiedTick> {
    local_market::map_ticker(exchange, symbol, ticker)
}

/// Map one pushed book onto a snapshot, depth-limited and never empty.
///
/// The depth is applied here rather than at the venue: asking Binance for a limited
/// book subscribes to its truncated-depth stream, and ccxt then validates a checksum
/// computed over the *full* book against those few levels — every mismatch tears the
/// subscription down. Asking for the venue's own default book and trimming it keeps
/// the venue's integrity check meaningful and still hands the panel the depth it asked
/// for.
pub(crate) fn book_snapshot(
    exchange: &str,
    symbol: &str,
    book: &CcxtOrderBook,
    depth: usize,
) -> Option<OrderBook> {
    let mut mapped = local_market::map_order_book(exchange, symbol, book);
    if mapped.bids.is_empty() && mapped.asks.is_empty() {
        // Some venues open a subscription with an empty snapshot; publishing it would
        // blank a book that is still valid.
        return None;
    }
    if depth > 0 {
        mapped.bids.truncate(depth);
        mapped.asks.truncate(depth);
    }
    Some(mapped)
}

/// Map one pushed trade batch, keeping each fill once.
///
/// A socket only sends new fills, but several venues replay the last few on subscribe
/// (and a reconnect replays again), so the tape keeps the same bounded identity set the
/// REST poller uses.
pub(crate) fn trade_batch(
    exchange: &str,
    symbol: &str,
    trades: Vec<CcxtTrade>,
    seen: &mut HashSet<String>,
) -> Vec<UnifiedTick> {
    let mut fresh: Vec<UnifiedTick> = Vec::with_capacity(trades.len());
    let mut batch_keys: Vec<String> = Vec::with_capacity(trades.len());
    for trade in trades {
        let Some(tick) = local_market::map_trade(exchange, symbol, &trade) else {
            continue;
        };
        let key = local_feed::trade_key(&tick);
        if seen.insert(key.clone()) {
            fresh.push(tick);
        }
        batch_keys.push(key);
    }
    if seen.len() > MAX_TRACKED_TRADES {
        // Rebuild from this batch, never clear: the next batch overlaps it.
        local_feed::reset_seen_to_batch(seen, &batch_keys);
    }
    fresh
}

/// Map one pushed candle batch onto FinTer candles.
pub(crate) fn candle_batch(rows: &[OHLCV]) -> Vec<OhlcvCandle> {
    let mut candles: Vec<OhlcvCandle> = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(candle) = local_market::ohlcv_to_candle(row) {
            candles.push(candle);
        }
    }
    candles.sort_by_key(|candle| candle.timestamp);
    candles
}

/// True once a channel has failed often enough to give up on the socket.
pub(crate) fn should_hand_over(failures: u32) -> bool {
    failures >= MAX_WATCH_FAILURES
}

// ---------------------------------------------------------------------------
// Supervision
// ---------------------------------------------------------------------------

/// Run the socket provider for one bridge, falling back to REST when it cannot.
///
/// Returns only when the bridge is dropped or the pane has been handed to
/// [`local_feed::supervise`], which then runs until the same cancellation fires.
pub(crate) async fn supervise(ctx: PollContext, cancel: CancellationToken) {
    let transport = choose_transport(Transport::configured(), pro_available(&ctx.config.exchange));
    if transport == Transport::Rest {
        debug!(
            "local market: websocket unavailable for {} — polling instead",
            ctx.label()
        );
        local_feed::supervise(ctx, cancel).await;
        return;
    }

    let exchange = ctx.config.exchange.trim().to_ascii_lowercase();
    if !crate::data::exchange_balance::is_exchange_available(&exchange) {
        // The REST pollers already log this case; nothing here can subscribe either.
        local_feed::supervise(ctx, cancel).await;
        return;
    }

    info!(
        "local market: streaming {} over the venue socket [channels={:?}]",
        ctx.label(),
        channels_for(&ctx.config)
            .iter()
            .map(|channel| channel.as_str())
            .collect::<Vec<_>>()
    );

    match watch_all(&ctx, cancel.clone()).await {
        Ok(()) => {}
        Err(reason) => {
            warn!(
                "local market: {reason} — falling back to REST polling for {}",
                ctx.label()
            );
            local_feed::supervise(ctx, cancel).await;
        }
    }
}

/// Run every needed channel on its own task until one gives up or the pane is dropped.
async fn watch_all(ctx: &PollContext, cancel: CancellationToken) -> Result<(), String> {
    let channels = channels_for(&ctx.config);
    if channels.is_empty() {
        return Ok(());
    }

    let mut tasks: JoinSet<(Channel, anyhow::Result<()>)> = JoinSet::new();
    for channel in channels {
        let ctx = ctx.clone();
        let cancel = cancel.clone();
        tasks.spawn(async move {
            let result = watch_channel(&ctx, channel, &cancel).await;
            (channel, result)
        });
    }

    let mut failure: Option<String> = None;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            joined = tasks.join_next() => match joined {
                Some(Ok((channel, Ok(())))) => {
                    // A channel stops only when the pane is going away.
                    debug!("local market: {} socket closed", channel.as_str());
                    if tasks.is_empty() {
                        break;
                    }
                }
                Some(Ok((channel, Err(err)))) => {
                    failure = Some(format!("{} subscription failed: {err}", channel.as_str()));
                    break;
                }
                Some(Err(join)) => {
                    failure = Some(format!("subscription task failed: {join}"));
                    break;
                }
                None => break,
            }
        }
    }

    // Nothing of this pane may keep streaming once the decision is made: the pollers
    // take over the same channels, and two sources writing them would double prints.
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    match failure {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

/// One channel: resolve the symbol once, then loop on `watch_*` forever.
async fn watch_channel(
    ctx: &PollContext,
    channel: Channel,
    cancel: &CancellationToken,
) -> anyhow::Result<()> {
    let product = local_feed::product_for(&ctx.config);
    let handle = client_for(&ctx.config.exchange, product, channel).await?;
    let unified = {
        let mut entry = handle.lock().await;
        ensure_markets(&mut entry).await?;
        local_market::resolve_symbol(&entry.client.markets(), &ctx.config.symbol, product)
    };
    if unified.trim().is_empty() {
        anyhow::bail!("no symbol");
    }
    debug!(
        "local market: subscribing {} {} as {unified}",
        channel.as_str(),
        ctx.label()
    );

    if channel == Channel::Ohlcv {
        // A socket only carries the forming candle, so the history the chart needs on
        // attach still comes from REST — exactly like the poller's first pass.
        bootstrap_history(ctx, &unified).await;
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut failures: u32 = 0;
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        match watch_once(ctx, channel, &handle, &unified, &mut seen).await {
            Ok(()) => failures = 0,
            Err(err) => {
                failures = failures.saturating_add(1);
                if should_hand_over(failures) {
                    anyhow::bail!("{err} ({failures} consecutive failures)");
                }
                warn!(
                    "local market: {} socket for {} failed (attempt {failures}/{}): {err}",
                    channel.as_str(),
                    ctx.label(),
                    MAX_WATCH_FAILURES
                );
                if local_feed::wait_or_cancel(cancel, local_feed::backoff(RETRY_BASE, failures))
                    .await
                    .is_none()
                {
                    return Ok(());
                }
            }
        }
    }
}

/// One `watch_*` call: resolves with the next update, publishes it, returns.
async fn watch_once(
    ctx: &PollContext,
    channel: Channel,
    handle: &ProHandle,
    unified: &str,
    seen: &mut HashSet<String>,
) -> anyhow::Result<()> {
    let exchange = ctx.config.exchange.clone();
    let symbol = ctx.config.symbol.clone();
    match channel {
        Channel::Ticker => {
            let ticker = {
                let mut entry = handle.lock().await;
                entry.client.watch_ticker(unified, Params::none()).await?
            };
            if let Some(tick) = ticker_tick(&exchange, &symbol, &ticker) {
                crate::data::feed_stream::publish_tick(ctx, tick);
            }
        }
        Channel::Orderbook => {
            let depth = ctx.config.orderbook_depth.clamp(1, 500) as usize;
            let book = {
                let mut entry = handle.lock().await;
                entry
                    .client
                    .watch_order_book(unified, None, Params::none())
                    .await?
            };
            if let Some(book) = book_snapshot(&exchange, &symbol, &book, depth) {
                crate::data::feed_stream::publish_book(ctx, book);
            }
        }
        Channel::Trades => {
            let trades = {
                let mut entry = handle.lock().await;
                entry
                    .client
                    .watch_trades(unified, None, None, Params::none())
                    .await?
            };
            let fresh = trade_batch(&exchange, &symbol, trades, seen);
            if !fresh.is_empty() {
                // One store lock per batch, like the REST poller: the tape must not
                // serialise behind the store mutex fill by fill.
                if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
                    for tick in &fresh {
                        store.set_mark_price(&tick.symbol, tick.price);
                    }
                }
                for tick in fresh {
                    let _ = ctx.trade_tx.send(Arc::new(tick));
                }
            }
        }
        Channel::Ohlcv => {
            let timeframe = ctx.config.timeframe.clone();
            let rows = {
                let mut entry = handle.lock().await;
                entry
                    .client
                    .watch_ohlcv(unified, Some(&timeframe), None, None, Params::none())
                    .await?
            };
            let candles = candle_batch(&rows);
            if !candles.is_empty() {
                crate::data::feed_stream::publish_candles(ctx, candles);
            }
        }
    }
    Ok(())
}

/// One REST history pass into the chart's replay cache.
///
/// Best effort: a venue that cannot answer still streams its forming candle, so a
/// failure here is a warning, not a reason to drop the socket.
async fn bootstrap_history(ctx: &PollContext, _unified: &str) {
    if !ctx.config.fetch_history {
        return;
    }
    let venue = Venue::new(
        &ctx.config.exchange,
        &ctx.config.symbol,
        local_feed::product_for(&ctx.config),
    );
    let limit = ctx.config.ohlcv_limit.clamp(1, 5_000);
    match local_market::candles(venue, &ctx.config.timeframe, limit, None).await {
        Ok(candles) if !candles.is_empty() => {
            info!(
                "local market: {} history candles for {} (REST bootstrap)",
                candles.len(),
                ctx.label()
            );
            crate::data::feed_stream::publish_candles(ctx, candles);
        }
        Ok(_) => warn!(
            "local market: no {} history for {}",
            ctx.config.timeframe,
            ctx.label()
        ),
        Err(err) => warn!(
            "local market: {} history bootstrap for {} failed: {err}",
            ctx.config.timeframe,
            ctx.label()
        ),
    }
}

// ---------------------------------------------------------------------------
// Unit tests — pure: no network, no sockets, no environment
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tick::TradeSide;

    fn config() -> BridgeConfig {
        let mut config = BridgeConfig::default_dev("binance", "BTC/USDT");
        config.source = local_market::MarketSource::Gateway;
        config
    }

    #[test]
    fn the_transport_vocabulary_is_small_and_case_insensitive() {
        assert_eq!(Transport::parse("ws"), Some(Transport::Ws));
        assert_eq!(Transport::parse("  WEBsocket "), Some(Transport::Ws));
        assert_eq!(Transport::parse("rest"), Some(Transport::Rest));
        assert_eq!(Transport::parse("HTTP"), Some(Transport::Rest));
        // Anything else means "no explicit choice" and keeps the venue's own answer.
        assert_eq!(Transport::parse(""), None);
        assert_eq!(Transport::parse("polling"), None);
    }

    #[test]
    fn the_transport_matrix_prefers_the_socket_without_lying_about_it() {
        // Unset: socket when the venue has an adapter, REST otherwise.
        assert_eq!(choose_transport(None, true), Transport::Ws);
        assert_eq!(choose_transport(None, false), Transport::Rest);
        // Forced REST wins even where a socket exists.
        assert_eq!(
            choose_transport(Some(Transport::Rest), true),
            Transport::Rest
        );
        assert_eq!(
            choose_transport(Some(Transport::Rest), false),
            Transport::Rest
        );
        // Forced WS on a venue this build cannot stream: REST, not an empty pane.
        assert_eq!(choose_transport(Some(Transport::Ws), true), Transport::Ws);
        assert_eq!(
            choose_transport(Some(Transport::Ws), false),
            Transport::Rest
        );
    }

    #[test]
    fn pro_availability_tracks_the_cargo_feature() {
        // The features wire `exchange-<id>` to `ccxt-pro/<id>` one for one, so the
        // runtime probe must agree with the build in any feature combination.
        for (id, feature) in [
            ("binance", cfg!(feature = "exchange-binance")),
            ("binanceusdm", cfg!(feature = "exchange-binanceusdm")),
            ("binancecoinm", cfg!(feature = "exchange-binancecoinm")),
            ("bitget", cfg!(feature = "exchange-bitget")),
            ("bybit", cfg!(feature = "exchange-bybit")),
            ("hyperliquid", cfg!(feature = "exchange-hyperliquid")),
            ("okx", cfg!(feature = "exchange-okx")),
            ("kraken", cfg!(feature = "exchange-kraken")),
            ("krakenfutures", cfg!(feature = "exchange-krakenfutures")),
        ] {
            assert_eq!(pro_available(id), feature, "{id}");
        }
        // Not a venue at all.
        assert!(!pro_available(""));
        assert!(!pro_available("not-a-venue"));
    }

    #[test]
    fn the_channel_set_follows_the_pane_flags() {
        let mut config = config();
        config.ticker = true;
        config.trades = false;
        config.orderbook = false;
        config.kline = false;
        config.fetch_history = false;
        assert_eq!(channels_for(&config), vec![Channel::Ticker]);

        // History alone still needs the candle channel: that is where the chart's
        // replay cache is filled from.
        config.ticker = false;
        config.fetch_history = true;
        assert_eq!(channels_for(&config), vec![Channel::Ohlcv]);

        config.trades = true;
        config.orderbook = true;
        config.kline = true;
        assert_eq!(
            channels_for(&config),
            vec![Channel::Orderbook, Channel::Trades, Channel::Ohlcv]
        );

        // Nothing wanted: no task at all.
        config.trades = false;
        config.orderbook = false;
        config.kline = false;
        config.fetch_history = false;
        assert!(channels_for(&config).is_empty());
    }

    #[test]
    fn a_channel_hands_over_after_the_third_failure() {
        assert_eq!(MAX_WATCH_FAILURES, 3);
        assert!(!should_hand_over(0));
        assert!(!should_hand_over(1));
        assert!(!should_hand_over(2));
        assert!(should_hand_over(3));
        assert!(should_hand_over(4));
    }

    #[test]
    fn a_pushed_ticker_maps_onto_a_tick_with_its_statistics() {
        let ticker = CcxtTicker {
            last: Some(47_000.5),
            open: Some(46_500.0),
            high: Some(47_200.0),
            low: Some(46_100.0),
            quote_volume: Some(500_000.0),
            timestamp: Some(1_796_739_000_000),
            ..CcxtTicker::default()
        };

        let tick = ticker_tick("binance", "BTC/USDT", &ticker).expect("tick");
        assert_eq!(tick.price, 47_000.5);
        assert_eq!(tick.amount, 0.0, "a ticker is not a fill");
        assert_eq!(tick.side, TradeSide::Unknown);
        assert_eq!(tick.open_24h, Some(46_500.0));
        assert_eq!(tick.high_24h, Some(47_200.0));
        assert_eq!(tick.low_24h, Some(46_100.0));
        assert_eq!(tick.quote_volume_24h, Some(500_000.0));
        assert_eq!(
            tick.change_24h_percent,
            Some(((47_000.5 - 46_500.0) / 46_500.0) * 100.0)
        );

        // A ticker without a price is not a tick.
        let priceless = CcxtTicker {
            last: None,
            ..CcxtTicker::default()
        };
        assert!(ticker_tick("binance", "BTC/USDT", &priceless).is_none());
    }

    #[test]
    fn a_pushed_book_is_sorted_and_never_empty() {
        let book = CcxtOrderBook {
            bids: vec![[100.0, 1.0], [102.0, 2.0], [f64::NAN, 1.0]],
            asks: vec![[105.0, 1.0], [103.0, 2.0]],
            timestamp: Some(1_796_739_000_000),
            nonce: Some(42),
            ..CcxtOrderBook::default()
        };

        let mapped = book_snapshot("binance", "BTC/USDT", &book, 20).expect("book");
        assert_eq!(
            mapped
                .bids
                .iter()
                .map(|level| level.price)
                .collect::<Vec<_>>(),
            vec![102.0, 100.0]
        );
        assert_eq!(
            mapped
                .asks
                .iter()
                .map(|level| level.price)
                .collect::<Vec<_>>(),
            vec![103.0, 105.0]
        );
        assert_eq!(mapped.nonce, Some(42));

        // An empty open-snapshot must not blank a good book.
        assert!(book_snapshot("binance", "BTC/USDT", &CcxtOrderBook::default(), 20).is_none());

        // The depth request is applied locally: a venue that pushes a deeper book must
        // not make the panel render more levels than it asked for.
        let trimmed = book_snapshot("binance", "BTC/USDT", &book, 1).expect("book");
        assert_eq!(trimmed.bids.len(), 1);
        assert_eq!(trimmed.asks.len(), 1);
        assert_eq!(trimmed.best_bid(), Some(102.0));
    }

    #[test]
    fn a_replayed_trade_batch_prints_each_fill_once() {
        let trade = |id: &str, price: f64| CcxtTrade {
            id: Some(id.to_string()),
            price: Some(price),
            amount: Some(0.5),
            side: Some("buy".to_string()),
            timestamp: Some(1_796_739_000_000),
            ..CcxtTrade::default()
        };
        let mut seen = HashSet::new();
        let batch = vec![trade("a", 47_000.0), trade("b", 47_001.0)];
        let fresh = trade_batch("binance", "BTC/USDT", batch.clone(), &mut seen);
        assert_eq!(fresh.len(), 2);
        assert_eq!(fresh[0].trade_id.as_deref(), Some("a"));
        assert_eq!(fresh[0].side, TradeSide::Buy);

        // The same fills again (reconnect replay): nothing fresh.
        assert!(trade_batch("binance", "BTC/USDT", batch, &mut seen).is_empty());

        // Unusable fills are dropped without entering the identity set.
        let bad = CcxtTrade {
            id: Some("bad".to_string()),
            price: Some(0.0),
            ..CcxtTrade::default()
        };
        assert!(trade_batch("binance", "BTC/USDT", vec![bad], &mut seen).is_empty());
    }

    #[test]
    fn the_seen_set_stays_bounded_without_reprinting() {
        let mut seen: HashSet<String> = HashSet::new();
        let batch = |start: usize| -> Vec<CcxtTrade> {
            (start..start + 500)
                .map(|id| CcxtTrade {
                    id: Some(format!("fill-{id}")),
                    price: Some(1.0 + id as f64),
                    amount: Some(1.0),
                    side: Some("sell".to_string()),
                    timestamp: Some(1_796_739_000_000),
                    ..CcxtTrade::default()
                })
                .collect()
        };

        // Ten thousand fills: four times the identity cap, so the rebuild path runs
        // several times instead of never being exercised.
        let mut emitted = 0;
        for start in (0..10_000).step_by(500) {
            emitted += trade_batch("binance", "BTC/USDT", batch(start), &mut seen).len();
        }
        assert_eq!(emitted, 10_000);
        assert!(
            seen.len() <= MAX_TRACKED_TRADES,
            "the set must stay bounded, got {}",
            seen.len()
        );

        // The newest windows are still suppressed, which is what matters: a reconnect
        // replays the last seconds, not the whole session.
        for start in [9_000, 9_500] {
            assert!(
                trade_batch("binance", "BTC/USDT", batch(start), &mut seen).is_empty(),
                "a replayed recent window must not reprint"
            );
        }
        assert!(seen.len() <= MAX_TRACKED_TRADES);
    }

    #[test]
    fn a_pushed_candle_batch_maps_and_sorts() {
        let rows = vec![
            [1_796_739_000_000.0, 100.0, 110.0, 90.0, 105.0, 12.5],
            [1_796_738_940_000.0, 99.0, 101.0, 98.0, 100.0, 3.0],
            // A venue zeroed row: dropped, never rendered as a gap.
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        ];
        let candles = candle_batch(&rows);
        assert_eq!(candles.len(), 2);
        assert_eq!(candles[0].timestamp, 1_796_738_940_000);
        assert_eq!(candles[1].timestamp, 1_796_739_000_000);
        assert_eq!(candles[1].close, 105.0);
    }
}
