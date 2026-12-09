//! Polling supervision loop that fills the bridge's broadcast channels from
//! [`super::local_market`].
//!
//! The CoinWatch gateway pushes; a REST venue only answers. This module is the
//! push substitute: one task per [`BridgeConfig`], polling exactly the channels the
//! pane asked for and sending into the *same* broadcast senders with the *same*
//! semantics, so every consumer — `CandleFeed`, `TickFeed`, `OrderBookFeed` and the
//! [`crate::data::trade_store::TradeStore`] mark price the desk, the positions pane
//! and the watchlist read — cannot tell where the data came from.
//!
//! Three things this loop deliberately copies from the gateway path:
//!
//! - **Mark price.** Ticker and trade polls call `set_mark_price`, and the book poll
//!   seeds it with the mid only when no price exists yet. That is what makes the
//!   trade desk show a live price with no backend.
//! - **Channel flags.** `ticker`, `trades`, `orderbook`, `kline` and `fetch_history`
//!   mean what they mean on the gateway side: a tape pane asks for trades only and
//!   must not spend requests on candles.
//! - **Cached replays.** The last tick/book/history are cached in the bridge so a
//!   subscriber that attaches late is replayed immediately instead of waiting a
//!   whole interval.
//!
//! # Intervals
//!
//! REST polling has no push, so freshness is a budget question. Each channel has a
//! constant cadence, overridable for local debugging:
//!
//! | Channel    | Default | Env var                     |
//! |------------|---------|-----------------------------|
//! | ticker     | 4 s     | `FINTER_LOCAL_TICKER_MS`    |
//! | orderbook  | 2 s     | `FINTER_LOCAL_ORDERBOOK_MS` |
//! | trades     | 2 s     | `FINTER_LOCAL_TRADES_MS`    |
//! | kline      | 4 s     | `FINTER_LOCAL_KLINE_MS`     |
//!
//! Two panes on one pair run two pollers (panes own their bridge), so N panes cost
//! about N requests per interval per channel. They share one cached ccxt client per
//! venue account, which means they also share ccxt's rate limiter — it sleeps
//! instead of letting the venue answer 429. The cadences above keep a handful of
//! panes well inside the public limits of the venues FinTer ships (all of which
//! allow tens of requests per second for these endpoints).
//!
//! A failed poll is logged with an attempt counter and retried on a bounded
//! backoff, so a venue outage produces one warning per interval instead of a hot
//! retry loop, and recovers by itself when the venue answers again.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::data::bridge::BridgeConfig;
use crate::data::local_market::{self, Venue};
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::OrderBook;
use crate::data::products::MarketType;
use crate::data::tick::UnifiedTick;

// ---------------------------------------------------------------------------
// Poll cadence
// ---------------------------------------------------------------------------

/// Default ticker cadence. Price is the one number a pane shows from the first
/// frame, so it gets the shortest cadence.
pub const DEFAULT_TICKER_POLL_MS: u64 = 4_000;

/// Default book cadence. Depth snapshots are the heaviest public request on most
/// venues, so this stays slower than the price.
pub const DEFAULT_ORDERBOOK_POLL_MS: u64 = 2_000;

/// Default tape cadence. The tape re-requests the most recent fills and
/// de-duplicates them, so the cadence only bounds how late a print can appear.
pub const DEFAULT_TRADES_POLL_MS: u64 = 2_000;

/// Default candle cadence. Only the forming candle changes, and `CandleFeed`
/// merges by timestamp, so this can be slow enough to leave room for the tape.
pub const DEFAULT_KLINE_POLL_MS: u64 = 4_000;

/// Env overrides for the cadences above.
pub const TICKER_POLL_ENV: &str = "FINTER_LOCAL_TICKER_MS";
pub const ORDERBOOK_POLL_ENV: &str = "FINTER_LOCAL_ORDERBOOK_MS";
pub const TRADES_POLL_ENV: &str = "FINTER_LOCAL_TRADES_MS";
pub const KLINE_POLL_ENV: &str = "FINTER_LOCAL_KLINE_MS";

/// Floor for an override: below this a pane would spin the venue's rate limiter.
const MIN_POLL_MS: u64 = 250;

