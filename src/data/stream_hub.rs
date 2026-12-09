//! One realtime upstream per market, fanned out to every pane.
//!
//! Before this module every market pane owned its own upstream. On the venue's socket
//! that was not merely wasteful, it was *wrong*: `watch_*` resolves with the next
//! update from a shared client, so two panes on the same market consumed alternate
//! ticks — pane A saw every other price, pane B the rest, and a third pane split the
//! stream again. On REST it was different snapshots at different times, and N× the
//! request rate. The CoinWatch relay never had this problem because one stream served
//! every pane, which is exactly what this module restores: **one upstream per
//! (exchange, symbol, product), one broadcast fan-out, identical frames for every
//! subscriber**.
//!
//! # What an entry owns
//!
//! A [`MarketStream`] owns the four broadcast senders, the replay caches (`last_tick`,
//! `last_book`, candle history) and one upstream task per *channel*. Panes hold a
//! [`HubHandle`], which is a subscriber with per-channel reference counts:
//!
//! - **Channels are the union of what the panes asked for.** A ticker-only pane never
//!   starts a book subscription, and a later pane that asks for the book makes the
//!   running entry start that one channel — the ticker is untouched.
//! - **A channel stops when its last subscriber leaves**, and the whole entry lingers
//!   briefly after the last pane drops so a layout rebuild (which drops and recreates
//!   every bridge) does not tear the venue connection down and build it again.
//!
//! # Why the caches live here
//!
//! The replay caches are what make two panes show the same *first* frame, and the mark
//! price in [`crate::data::trade_store`] is written once per tick because only the
//! entry's upstream publishes. History paging is cached per
//! `(market, timeframe, limit, until-bucket)` so two charts of the same pair receive
//! the same bytes from one REST page instead of paging twice.
//!
//! # What is deliberately not shared
//!
//! Candle streams are keyed by timeframe within the entry: a 1m chart and a 5m chart
//! are different data, not different views of the same data. The gateway and declared
//! feed routes are untouched — they still own their bridge's senders, because each of
//! those connections is already one stream per pane by design.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

use crate::data::bridge::{
    BridgeConfig, OB_BROADCAST_CAPACITY, OHLCV_BROADCAST_CAPACITY, TICK_BROADCAST_CAPACITY,
    normalize_symbol_key,
};
use crate::data::local_feed::{self, Channel, PollContext};
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::OrderBook;
use crate::data::products::MarketType;
use crate::data::tick::UnifiedTick;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// How long an entry with no subscribers keeps its upstream alive.
///
/// A layout rebuild drops every bridge and immediately creates new ones; without the
/// linger that would re-handshake every venue socket and re-poll every REST channel.
/// Long enough to cover a rebuild, short enough that a closed tab releases the venue.
const DEFAULT_LINGER: Duration = Duration::from_secs(3);

/// How long a paged candle history is reused for an identical request.
///
/// The chart re-requests its window on every pane creation and on every layout switch;
/// this collapses those into one REST page without serving visibly stale data (the
/// forming candle arrives on the live channel, not from here).
const DEFAULT_HISTORY_TTL: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Market identity
// ---------------------------------------------------------------------------

/// The market a realtime entry serves: venue, symbol family and product.
///
/// The symbol is normalised the same way the gateway's frame filter normalises it
/// ([`crate::data::bridge::normalize_symbol_key`]), so `BTC/USDT`, `btc/usdt` and `BTCUSDT` are one entry —
/// otherwise two panes on the same pair would still get two upstreams because they
/// spelled it differently.
#[derive(Clone, Debug)]
pub(crate) struct MarketKey {
    exchange: String,
    symbol: String,
    product: MarketType,
    /// The spelling the first pane used, for log lines only. Not part of the identity:
    /// `BTC/USDT` and `BTCUSDT` are the same market and must hash the same.
    display: String,
}

impl PartialEq for MarketKey {
    fn eq(&self, other: &Self) -> bool {
        self.exchange == other.exchange
            && self.symbol == other.symbol
            && self.product == other.product
    }
}

impl Eq for MarketKey {}

impl std::hash::Hash for MarketKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.exchange.hash(state);
        self.symbol.hash(state);
        self.product.hash(state);
    }
}

impl MarketKey {
    pub(crate) fn new(exchange: &str, symbol: &str, product: MarketType) -> Self {
        Self {
            exchange: exchange.trim().to_ascii_lowercase(),
            symbol: normalize_symbol_key(symbol),
            product,
            display: symbol.trim().to_uppercase(),
        }
    }

    pub(crate) fn from_config(config: &BridgeConfig) -> Self {
        Self::new(
            &config.exchange,
            &config.symbol,
            local_feed::product_for(config),
        )
    }

    /// Log label: `BINANCE BTC/USDT [spot]`.
    pub(crate) fn label(&self) -> String {
        format!(
            "{} {} [{}]",
            self.exchange.to_uppercase(),
            self.display,
            self.product.as_str()
        )
    }
}

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

/// One stream a pane can subscribe to inside an entry.
///
/// Candles carry their timeframe: a 1m chart and a 5m chart on the same pair are two
/// streams, and sharing them would feed one chart the other's candles.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HubChannel {
    Ticker,
    Trades,
    Orderbook,
    Candles { timeframe: String },
}

impl HubChannel {
    pub(crate) fn from_channel(channel: Channel, timeframe: &str) -> Self {
        match channel {
            Channel::Ticker => HubChannel::Ticker,
            Channel::Trades => HubChannel::Trades,
            Channel::Orderbook => HubChannel::Orderbook,
            Channel::Ohlcv => HubChannel::Candles {
                timeframe: timeframe.to_string(),
            },
        }
    }

    pub(crate) fn provider_channel(&self) -> Channel {
        match self {
            HubChannel::Ticker => Channel::Ticker,
            HubChannel::Trades => Channel::Trades,
            HubChannel::Orderbook => Channel::Orderbook,
            HubChannel::Candles { .. } => Channel::Ohlcv,
        }
    }

    /// Log label: `ticker`, `orderbook`, `candles 5m`.
    pub(crate) fn label(&self) -> String {
        match self {
            HubChannel::Ticker => "ticker".to_string(),
            HubChannel::Trades => "trades".to_string(),
            HubChannel::Orderbook => "orderbook".to_string(),
            HubChannel::Candles { timeframe } => format!("candles {timeframe}"),
        }
    }
}

/// Channels a pane's flags ask for, in the entry's vocabulary.
pub(crate) fn channels_for(config: &BridgeConfig) -> Vec<HubChannel> {
    local_feed::channels_for(config)
        .into_iter()
        .map(|channel| HubChannel::from_channel(channel, &config.timeframe))
        .collect()
}

// ---------------------------------------------------------------------------
// Upstream
// ---------------------------------------------------------------------------

/// Starts the provider for one channel.
///
/// A trait rather than a direct `tokio::spawn` so the ref-counting, the union and the
/// linger are unit tests: they are the part that was wrong before, and they must not
/// need a venue (or even a socket) to prove.
pub(crate) trait Upstream: Send + Sync {
    fn start(
        &self,
        ctx: PollContext,
        channel: Channel,
        cancel: CancellationToken,
    ) -> JoinHandle<()>;
}

/// The production upstream: the socket provider, which polls REST where the build has
/// no socket adapter or the venue cannot carry a channel.
struct LiveUpstream;

impl Upstream for LiveUpstream {
    fn start(
        &self,
        ctx: PollContext,
        channel: Channel,
        cancel: CancellationToken,
    ) -> JoinHandle<()> {
        // The app runtime, not `tokio::spawn`: a bridge is created from the UI thread,
        // which has no reactor of its own.
        crate::data::client::tokio_runtime()
            .spawn(crate::data::pro_stream::serve(ctx, channel, cancel))
    }
}

// ---------------------------------------------------------------------------
// One market
// ---------------------------------------------------------------------------

struct ChannelSlot {
    refs: usize,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

/// The shared realtime state of one market.
pub(crate) struct MarketStream {
    key: MarketKey,
    /// Template config from the first pane. Per-channel details (depth, trade limit,
    /// history limit, timeframe) are widened or replaced when a channel starts, so one
    /// pane's modest limits never starve another pane's deeper request.
    config: Mutex<BridgeConfig>,
    tick_tx: broadcast::Sender<Arc<UnifiedTick>>,
    trade_tx: broadcast::Sender<Arc<UnifiedTick>>,
    ob_tx: broadcast::Sender<Arc<OrderBook>>,
    ohlcv_tx: broadcast::Sender<Arc<Vec<OhlcvCandle>>>,
    history: Arc<Mutex<Option<Arc<Vec<OhlcvCandle>>>>>,
    last_tick: Arc<Mutex<Option<Arc<UnifiedTick>>>>,
    last_book: Arc<Mutex<Option<Arc<OrderBook>>>>,
    channels: Mutex<HashMap<HubChannel, ChannelSlot>>,
    subscribers: AtomicUsize,
    upstream: Arc<dyn Upstream>,
}

impl MarketStream {
    fn new(key: MarketKey, config: BridgeConfig, upstream: Arc<dyn Upstream>) -> Self {
        let (tick_tx, _) = broadcast::channel(TICK_BROADCAST_CAPACITY);
        let (trade_tx, _) = broadcast::channel(TICK_BROADCAST_CAPACITY);
        let (ob_tx, _) = broadcast::channel(OB_BROADCAST_CAPACITY);
        let (ohlcv_tx, _) = broadcast::channel(OHLCV_BROADCAST_CAPACITY);
        Self {
            key,
            config: Mutex::new(config),
            tick_tx,
            trade_tx,
            ob_tx,
            ohlcv_tx,
            history: Arc::new(Mutex::new(None)),
            last_tick: Arc::new(Mutex::new(None)),
            last_book: Arc::new(Mutex::new(None)),
            channels: Mutex::new(HashMap::new()),
            subscribers: AtomicUsize::new(0),
            upstream,
        }
    }