/// Ceiling for an override: above this the UI is stale enough to look broken.
const MAX_POLL_MS: u64 = 300_000;

/// Largest backoff multiplier after repeated failures.
const MAX_BACKOFF_FACTOR: u32 = 6;

/// Trade ids remembered for de-duplication before the set is reset.
const MAX_TRACKED_TRADES: usize = 8_192;

/// Clamp a requested poll interval into the allowed range.
///
/// A requested value is honoured but squeezed into `[MIN_POLL_MS, MAX_POLL_MS]`:
/// asking for 10 ms means "as fast as allowed", not "disable the guard". Zero and
/// garbage keep the default.
pub(crate) fn clamp_poll_ms(requested: Option<u64>, default_ms: u64) -> u64 {
    match requested {
        Some(ms) if ms > 0 => ms.clamp(MIN_POLL_MS, MAX_POLL_MS),
        _ => default_ms.clamp(MIN_POLL_MS, MAX_POLL_MS),
    }
}

/// Poll interval for one channel, honouring its env override.
fn poll_interval(env_key: &str, default_ms: u64) -> Duration {
    let requested = std::env::var(env_key)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok());
    Duration::from_millis(clamp_poll_ms(requested, default_ms))
}

/// Wait for `interval`, stretched while polls keep failing.
pub(crate) fn backoff(base: Duration, attempts: u32) -> Duration {
    let factor = attempts.clamp(1, MAX_BACKOFF_FACTOR);
    base.saturating_mul(factor)
}

/// Sleep, or return `None` when the bridge is dropped first.
pub(crate) async fn wait_or_cancel(cancel: &CancellationToken, wait: Duration) -> Option<()> {
    tokio::select! {
        _ = cancel.cancelled() => None,
        _ = tokio::time::sleep(wait) => Some(()),
    }
}

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

/// Everything the pollers need: the pane's request plus the bridge's channels and
/// replay caches.
#[derive(Clone)]
pub(crate) struct PollContext {
    pub config: BridgeConfig,
    pub tick_tx: broadcast::Sender<Arc<UnifiedTick>>,
    pub trade_tx: broadcast::Sender<Arc<UnifiedTick>>,
    pub ob_tx: broadcast::Sender<Arc<OrderBook>>,
    pub ohlcv_tx: broadcast::Sender<Arc<Vec<OhlcvCandle>>>,
    pub history: Arc<Mutex<Option<Arc<Vec<OhlcvCandle>>>>>,
    pub last_tick: Arc<Mutex<Option<Arc<UnifiedTick>>>>,
    pub last_book: Arc<Mutex<Option<Arc<OrderBook>>>>,
}

impl PollContext {
    /// Venue + symbol + product this pane reads.
    fn venue(&self) -> Venue<'_> {
        Venue::new(
            &self.config.exchange,
            &self.config.symbol,
            product_for(&self.config),
        )
    }

    /// Pane label for log lines: `BINANCE BTC/USDT (1m)`.
    pub(crate) fn label(&self) -> String {
        format!(
            "{} {} ({})",
            self.config.exchange.to_uppercase(),
            self.config.symbol,
            self.config.timeframe
        )
    }
}

/// Catalog product a bridge reads.
///
/// The pane's saved product wins; without one the symbol shape decides, which is
/// what [`BridgeConfig::set_inferred_market_type`] already does for the gateway. A
/// legacy layout that pairs a spot catalog id with a derivative symbol resolves
/// against that venue's spot book instead of failing — see
/// [`local_market::resolve_symbol`], which prefers the pair over the product inside
/// one family.
pub(crate) fn product_for(config: &BridgeConfig) -> MarketType {
    config
        .market_type
        .as_deref()
        .and_then(MarketType::parse_gateway)
        .unwrap_or_else(|| {
            crate::data::products::infer_product(&config.exchange, &config.symbol, None)
        })
}

// ---------------------------------------------------------------------------
// Supervision
// ---------------------------------------------------------------------------

/// One of the four market-data channels a pane can ask for.
///
/// Shared by the pollers and the socket provider so "which channel" means one thing:
/// a pane can stream three of them and poll the fourth, and nothing has to translate
/// between vocabularies.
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