    pub(crate) fn key(&self) -> &MarketKey {
        &self.key
    }

    fn retain(&self) {
        self.subscribers.fetch_add(1, Ordering::SeqCst);
    }

    fn release(&self) -> usize {
        self.subscribers
            .fetch_sub(1, Ordering::SeqCst)
            .saturating_sub(1)
    }

    pub(crate) fn subscribers(&self) -> usize {
        self.subscribers.load(Ordering::SeqCst)
    }

    /// Subscribers currently holding `channel`, if it is running.
    #[cfg(test)]
    pub(crate) fn channel_refs(&self, channel: &HubChannel) -> Option<usize> {
        self.channels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(channel)
            .map(|slot| slot.refs)
    }

    /// Channels this entry is currently streaming.
    #[cfg(test)]
    pub(crate) fn active_channels(&self) -> Vec<HubChannel> {
        let mut channels: Vec<HubChannel> = self
            .channels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .keys()
            .cloned()
            .collect();
        channels.sort_by_key(|channel| channel.label());
        channels
    }

    /// Add one subscriber to `channel`, starting its upstream the first time.
    fn add_channel(self: &Arc<Self>, channel: &HubChannel, config: &BridgeConfig) {
        let mut channels = self.channels.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(slot) = channels.get_mut(channel) {
            slot.refs += 1;
            return;
        }
        let ctx = self.poll_context(channel, config);
        let cancel = CancellationToken::new();
        let task = self
            .upstream
            .start(ctx, channel.provider_channel(), cancel.clone());
        // One line per (market, channel), not per pane: this is the evidence that the
        // venue sees one upstream however many panes are open.
        info!(
            "stream hub: {} starts the {} upstream",
            self.key.label(),
            channel.label()
        );
        channels.insert(
            channel.clone(),
            ChannelSlot {
                refs: 1,
                cancel,
                task,
            },
        );
    }

    /// Remove one subscriber from `channel`, stopping its upstream at zero.
    fn remove_channel(&self, channel: &HubChannel) {
        let mut channels = self.channels.lock().unwrap_or_else(|err| err.into_inner());
        let Some(slot) = channels.get_mut(channel) else {
            return;
        };
        slot.refs = slot.refs.saturating_sub(1);
        // The last pane of the entry leaving is not the same as a channel nobody wants:
        // the linger decides, so a layout rebuild does not re-handshake the venue.
        if slot.refs > 0 || self.subscribers() == 0 {
            return;
        }
        let slot = channels.remove(channel).expect("checked above");
        slot.cancel.cancel();
        debug!(
            "stream hub: {} stopped its {} upstream (no subscribers)",
            self.key.label(),
            channel.label()
        );
    }

    /// Stop every channel. Called when the entry is removed from the registry.
    fn shutdown(&self) {
        let mut channels = self.channels.lock().unwrap_or_else(|err| err.into_inner());
        for (_, slot) in channels.drain() {
            slot.cancel.cancel();
            slot.task.abort();
        }
    }

    /// Widen the stored template with a pane's requests, so a deeper book or a longer
    /// tape is not capped by whichever pane happened to open first.
    fn widen(&self, config: &BridgeConfig) {
        let mut template = self.config.lock().unwrap_or_else(|err| err.into_inner());
        template.orderbook_depth = template.orderbook_depth.max(config.orderbook_depth);
        template.trade_limit = template.trade_limit.max(config.trade_limit);
        template.ohlcv_limit = template.ohlcv_limit.max(config.ohlcv_limit);
        template.fetch_history = template.fetch_history || config.fetch_history;
        if template.timeframe.is_empty() {
            template.timeframe = config.timeframe.clone();
        }
    }

    /// A [`PollContext`] for one channel: the entry's senders and caches, with the
    /// template config adjusted for what that channel needs.
    pub(crate) fn poll_context(&self, channel: &HubChannel, config: &BridgeConfig) -> PollContext {
        let mut template = self
            .config
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        template.orderbook_depth = template.orderbook_depth.max(config.orderbook_depth);
        template.trade_limit = template.trade_limit.max(config.trade_limit);
        template.ohlcv_limit = template.ohlcv_limit.max(config.ohlcv_limit);
        template.fetch_history = template.fetch_history || config.fetch_history;
        if let HubChannel::Candles { timeframe } = channel {
            template.timeframe = timeframe.clone();
        }
        // The provider runs one channel per task; the flags only matter to
        // `local_feed`'s whole-pane entry point, which this path never uses.
        template.ticker = matches!(channel, HubChannel::Ticker);
        template.trades = matches!(channel, HubChannel::Trades);
        template.orderbook = matches!(channel, HubChannel::Orderbook);
        template.kline = matches!(channel, HubChannel::Candles { .. });
        PollContext {
            config: template,
            tick_tx: self.tick_tx.clone(),
            trade_tx: self.trade_tx.clone(),
            ob_tx: self.ob_tx.clone(),
            ohlcv_tx: self.ohlcv_tx.clone(),
            history: Arc::clone(&self.history),
            last_tick: Arc::clone(&self.last_tick),
            last_book: Arc::clone(&self.last_book),
        }
    }

    // -- fan-out ----------------------------------------------------------

    pub(crate) fn subscribe_tick(&self) -> broadcast::Receiver<Arc<UnifiedTick>> {
        let rx = self.tick_tx.subscribe();
        // Replay the last frame so a pane that attaches late paints immediately, with
        // exactly the payload the earlier panes saw.
        if let Some(tick) = self
            .last_tick
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
        {
            let _ = self.tick_tx.send(tick);
        }
        rx
    }

    pub(crate) fn subscribe_trades(&self) -> broadcast::Receiver<Arc<UnifiedTick>> {
        self.trade_tx.subscribe()
    }

    pub(crate) fn subscribe_orderbook(&self) -> broadcast::Receiver<Arc<OrderBook>> {
        let rx = self.ob_tx.subscribe();
        if let Some(book) = self
            .last_book
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
        {
            let _ = self.ob_tx.send(book);
        }
        rx
    }

    pub(crate) fn subscribe_ohlcv(&self) -> broadcast::Receiver<Arc<Vec<OhlcvCandle>>> {
        let rx = self.ohlcv_tx.subscribe();
        if let Some(history) = self
            .history
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
        {
            let _ = self.ohlcv_tx.send(history);
        }
        rx
    }