/// Channels this pane's flags ask for, in a stable order.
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

/// Poll one channel until the pane is dropped.
///
/// This is the REST arm a socket channel falls back to on its own: the provider stops
/// the failing subscription and calls this, while every other channel keeps streaming.
pub(crate) async fn poll_channel(ctx: PollContext, channel: Channel, cancel: CancellationToken) {
    match channel {
        Channel::Ticker => ticker_loop(ctx, cancel).await,
        Channel::Trades => trades_loop(ctx, cancel).await,
        Channel::Orderbook => orderbook_loop(ctx, cancel).await,
        Channel::Ohlcv => kline_loop(ctx, cancel).await,
    }
}

/// Run the pollers for one bridge until it is dropped.
///
/// Each enabled channel gets its own task so a slow depth request cannot delay the
/// price; they all stop when the bridge's `CancellationToken` fires.
pub(crate) async fn supervise(ctx: PollContext, cancel: CancellationToken) {
    let exchange = ctx.config.exchange.trim().to_ascii_lowercase();
    if !crate::data::exchange_balance::is_exchange_available(&exchange) {
        // Not an error loop: this build simply cannot reach the venue, and retrying
        // would only log the same line for ever.
        warn!(
            "local market: {} is not compiled into this build — no market data for {}",
            exchange.to_uppercase(),
            ctx.config.symbol
        );
        return;
    }

    info!(
        "local market: polling {} [ticker={} trades={} book={} kline={} history={}]",
        ctx.label(),
        ctx.config.ticker,
        ctx.config.trades,
        ctx.config.orderbook,
        ctx.config.kline,
        ctx.config.fetch_history
    );

    let mut tasks: Vec<JoinHandle<()>> = Vec::new();
    for channel in channels_for(&ctx.config) {
        tasks.push(tokio::spawn(poll_channel(
            ctx.clone(),
            channel,
            cancel.clone(),
        )));
    }

    cancel.cancelled().await;
    for task in tasks {
        let _ = task.await;
    }
}

// ---------------------------------------------------------------------------
// Channel loops
// ---------------------------------------------------------------------------

async fn ticker_loop(ctx: PollContext, cancel: CancellationToken) {
    let venue = ctx.venue();
    let base = poll_interval(TICKER_POLL_ENV, DEFAULT_TICKER_POLL_MS);
    let mut attempts: u32 = 0;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match local_market::ticker(venue).await {
            Ok(tick) => {
                attempts = 0;
                let tick = Arc::new(tick);
                if let Ok(mut cache) = ctx.last_tick.lock() {
                    *cache = Some(Arc::clone(&tick));
                }
                if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
                    store.set_mark_price(&tick.symbol, tick.price);
                }
                let _ = ctx.tick_tx.send(tick);
            }
            Err(err) => {
                attempts = attempts.saturating_add(1);
                warn!(
                    "local market: ticker poll for {} failed (attempt {attempts}): {err}",
                    ctx.label()
                );
            }
        }
        if wait_or_cancel(&cancel, backoff(base, attempts))
            .await
            .is_none()
        {
            return;
        }
    }
}

async fn orderbook_loop(ctx: PollContext, cancel: CancellationToken) {
    let venue = ctx.venue();
    let depth = ctx.config.orderbook_depth.clamp(1, 500);
    let base = poll_interval(ORDERBOOK_POLL_ENV, DEFAULT_ORDERBOOK_POLL_MS);
    let mut attempts: u32 = 0;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match local_market::order_book(venue, depth).await {
            Ok(book) => {
                attempts = 0;
                let book = Arc::new(book);
                if let Ok(mut cache) = ctx.last_book.lock() {
                    *cache = Some(Arc::clone(&book));
                }
                // Same rule as the gateway path: the mid only seeds a missing mark
                // price so a book poll can never overwrite the last trade price.
                if let Some(mid) = book.mid_price()
                    && let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock()
                    && store.get_mark_price(&book.symbol).is_none()
                {
                    store.set_mark_price(&book.symbol, mid);
                }
                if ctx.ob_tx.receiver_count() > 0 {
                    let _ = ctx.ob_tx.send(book);
                }
            }
            Err(err) => {
                attempts = attempts.saturating_add(1);
                warn!(
                    "local market: order book poll for {} failed (attempt {attempts}): {err}",
                    ctx.label()
                );
            }
        }
        if wait_or_cancel(&cancel, backoff(base, attempts))
            .await
            .is_none()
        {
            return;
        }
    }
}