    pub(crate) fn latest_tick(&self) -> Option<Arc<UnifiedTick>> {
        self.last_tick
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub(crate) fn latest_orderbook(&self) -> Option<Arc<OrderBook>> {
        self.last_book
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub(crate) fn tick_receivers(&self) -> usize {
        self.tick_tx.receiver_count()
    }
}

// ---------------------------------------------------------------------------
// Subscriber handle
// ---------------------------------------------------------------------------

/// One pane's subscription to a shared market stream.
///
/// Dropping it releases this pane's channels and, when it was the last pane, lets the
/// entry go after the linger.
pub(crate) struct HubHandle {
    hub: Arc<Hub>,
    stream: Arc<MarketStream>,
    /// The pane's own config: used to widen the entry and to build a channel's context
    /// when the pane asks for a channel it did not request at start.
    config: BridgeConfig,
    held: Mutex<HashSet<HubChannel>>,
}

impl HubHandle {
    /// Ensure this pane holds `channel`, starting it if nobody did yet.
    ///
    /// Idempotent per pane: a pane that calls `subscribe_orderbook()` twice adds the
    /// channel once, and dropping it removes it once.
    pub(crate) fn ensure(&self, channel: HubChannel) {
        let mut held = self.held.lock().unwrap_or_else(|err| err.into_inner());
        if !held.insert(channel.clone()) {
            return;
        }
        self.stream.widen(&self.config);
        self.stream.add_channel(&channel, &self.config);
    }

    pub(crate) fn stream(&self) -> &Arc<MarketStream> {
        &self.stream
    }

    /// The candle channel this pane reads: same market, this pane's timeframe.
    pub(crate) fn candle_channel(&self) -> HubChannel {
        HubChannel::Candles {
            timeframe: self.config.timeframe.clone(),
        }
    }
}

impl Drop for HubHandle {
    fn drop(&mut self) {
        // The subscriber count goes first: `remove_channel` must see "no panes left"
        // when this was the last one, so the channel waits for the linger instead of
        // being torn down under a layout rebuild.
        self.hub.release(&self.stream);
        let held = std::mem::take(&mut *self.held.lock().unwrap_or_else(|err| err.into_inner()));
        for channel in held {
            self.stream.remove_channel(&channel);
        }
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// Process-wide registry of shared market streams.
pub(crate) struct Hub {
    streams: Mutex<HashMap<MarketKey, Arc<MarketStream>>>,
    upstream: Arc<dyn Upstream>,
    linger: Duration,
    history_ttl: Duration,
    history: Mutex<HashMap<HistoryKey, CachedHistory>>,
}

struct CachedHistory {
    candles: Vec<OhlcvCandle>,
    stored: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HistoryKey {
    market: MarketKey,
    timeframe: String,
    limit: u32,
    /// `until` rounded down to a bucket, so page requests that differ by a few
    /// milliseconds share one fetch.
    until_bucket: Option<i64>,
}

impl Hub {
    fn new(upstream: Arc<dyn Upstream>, linger: Duration, history_ttl: Duration) -> Self {
        Self {
            streams: Mutex::new(HashMap::new()),
            upstream,
            linger,
            history_ttl,
            history: Mutex::new(HashMap::new()),
        }
    }

    /// Number of live entries (markets), for tests and diagnostics.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.streams
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .len()
    }

    /// Attach a pane to the stream for `config`'s market, starting what is missing.
    pub(crate) fn acquire(
        self: &Arc<Self>,
        config: &BridgeConfig,
        channels: Vec<HubChannel>,
    ) -> HubHandle {
        let key = MarketKey::from_config(config);
        let stream = {
            let mut streams = self.streams.lock().unwrap_or_else(|err| err.into_inner());
            match streams.get(&key) {
                Some(existing) => {
                    existing.retain();
                    Arc::clone(existing)
                }
                None => {
                    let stream = Arc::new(MarketStream::new(
                        key.clone(),
                        config.clone(),
                        Arc::clone(&self.upstream),
                    ));
                    stream.retain();
                    streams.insert(key.clone(), Arc::clone(&stream));
                    info!(
                        "stream hub: {} opened ({} pane subscriber(s))",
                        key.label(),
                        1
                    );
                    stream
                }
            }
        };
        stream.widen(config);

        let handle = HubHandle {
            hub: Arc::clone(self),
            stream: Arc::clone(&stream),
            config: config.clone(),
            held: Mutex::new(HashSet::new()),
        };
        for channel in channels {
            handle.ensure(channel);
        }
        handle
    }

    /// Drop one pane; remove the entry once it has been empty for the linger.
    fn release(self: &Arc<Self>, stream: &Arc<MarketStream>) {
        if stream.release() > 0 {
            return;
        }
        let hub = Arc::clone(self);
        let stream = Arc::clone(stream);
        let reap = async move {
            tokio::time::sleep(hub.linger).await;
            hub.reap(&stream);
        };
        // A bridge is dropped from the UI thread, which may have no runtime of its own;
        // inside a runtime (tests, provider tasks) stay on it.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(reap);
            }
            Err(_) => {
                crate::data::client::tokio_runtime().spawn(reap);
            }
        }
    }

    /// Remove an entry if it is still empty, cancelling its channels.
    fn reap(&self, stream: &Arc<MarketStream>) {
        if stream.subscribers() > 0 {
            // A rebuild re-attached during the linger: keep the connection.
            return;
        }
        let removed = {
            let mut streams = self.streams.lock().unwrap_or_else(|err| err.into_inner());
            match streams.get(stream.key()) {
                Some(existing) if Arc::ptr_eq(existing, stream) => {
                    streams.remove(stream.key());
                    true
                }
                _ => false,
            }
        };
        if !removed {
            return;
        }
        stream.shutdown();
        info!(
            "stream hub: {} closed (no panes left)",
            stream.key().label()
        );
    }

    // -- chart bootstrap --------------------------------------------------

    /// Fetch (or reuse) a candle page for a chart pane.
    ///
    /// Two charts of the same pair and timeframe ask for the same bytes; the second one
    /// gets the first one's page from the cache instead of paging the venue again. The
    /// forming candle does not come from here, so a short TTL cannot make the chart
    /// stale — only the historical window, which is immutable for a closed bucket.
    pub(crate) async fn history<F, Fut>(
        &self,
        config: &BridgeConfig,
        until: Option<i64>,
        fetch: F,
    ) -> anyhow::Result<Vec<OhlcvCandle>>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<Vec<OhlcvCandle>>>,
    {
        let key = self.history_key(config, until);
        if let Some(candles) = self.cached_history(&key) {
            debug!(
                "stream hub: reusing {} cached candles for {} {}",
                candles.len(),
                key.market.label(),
                key.timeframe
            );
            return Ok(candles);
        }
        let candles = fetch().await?;
        let mut cache = self.history.lock().unwrap_or_else(|err| err.into_inner());
        cache.insert(
            key,
            CachedHistory {
                candles: candles.clone(),
                stored: Instant::now(),
            },
        );
        Ok(candles)
    }

    fn history_key(&self, config: &BridgeConfig, until: Option<i64>) -> HistoryKey {
        let bucket_ms =
            crate::data::bridge::BridgeConfig::timeframe_to_ms(&config.timeframe).max(60_000);
        HistoryKey {
            market: MarketKey::from_config(config),
            timeframe: config.timeframe.clone(),
            limit: config.ohlcv_limit.clamp(1, 5_000),
            until_bucket: until.map(|until| until.div_euclid(bucket_ms)),
        }
    }

    fn cached_history(&self, key: &HistoryKey) -> Option<Vec<OhlcvCandle>> {
        let cache = self.history.lock().unwrap_or_else(|err| err.into_inner());
        let entry = cache.get(key)?;
        if entry.stored.elapsed() > self.history_ttl {
            return None;
        }
        Some(entry.candles.clone())
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        for (_, stream) in self
            .streams
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .drain()
        {
            stream.shutdown();
        }
    }
}

/// The process-wide hub every local-route bridge subscribes to.
pub(crate) fn global() -> &'static Arc<Hub> {
    static HUB: OnceLock<Arc<Hub>> = OnceLock::new();
    HUB.get_or_init(|| {
        Arc::new(Hub::new(
            Arc::new(LiveUpstream),
            DEFAULT_LINGER,
            DEFAULT_HISTORY_TTL,
        ))
    })
}

// ---------------------------------------------------------------------------
// Tests — pure: a recording upstream, no sockets, no venue
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tick::TradeSide;

    #[derive(Default)]
    struct RecordingUpstream {
        started: Mutex<Vec<(MarketKey, HubChannel)>>,
    }

    impl RecordingUpstream {
        fn started(&self) -> Vec<(MarketKey, HubChannel)> {
            self.started
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .clone()
        }
    }

    impl Upstream for RecordingUpstream {
        fn start(
            &self,
            ctx: PollContext,
            channel: Channel,
            cancel: CancellationToken,
        ) -> JoinHandle<()> {
            let key = MarketKey::from_config(&ctx.config);
            let channel = HubChannel::from_channel(channel, &ctx.config.timeframe);
            self.started
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .push((key, channel));
            // Behaves like the real provider: lives until cancelled.
            tokio::spawn(async move { cancel.cancelled().await })
        }
    }

    fn hub(upstream: Arc<RecordingUpstream>) -> Arc<Hub> {
        Arc::new(Hub::new(
            upstream,
            Duration::from_millis(40),
            Duration::from_secs(20),
        ))
    }

    fn config(exchange: &str, symbol: &str) -> BridgeConfig {
        let mut config = BridgeConfig::default_dev(exchange, symbol);
        config.ticker = true;
        config.trades = false;
        config.orderbook = false;
        config.kline = false;
        config.fetch_history = false;
        config
    }

    fn ticker_free(config: &BridgeConfig) -> Vec<HubChannel> {
        channels_for(config)
    }

    #[test]
    fn symbol_spellings_share_one_market() {
        let spot = MarketType::Spot;
        let one = MarketKey::new("binance", "BTC/USDT", spot);
        assert_eq!(one, MarketKey::new("BINANCE", "btc/usdt", spot));
        assert_eq!(one, MarketKey::new("Binance", "BTCUSDT", spot));
        assert_eq!(one, MarketKey::new(" binance ", " btc / usdt ", spot));

        // Everything that is genuinely a different market stays apart.
        assert_ne!(one, MarketKey::new("binance", "BTC/USDC", spot));
        assert_ne!(one, MarketKey::new("bybit", "BTC/USDT", spot));
        assert_ne!(one, MarketKey::new("binance", "BTC/USDT", MarketType::Swap));
        assert_eq!(one.label(), "BINANCE BTC/USDT [spot]");
    }