/// Stable identity for one fill, used to print each trade once.
///
/// Venues that omit ids get a timestamp/price/amount key: a polling tape re-reads
/// the same window every interval, so without this a busy pair would print its last
/// hundred fills again and again.
pub(crate) fn trade_key(tick: &UnifiedTick) -> String {
    match tick
        .trade_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(id) => format!("id:{id}"),
        None => format!("row:{}:{}:{}", tick.timestamp_ms, tick.price, tick.amount),
    }
}

/// Rebuild the de-duplication set from the batch that was just processed.
///
/// The set has to stay bounded — a session runs for days — but it must never stop
/// suppressing: the next poll re-reads an overlapping, slightly newer window, so the
/// keys of the batch just seen are exactly the ones that still need suppressing.
/// Emptying the set instead would let every fill in that window print a second time,
/// and the tape is a data-integrity surface where one fill is one row. Bounded by the
/// venue page (`trade_limit`, at most 1000), far below [`MAX_TRACKED_TRADES`].
pub(crate) fn reset_seen_to_batch(seen: &mut HashSet<String>, batch: &[String]) {
    seen.clear();
    seen.extend(batch.iter().cloned());
}

async fn trades_loop(ctx: PollContext, cancel: CancellationToken) {
    let venue = ctx.venue();
    let limit = ctx.config.trade_limit.clamp(1, 1_000);
    let base = poll_interval(TRADES_POLL_ENV, DEFAULT_TRADES_POLL_MS);
    let mut attempts: u32 = 0;
    let mut seen: HashSet<String> = HashSet::new();
    // Only the first request is narrowed to the current bar; after that the
    // de-dupe set keeps the tape exact and a narrow window would risk dropping a
    // burst that overflowed `trade_limit` between two polls.
    let mut since = if ctx.config.trade_since_current_bar {
        Some(current_bar_open(&ctx.config.timeframe))
    } else {
        None
    };

    loop {
        if cancel.is_cancelled() {
            return;
        }
        match local_market::trades(venue, limit, since).await {
            Ok(trades) => {
                attempts = 0;
                since = None;
                let mut fresh: Vec<Arc<UnifiedTick>> = Vec::with_capacity(trades.len());
                let mut batch_keys: Vec<String> = Vec::with_capacity(trades.len());
                for tick in trades {
                    let key = trade_key(&tick);
                    if seen.insert(key.clone()) {
                        fresh.push(Arc::new(tick));
                    }
                    batch_keys.push(key);
                }
                if seen.len() > MAX_TRACKED_TRADES {
                    // Bounded memory without re-emitting: this batch's keys are the
                    // ones the next poll can still overlap with, so keeping just them
                    // suppresses the re-read while dropping everything older.
                    reset_seen_to_batch(&mut seen, &batch_keys);
                }
                if !fresh.is_empty() {
                    // One store lock for the batch: per-trade locking serialised the
                    // whole tape behind the store mutex on the gateway path too.
                    if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
                        for tick in &fresh {
                            store.set_mark_price(&tick.symbol, tick.price);
                        }
                    }
                    for tick in fresh {
                        let _ = ctx.trade_tx.send(tick);
                    }
                }
            }
            Err(err) => {
                attempts = attempts.saturating_add(1);
                warn!(
                    "local market: trade poll for {} failed (attempt {attempts}): {err}",
                    ctx.label()
                );
            }
        }
        if wait_or_cancel(&cancel, backoff(base, attempts))
            .await
            .is_none()
        {
            return;
        }
    }
}