    #[test]
    fn the_channel_set_follows_the_pane_flags_and_the_timeframe() {
        let mut config = config("binance", "BTC/USDT");
        assert_eq!(ticker_free(&config), vec![HubChannel::Ticker]);

        config.trades = true;
        config.orderbook = true;
        config.kline = true;
        config.timeframe = "5m".to_string();
        assert_eq!(
            ticker_free(&config),
            vec![
                HubChannel::Ticker,
                HubChannel::Orderbook,
                HubChannel::Trades,
                HubChannel::Candles {
                    timeframe: "5m".to_string()
                },
            ]
        );
        // A 1m chart and a 5m chart are different streams on the same market.
        assert_ne!(
            HubChannel::Candles {
                timeframe: "1m".to_string()
            },
            HubChannel::Candles {
                timeframe: "5m".to_string()
            }
        );
    }

    #[tokio::test]
    async fn two_panes_on_one_market_share_a_single_upstream() {
        let upstream = Arc::new(RecordingUpstream::default());
        let hub = hub(Arc::clone(&upstream));
        let market = config("binance", "BTC/USDT");

        let mut second = market.clone();
        second.orderbook = true;

        let a = hub.acquire(&market, ticker_free(&market));
        let b = hub.acquire(&second, ticker_free(&second));

        // Same entry, so the same senders and the same frames.
        assert!(Arc::ptr_eq(a.stream(), b.stream()));
        assert_eq!(hub.len(), 1);
        assert_eq!(a.stream().subscribers(), 2);
        assert_eq!(a.stream().channel_refs(&HubChannel::Ticker), Some(2));

        // One upstream per (market, channel) — not one per pane.
        let started = upstream.started();
        assert_eq!(
            started
                .iter()
                .filter(|(_, channel)| *channel == HubChannel::Ticker)
                .count(),
            1
        );
        assert_eq!(
            started
                .iter()
                .filter(|(_, channel)| *channel == HubChannel::Orderbook)
                .count(),
            1
        );
        assert_eq!(started.len(), 2);
    }

    #[tokio::test]
    async fn a_channel_stops_when_its_last_pane_leaves() {
        let upstream = Arc::new(RecordingUpstream::default());
        let hub = hub(Arc::clone(&upstream));
        let market = config("binance", "BTC/USDT");

        let a = hub.acquire(&market, ticker_free(&market));
        let b = hub.acquire(&market, ticker_free(&market));
        assert_eq!(a.stream().channel_refs(&HubChannel::Ticker), Some(2));

        drop(a);
        // One pane left: the channel keeps running for it.
        assert_eq!(b.stream().channel_refs(&HubChannel::Ticker), Some(1));
        assert_eq!(b.stream().active_channels(), vec![HubChannel::Ticker]);

        drop(b);
        assert_eq!(b_finished(&hub).await, 0, "the entry goes after the linger");
        assert_eq!(upstream.started().len(), 1, "started once, never twice");
    }

    /// Wait out the linger and report how many entries are left.
    async fn b_finished(hub: &Arc<Hub>) -> usize {
        tokio::time::sleep(Duration::from_millis(120)).await;
        hub.len()
    }

    #[tokio::test]
    async fn a_late_channel_joins_without_restarting_the_others() {
        let upstream = Arc::new(RecordingUpstream::default());
        let hub = hub(Arc::clone(&upstream));
        let market = config("binance", "BTC/USDT");

        let a = hub.acquire(&market, ticker_free(&market));
        assert_eq!(a.stream().active_channels(), vec![HubChannel::Ticker]);

        // A pane that only wanted the ticker asks for the book later: the book starts,
        // the ticker is not touched.
        a.ensure(HubChannel::Orderbook);
        assert_eq!(
            a.stream().active_channels(),
            vec![HubChannel::Orderbook, HubChannel::Ticker]
        );
        assert_eq!(a.stream().channel_refs(&HubChannel::Ticker), Some(1));
        assert_eq!(a.stream().channel_refs(&HubChannel::Orderbook), Some(1));
        // Idempotent: asking twice does not count twice.
        a.ensure(HubChannel::Orderbook);
        assert_eq!(a.stream().channel_refs(&HubChannel::Orderbook), Some(1));
        assert_eq!(upstream.started().len(), 2);
    }

    #[tokio::test]
    async fn both_panes_receive_the_same_frame() {
        let upstream = Arc::new(RecordingUpstream::default());
        let hub = hub(Arc::clone(&upstream));
        let market = config("binance", "BTC/USDT");

        let a = hub.acquire(&market, ticker_free(&market));
        let b = hub.acquire(&market, ticker_free(&market));
        let mut a_rx = a.stream().subscribe_tick();
        let mut b_rx = b.stream().subscribe_tick();

        // Publish through the same helper the providers use, so the test covers the
        // real path (cache write, mark price, broadcast) rather than a stand-in.
        let ctx = a.stream().poll_context(&HubChannel::Ticker, &market);
        let tick = |price: f64| UnifiedTick {
            exchange: "binance".to_string(),
            symbol: "BTC/USDT".to_string(),
            price,
            amount: 0.0,
            side: TradeSide::Unknown,
            timestamp_ms: 1_796_739_000_000,
            trade_id: None,
            change_24h_percent: None,
            quote_volume_24h: None,
            open_24h: None,
            high_24h: None,
            low_24h: None,
        };
        // Both panes see the same three frames, in the same order, from the same
        // allocations — not equal copies, the same frames.
        let mut a_prices = Vec::new();
        let mut b_prices = Vec::new();
        for price in [47_000.5, 47_001.0, 47_002.5] {
            crate::data::feed_stream::publish_tick(&ctx, tick(price));

            let from_a = a_rx.recv().await.expect("a frame");
            let from_b = b_rx.recv().await.expect("b frame");
            assert!(Arc::ptr_eq(&from_a, &from_b));
            assert_eq!(from_a.timestamp_ms, from_b.timestamp_ms);
            a_prices.push(from_a.price);
            b_prices.push(from_b.price);
            // The replay cache is the last frame every later pane paints first.
            assert!(Arc::ptr_eq(
                &a.stream().latest_tick().expect("cached"),
                &from_a
            ));
        }
        assert_eq!(a_prices, b_prices);
        assert_eq!(a_prices, vec![47_000.5, 47_001.0, 47_002.5]);
    }

    #[tokio::test]
    async fn a_rebuilt_layout_reuses_the_entry_during_the_linger() {
        let upstream = Arc::new(RecordingUpstream::default());
        let hub = hub(Arc::clone(&upstream));
        let market = config("binance", "BTC/USDT");

        let first = hub.acquire(&market, ticker_free(&market));
        let stream = Arc::clone(first.stream());
        drop(first);
        // A layout rebuild re-attaches immediately.
        let second = hub.acquire(&market, ticker_free(&market));
        assert!(Arc::ptr_eq(second.stream(), &stream));
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(hub.len(), 1, "the entry was never torn down");
        assert_eq!(
            upstream.started().len(),
            1,
            "and the venue saw no reconnect"
        );
        drop(second);
    }

    #[tokio::test]
    async fn a_history_page_is_fetched_once_for_two_charts() {
        use std::sync::atomic::AtomicUsize;

        let upstream = Arc::new(RecordingUpstream::default());
        let hub = hub(Arc::clone(&upstream));
        let market = config("binance", "BTC/USDT");
        let calls = AtomicUsize::new(0);

        let fetch = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![OhlcvCandle {
                timestamp: 1_796_739_000_000,
                open: 47_000.0,
                high: 47_100.0,
                low: 46_900.0,
                close: 47_050.0,
                volume: 12.5,
            }])
        };

        let first = hub.history(&market, None, fetch).await.expect("page");
        let second = hub.history(&market, None, fetch).await.expect("page");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one REST page, two charts");
        assert_eq!(first, second, "and the same bytes");

        // A different timeframe or a different page is a different request.
        let mut other = market.clone();
        other.timeframe = "5m".to_string();
        let _ = hub.history(&other, None, fetch).await.expect("page");
        let _ = hub
            .history(&market, Some(1_700_000_000_000), fetch)
            .await
            .expect("page");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_cached_page_expires() {
        let upstream = Arc::new(RecordingUpstream::default());
        let hub = Arc::new(Hub::new(
            upstream,
            Duration::from_millis(40),
            Duration::from_millis(30),
        ));
        let market = config("binance", "BTC/USDT");
        let key = hub.history_key(&market, None);
        let page = vec![OhlcvCandle {
            timestamp: 1,
            open: 1.0,
            high: 1.0,
            low: 1.0,
            close: 1.0,
            volume: 1.0,
        }];
        hub.history.lock().unwrap().insert(
            key.clone(),
            CachedHistory {
                candles: page.clone(),
                stored: Instant::now(),
            },
        );
        assert_eq!(hub.cached_history(&key), Some(page.clone()));

        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(hub.cached_history(&key), None, "a stale page is refetched");
    }
}