async fn kline_loop(ctx: PollContext, cancel: CancellationToken) {
    let venue = ctx.venue();
    let timeframe = ctx.config.timeframe.clone();
    let history_limit = ctx.config.ohlcv_limit.clamp(1, 5_000);
    let base = poll_interval(KLINE_POLL_ENV, DEFAULT_KLINE_POLL_MS);
    let mut attempts: u32 = 0;
    let mut history_delivered = !ctx.config.fetch_history;

    loop {
        if cancel.is_cancelled() {
            return;
        }
        if !history_delivered {
            // Full history once, exactly like the gateway's REST bootstrap.
            match local_market::candles(venue, &timeframe, history_limit, None).await {
                Ok(candles) if !candles.is_empty() => {
                    attempts = 0;
                    history_delivered = true;
                    let candles = Arc::new(candles);
                    if let Ok(mut cache) = ctx.history.lock() {
                        *cache = Some(Arc::clone(&candles));
                    }
                    if ctx.ohlcv_tx.receiver_count() > 0 {
                        let _ = ctx.ohlcv_tx.send(candles);
                    }
                }
                Ok(_) => {
                    // The venue listed the pair but has no candles in range. Report
                    // once and keep the forming-candle poll alive rather than
                    // re-requesting history every interval.
                    warn!("local market: no {} history for {}", timeframe, ctx.label());
                    history_delivered = true;
                }
                Err(err) => {
                    attempts = attempts.saturating_add(1);
                    warn!(
                        "local market: history fetch for {} failed (attempt {attempts}): {err}",
                        ctx.label()
                    );
                }
            }
        } else if ctx.config.kline {
            // Only the forming candle (and the one before it) can change.
            match local_market::candles(venue, &timeframe, 2, None).await {
                Ok(candles) if !candles.is_empty() => {
                    attempts = 0;
                    let candles = Arc::new(candles);
                    if ctx.ohlcv_tx.receiver_count() > 0 {
                        let _ = ctx.ohlcv_tx.send(candles);
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    attempts = attempts.saturating_add(1);
                    warn!(
                        "local market: candle poll for {} failed (attempt {attempts}): {err}",
                        ctx.label()
                    );
                }
            }
        } else {
            // History was the only reason this loop exists.
            return;
        }
        if wait_or_cancel(&cancel, backoff(base, attempts))
            .await
            .is_none()
        {
            return;
        }
    }
}

/// Start of the bar containing `now`, matching the gateway's `trade_since_current_bar`.
fn current_bar_open(timeframe: &str) -> i64 {
    let frame_ms = crate::data::bridge::BridgeConfig::timeframe_to_ms(timeframe).max(1_000);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    now - now.rem_euclid(frame_ms)
}

// ---------------------------------------------------------------------------
// Unit tests — pure helpers only, no network and no environment
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tick::TradeSide;

    #[test]
    fn poll_overrides_are_clamped_to_a_usable_range() {
        assert_eq!(
            clamp_poll_ms(None, DEFAULT_TICKER_POLL_MS),
            DEFAULT_TICKER_POLL_MS
        );
        assert_eq!(clamp_poll_ms(Some(1_000), DEFAULT_TICKER_POLL_MS), 1_000);
        // Too small would spin the venue's limiter; too large would look frozen.
        assert_eq!(clamp_poll_ms(Some(1), DEFAULT_TICKER_POLL_MS), MIN_POLL_MS);
        assert_eq!(
            clamp_poll_ms(Some(10_000_000), DEFAULT_TICKER_POLL_MS),
            MAX_POLL_MS
        );
        // Zero is a mistake, not a cadence: keep the default.
        assert_eq!(
            clamp_poll_ms(Some(0), DEFAULT_ORDERBOOK_POLL_MS),
            DEFAULT_ORDERBOOK_POLL_MS
        );
    }

    #[test]
    fn backoff_stretches_then_caps() {
        let base = Duration::from_millis(2_000);
        assert_eq!(backoff(base, 0), base);
        assert_eq!(backoff(base, 1), base);
        assert_eq!(backoff(base, 3), Duration::from_millis(6_000));
        assert_eq!(
            backoff(base, 50),
            base * MAX_BACKOFF_FACTOR,
            "a long outage must not stretch the interval for ever"
        );
    }

    fn tick(id: Option<&str>, timestamp_ms: i64, price: f64, amount: f64) -> UnifiedTick {
        let mut tick = UnifiedTick::new(
            "binance",
            "BTC/USDT",
            price,
            amount,
            TradeSide::Buy,
            timestamp_ms,
        );
        tick.trade_id = id.map(str::to_string);
        tick
    }

    #[test]
    fn trade_keys_dedupe_by_id_and_fall_back_to_the_row() {
        let with_id = tick(Some("884422"), 1_000, 50_000.0, 0.5);
        assert_eq!(trade_key(&with_id), "id:884422");
        // Same id, different numbers still means the same fill.
        let same_id = tick(Some("884422"), 2_000, 50_100.0, 0.1);
        assert_eq!(trade_key(&with_id), trade_key(&same_id));

        let idless = tick(None, 1_000, 50_000.0, 0.5);
        assert_eq!(
            trade_key(&idless),
            trade_key(&tick(None, 1_000, 50_000.0, 0.5))
        );
        assert_ne!(
            trade_key(&idless),
            trade_key(&tick(None, 1_000, 50_000.0, 0.6))
        );
        // An empty id is not an identity.
        assert!(trade_key(&tick(Some("  "), 1, 2.0, 3.0)).starts_with("row:"));
    }

    /// Emit pass used by the test: how many keys of `batch` are fresh?
    fn emit(seen: &mut HashSet<String>, batch: &[String]) -> usize {
        batch
            .iter()
            .filter(|key| seen.insert((*key).clone()))
            .count()
    }

    #[test]
    fn rebuilding_the_seen_set_keeps_each_fill_on_the_tape_once() {
        // A session that has already de-duplicated far more fills than the cap.
        let mut seen: HashSet<String> = HashSet::new();
        for index in 0..MAX_TRACKED_TRADES + 10 {
            seen.insert(format!("id:old-{index}"));
        }
        assert!(seen.len() > MAX_TRACKED_TRADES);

        // The newest window arrives and every key in it is fresh.
        let batch: Vec<String> = (0..50).map(|index| format!("id:new-{index}")).collect();
        assert_eq!(
            emit(&mut seen, &batch),
            batch.len(),
            "a new window must print in full"
        );

        reset_seen_to_batch(&mut seen, &batch);
        assert_eq!(seen.len(), batch.len(), "the set shrinks to the batch");
        assert!(seen.len() <= MAX_TRACKED_TRADES, "the set stays bounded");

        // The next poll re-reads an overlapping window: nothing prints twice.
        assert_eq!(
            emit(&mut seen, &batch),
            0,
            "a re-read fill must not reach the tape again"
        );
    }

    #[test]
    fn product_follows_the_declared_catalog_type() {
        let mut config = BridgeConfig::default_dev("binanceusdm", "BTC/USDT:USDT");
        config.set_market_type(crate::data::trade_store::DeskMarket::Futures);
        assert_eq!(product_for(&config), MarketType::Swap);

        config.set_market_type(crate::data::trade_store::DeskMarket::Spot);
        assert_eq!(product_for(&config), MarketType::Spot);
    }

    #[test]
    fn product_falls_back_to_the_symbol_shape() {
        let config = BridgeConfig::default_dev("binance", "BTC/USDT");
        assert_eq!(product_for(&config), MarketType::Spot);

        // A derivative-looking symbol on a venue that advertises derivatives: the
        // catalog contract decides whether it is a swap or a dated future, which is
        // what `set_inferred_market_type` already does for the gateway path. Both
        // map onto the same ccxt account, so the family is what matters here.
        let config = BridgeConfig::default_dev("binanceusdm", "BTC/USDT:USDT");
        assert!(product_for(&config).is_derivative());

        let config = BridgeConfig::default_dev("binancecoinm", "BTC/USD:BTC");
        assert!(product_for(&config).is_derivative());

        // A spot symbol on a venue that lists no spot family keeps the request as
        // given rather than inventing a derivative.
        let config = BridgeConfig::default_dev("binanceusdm", "BTC/USDT");
        assert_eq!(product_for(&config), MarketType::Swap);
    }

    #[test]
    fn bar_open_aligns_to_the_timeframe() {
        let open = current_bar_open("1h");
        assert!(open >= 0);
        assert_eq!(open % 3_600_000, 0, "a 1h bar opens on the hour");
        let open = current_bar_open("5m");
        assert_eq!(open % 300_000, 0);
    }
}
