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
//! subscription at any time. Every channel therefore carries its own supervision: it
//! streams on its own socket, and when that socket cannot serve it — the venue has no
//! pro adapter in this build, the client cannot be created, or the channel fails
//! [`MAX_WATCH_FAILURES`] times in a row (after the shared backoff and one `warn`) — *it
//! and only it* is handed to the matching poller in
//! [`crate::data::local_feed::poll_channel`]. The other three keep streaming, so a bad
//! book never takes the tape down with it. The reverse never happens: a polled channel
//! does not upgrade back to a socket.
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

/// Consecutive book resubscribes before a channel accepts that the venue cannot keep a
/// sequenced book for it and polls REST instead.
pub(crate) const MAX_CHECKSUM_RESUBSCRIBES: u32 = 3;

/// Book resubscribes allowed over a channel's whole life.
///
/// The consecutive streak alone cannot stop a channel that *flaps*: publish one book,
/// go out of sync, resubscribe, publish one book — measured on OKX `SOL/USDT`, where
/// that cycle cost a fresh handshake and snapshot every six seconds and delivered two
/// books in a 25 s window. Resubscribing is not free, so a channel that keeps needing
/// it is better served by the 2 s poller; the lifetime budget bounds that cost without
/// penalising a single hiccup after hours of streaming.
pub(crate) const MAX_LIFETIME_RESYNCS: u32 = 8;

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
    ///
    /// The runtime path goes through
    /// [`crate::data::local_market::TransportChoice::parse`] (which also understands
    /// the settings file); this spelling is kept for the transport matrix tests.
    #[cfg(test)]
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ws" | "websocket" | "socket" => Some(Self::Ws),
            "rest" | "http" | "poll" => Some(Self::Rest),
            _ => None,
        }
    }

    /// The configured choice, resolved as env > settings > default.
    ///
    /// `None` means "nothing was chosen", which keeps the historical behaviour: the
    /// socket where the venue has one, the pollers where it does not. Both the
    /// environment variable and the settings page are read through
    /// [`crate::data::local_market::transport_preference`], so a change in the settings
    /// page takes effect on the next bridge start without a restart.
    pub(crate) fn configured() -> Option<Self> {
        match crate::data::local_market::transport_preference() {
            preference if preference.origin == crate::data::local_market::PrefOrigin::Default => {
                None
            }
            preference => Some(match preference.value {
                crate::data::local_market::TransportChoice::Ws => Transport::Ws,
                crate::data::local_market::TransportChoice::Rest => Transport::Rest,
            }),
        }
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
    channel: local_feed::Channel,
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
    channel: local_feed::Channel,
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

/// Drop one channel's cached client so the next subscription starts from scratch.
///
/// A resubscribe after a checksum error needs a *fresh* book on the venue's side; the
/// ccxt client caches the order book per symbol, so reusing it would replay the same
/// diverged state. Only this channel's entry is removed: the other three sockets keep
/// running on their own clients.
async fn drop_client(exchange: &str, product: MarketType, channel: local_feed::Channel) {
    let exchange = exchange.trim().to_ascii_lowercase();
    let key = ProKey {
        account_type: DeskMarket::from_product(product).ccxt_type(&exchange),
        exchange,
        channel,
    };
    with_clients(|cache| {
        cache.remove(&key);
    });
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
// Channel health
// ---------------------------------------------------------------------------

/// What a channel should do after a `watch_*` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Retry the same subscription after the backoff.
    Retry,
    /// Throw this channel's client away and subscribe again with a fresh one.
    Resubscribe,
    /// The socket cannot serve this channel: poll it over REST instead.
    GiveUp,
}

/// Per-channel socket health.
///
/// Two independent streaks, because the two failures mean different things:
///
/// - **Failures** (transport, venue error) are retried up to
///   [`MAX_WATCH_FAILURES`], then the channel gives up on the socket.
/// - **Staleness errors** (`ChecksumError`, `InvalidNonce`) mean the cached book went
///   out of sync, which is normal and recoverable: ccxt documents it as "reconnect
///   with `watchOrderBook`". They therefore neither count as a failure nor give up
///   immediately — the client is dropped and the channel resubscribes, and only several
///   resubscribes *without a single published update* mean the venue cannot hold a
///   sequenced book for us.
///
/// Any published update clears the failure and consecutive-resync streaks, so a channel
/// that works most of the time keeps its socket. The lifetime resync count is the
/// exception: it never resets, because a channel that flaps forever is not healthy even
/// though every individual cycle published something (see [`MAX_LIFETIME_RESYNCS`]).
#[derive(Debug, Default)]
pub(crate) struct ChannelHealth {
    failures: u32,
    resubscribes: u32,
    resyncs: u32,
}

impl ChannelHealth {
    /// An update reached the pane: the channel is healthy.
    pub(crate) fn on_update(&mut self) {
        self.failures = 0;
        self.resubscribes = 0;
    }

    /// A `watch_*` call failed with an ordinary error.
    pub(crate) fn on_failure(&mut self) -> Verdict {
        self.failures = self.failures.saturating_add(1);
        if self.failures >= MAX_WATCH_FAILURES {
            Verdict::GiveUp
        } else {
            Verdict::Retry
        }
    }

    /// A `watch_*` call reported a stale book (`ChecksumError`, `InvalidNonce`).
    pub(crate) fn on_resync_error(&mut self) -> Verdict {
        self.resubscribes = self.resubscribes.saturating_add(1);
        self.resyncs = self.resyncs.saturating_add(1);
        if self.resubscribes > MAX_CHECKSUM_RESUBSCRIBES || self.resyncs > MAX_LIFETIME_RESYNCS {
            Verdict::GiveUp
        } else {
            Verdict::Resubscribe
        }
    }
}

/// True when a `watch_*` error is ccxt's "resubscribe" signal for a stale book.
///
/// `ChecksumError` (Binance) and `InvalidNonce` (OKX, and every venue that sequences a
/// diff stream) both mean the cached book skipped an update: ccxt documents the
/// recovery as "call `watchOrderBook` again", not as a dead channel. There is no typed
/// variant to match on, so the display text is the contract.
pub(crate) fn is_resync_error(err: &dyn std::fmt::Display) -> bool {
    let text = format!("{err}");
    text.contains("ChecksumError") || text.contains("InvalidNonce")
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
    if mapped.bids.is_empty() || mapped.asks.is_empty() {
        // Venues open a subscription with a partial snapshot, so a one-sided book turns
        // up routinely. Publishing it would blank a side of a book that is still valid,
        // and a depth panel with a missing side is worse than one update older.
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

// ---------------------------------------------------------------------------
// Supervision
// ---------------------------------------------------------------------------

/// Serve one channel for one market: socket where the venue has one, its poller where
/// it does not.
///
/// This is the entry point the shared stream hub uses: one task per (market, channel),
/// so the hub decides *when* a channel runs and this decides *how* it is delivered.
pub(crate) async fn serve(
    ctx: PollContext,
    channel: local_feed::Channel,
    cancel: CancellationToken,
) {
    let transport = choose_transport(Transport::configured(), pro_available(&ctx.config.exchange));
    let exchange = ctx.config.exchange.trim().to_ascii_lowercase();
    let compiled = crate::data::exchange_balance::is_exchange_available(&exchange);
    if transport == Transport::Rest || !compiled {
        debug!(
            "local market: websocket unavailable for {} — polling {} instead",
            ctx.label(),
            channel.as_str()
        );
        local_feed::poll_channel(ctx, channel, cancel).await;
        return;
    }
    serve_channel(ctx, channel, cancel).await;
}

/// Run the socket provider for one bridge.
///
/// Every channel is independent: each gets its own task, its own client and its own
/// route, so a channel that cannot be streamed is polled over REST while the other
/// three keep streaming. A pane only falls back wholesale when the venue has no socket
/// adapter in this build at all.
pub(crate) async fn supervise(ctx: PollContext, cancel: CancellationToken) {
    let transport = choose_transport(Transport::configured(), pro_available(&ctx.config.exchange));
    let exchange = ctx.config.exchange.trim().to_ascii_lowercase();
    let compiled = crate::data::exchange_balance::is_exchange_available(&exchange);
    let channels = local_feed::channels_for(&ctx.config);

    if channels.is_empty() {
        // Nothing wanted: no task, no log line about a source that serves nothing.
        return;
    }
    if transport == Transport::Rest || !compiled {
        debug!(
            "local market: websocket unavailable for {} — polling instead",
            ctx.label()
        );
        local_feed::supervise(ctx, cancel).await;
        return;
    }

    info!(
        "local market: streaming {} over the venue socket [channels={:?}]",
        ctx.label(),
        channels
            .iter()
            .map(|channel| channel.as_str())
            .collect::<Vec<_>>()
    );

    // One task per channel: `serve_channel` decides between the socket and the poller
    // for its own channel, so a channel this venue cannot stream reliably never delays
    // or disturbs the three that can.
    let mut tasks: JoinSet<()> = JoinSet::new();
    for channel in channels {
        let ctx = ctx.clone();
        let cancel = cancel.clone();
        tasks.spawn(async move { serve_channel(ctx, channel, cancel).await });
    }

    cancel.cancelled().await;
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

/// Channels a venue's socket cannot carry reliably, so they are polled from the start.
///
/// Binance's socket book is a REST snapshot plus a *diff* stream guarded by a sequence
/// check: ccxt raises `ChecksumError` as soon as one event is missed, and with four
/// sockets in one process that happens within seconds on a busy pair (measured: a
/// healthy book for ~15 s, then a gap). Each resubscribe costs a fresh snapshot and a
/// re-handshake, and turning the check off would let the book freeze silently instead,
/// which is worse for a depth panel. The REST depth endpoint returns the same levels on
/// a 2 s cadence, so the book is polled and the ticker, tape and candles stay on the
/// socket. This is a *per-venue, per-channel* exception; every other venue streams its
/// book.
fn socket_unreliable(exchange: &str, channel: local_feed::Channel) -> bool {
    let exchange = exchange.trim().to_ascii_lowercase();
    let binance_family = matches!(
        exchange.as_str(),
        "binance" | "binanceusdm" | "binancecoinm" | "binanceus"
    );
    binance_family && channel == local_feed::Channel::Orderbook
}

/// Where one channel's data comes from right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelRoute {
    /// The venue socket.
    Socket,
    /// The REST pollers, for this channel only.
    Rest,
}

/// Serve one channel: socket first, REST polling if the socket cannot carry it.
///
/// The handover is per channel by construction — this task owns one channel, so its
/// failure cannot stop the other three sockets, and the pollers it falls back to cover
/// exactly this channel.
async fn serve_channel(ctx: PollContext, channel: local_feed::Channel, cancel: CancellationToken) {
    if socket_unreliable(&ctx.config.exchange, channel) {
        debug!(
            "local market: {} on {} is polled, not streamed (venue socket cannot carry it)",
            channel.as_str(),
            ctx.label()
        );
        local_feed::poll_channel(ctx, channel, cancel).await;
        return;
    }
    let label = ctx.label();
    // Borrow the pane for the socket attempt, then hand the poller ownership of it.
    let socket = {
        let ctx = ctx.clone();
        let cancel = cancel.clone();
        async move { watch_channel(&ctx, channel, &cancel).await }
    };
    serve_channel_with(channel, &label, socket, || {
        local_feed::poll_channel(ctx, channel, cancel)
    })
    .await;
}

/// The channel-isolation rule, generic over its two arms so it can be tested.
///
/// The socket runs until it succeeds or gives up. On success (the pane is going away)
/// nothing else happens; on failure **this channel and no other** is handed to its
/// poller. Keeping the rule here — instead of inline in [`serve_channel`] — is what
/// makes "the book fell back but the ticker kept streaming" a unit test rather than a
/// claim.
async fn serve_channel_with<SocketFut, PollFn, PollFut>(
    channel: local_feed::Channel,
    label: &str,
    socket: SocketFut,
    poll: PollFn,
) -> ChannelRoute
where
    SocketFut: std::future::Future<Output = anyhow::Result<()>>,
    PollFn: FnOnce() -> PollFut,
    PollFut: std::future::Future<Output = ()>,
{
    match socket.await {
        Ok(()) => ChannelRoute::Socket,
        Err(reason) => {
            warn!(
                "local market: {reason} — polling {} over REST for {label} only",
                channel.as_str()
            );
            poll().await;
            ChannelRoute::Rest
        }
    }
}

/// One channel on the socket: resolve the symbol, then loop on `watch_*`.
///
/// Returns `Ok(())` when the pane is going away and `Err` when this channel has to be
/// polled instead; it never touches another channel's state.
async fn watch_channel(
    ctx: &PollContext,
    channel: local_feed::Channel,
    cancel: &CancellationToken,
) -> anyhow::Result<()> {
    let product = local_feed::product_for(&ctx.config);
    let mut handle = client_for(&ctx.config.exchange, product, channel).await?;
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

    if channel == local_feed::Channel::Ohlcv {
        // A socket only carries the forming candle, so the history the chart needs on
        // attach still comes from REST — exactly like the poller's first pass.
        bootstrap_history(ctx, &unified).await;
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut health = ChannelHealth::default();
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        match guarded(watch_once(ctx, channel, &handle, &unified, &mut seen)).await {
            Ok(published) => {
                if published {
                    health.on_update();
                }
            }
            Err(err) => {
                let verdict = if is_resync_error(&err) {
                    health.on_resync_error()
                } else {
                    health.on_failure()
                };
                match verdict {
                    Verdict::Resubscribe => {
                        // Not a channel failure: the cached book skipped an update, so
                        // ccxt wants a fresh subscription. Drop this channel's client —
                        // a new one resynchronises from a new snapshot — and go again
                        // without penalising the channel.
                        warn!(
                            "local market: {} book for {} went out of sync; resubscribing \
                             ({}/{MAX_CHECKSUM_RESUBSCRIBES})",
                            channel.as_str(),
                            ctx.label(),
                            health.resubscribes
                        );
                        drop_client(&ctx.config.exchange, product, channel).await;
                        handle = client_for(&ctx.config.exchange, product, channel).await?;
                        let mut entry = handle.lock().await;
                        ensure_markets(&mut entry).await?;
                        continue;
                    }
                    Verdict::Retry => {
                        warn!(
                            "local market: {} socket for {} failed (attempt {}/{}): {err}",
                            channel.as_str(),
                            ctx.label(),
                            health.failures,
                            MAX_WATCH_FAILURES
                        );
                    }
                    Verdict::GiveUp => {
                        anyhow::bail!("{err} ({} gave up after retries)", channel.as_str());
                    }
                }
                if local_feed::wait_or_cancel(
                    cancel,
                    local_feed::backoff(RETRY_BASE, health.failures),
                )
                .await
                .is_none()
                {
                    return Ok(());
                }
            }
        }
    }
}

/// Await one `watch_*` call, turning a panic inside the venue client into an error.
///
/// `ccxt-pro` validates some parameters by panicking (a book depth that is not on the
/// venue's menu, for instance) instead of returning an `Err`, and a panic would kill the
/// channel's task silently: the pane would keep a socket that never delivers and never
/// fall back. Unwinding here instead makes it an ordinary channel failure, which the
/// supervision loop already knows how to degrade.
async fn guarded<F>(future: F) -> anyhow::Result<bool>
where
    F: std::future::Future<Output = anyhow::Result<bool>>,
{
    use futures_util::FutureExt;

    match std::panic::AssertUnwindSafe(future).catch_unwind().await {
        Ok(result) => result,
        Err(_) => anyhow::bail!("the venue client panicked; this subscription is unusable"),
    }
}

/// One `watch_*` call: resolves with the next update, publishes it, returns.
///
/// The boolean says whether anything reached a pane: a venue that keeps resolving with
/// unusable data must not look like a healthy channel.
async fn watch_once(
    ctx: &PollContext,
    channel: local_feed::Channel,
    handle: &ProHandle,
    unified: &str,
    seen: &mut HashSet<String>,
) -> anyhow::Result<bool> {
    let exchange = ctx.config.exchange.clone();
    let symbol = ctx.config.symbol.clone();
    match channel {
        local_feed::Channel::Ticker => {
            let ticker = {
                let mut entry = handle.lock().await;
                entry.client.watch_ticker(unified, Params::none()).await?
            };
            let Some(tick) = ticker_tick(&exchange, &symbol, &ticker) else {
                return Ok(false);
            };
            crate::data::feed_stream::publish_tick(ctx, tick);
            Ok(true)
        }
        local_feed::Channel::Orderbook => {
            let depth = ctx.config.orderbook_depth.clamp(1, 500);
            // Always the venue's own default book. Venues accept a fixed menu of depths
            // (Bybit spot: 1, 50, 200, 1000) and ccxt-pro *panics* rather than returning
            // an error for anything else, so a requested depth cannot be passed through
            // safely; the book is trimmed to the pane's depth locally instead. Asking for
            // the full book also keeps Binance's checksum meaningful, which is computed
            // over every level and fails on a truncated subscription.
            let book = {
                let mut entry = handle.lock().await;
                entry
                    .client
                    .watch_order_book(unified, None, Params::none())
                    .await?
            };
            let Some(book) = book_snapshot(&exchange, &symbol, &book, depth as usize) else {
                return Ok(false);
            };
            crate::data::feed_stream::publish_book(ctx, book);
            Ok(true)
        }
        local_feed::Channel::Trades => {
            let trades = {
                let mut entry = handle.lock().await;
                entry
                    .client
                    .watch_trades(unified, None, None, Params::none())
                    .await?
            };
            let fresh = trade_batch(&exchange, &symbol, trades, seen);
            if fresh.is_empty() {
                return Ok(false);
            }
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
            Ok(true)
        }
        local_feed::Channel::Ohlcv => {
            let timeframe = ctx.config.timeframe.clone();
            let rows = {
                let mut entry = handle.lock().await;
                entry
                    .client
                    .watch_ohlcv(unified, Some(&timeframe), None, None, Params::none())
                    .await?
            };
            let candles = candle_batch(&rows);
            if candles.is_empty() {
                return Ok(false);
            }
            crate::data::feed_stream::publish_candles(ctx, candles);
            Ok(true)
        }
    }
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
    use crate::data::bridge::BridgeConfig;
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
    fn the_socket_book_exception_is_per_venue_and_per_channel() {
        // Binance's diff-stream book needs every event in order; we poll that one
        // channel instead of resubscribing for ever.
        for exchange in ["binance", "binanceusdm", "binancecoinm"] {
            assert!(socket_unreliable(exchange, local_feed::Channel::Orderbook));
            // Everything else about the venue still streams.
            assert!(!socket_unreliable(exchange, local_feed::Channel::Ticker));
            assert!(!socket_unreliable(exchange, local_feed::Channel::Trades));
            assert!(!socket_unreliable(exchange, local_feed::Channel::Ohlcv));
        }
        // No other venue is affected, and the exception is channel-specific.
        for exchange in [
            "bybit",
            "okx",
            "kraken",
            "krakenfutures",
            "bitget",
            "hyperliquid",
        ] {
            for channel in [
                local_feed::Channel::Ticker,
                local_feed::Channel::Trades,
                local_feed::Channel::Orderbook,
                local_feed::Channel::Ohlcv,
            ] {
                assert!(
                    !socket_unreliable(exchange, channel),
                    "{exchange} {channel:?}"
                );
            }
        }
    }

    #[test]
    fn the_channel_set_follows_the_pane_flags() {
        let mut config = config();
        config.ticker = true;
        config.trades = false;
        config.orderbook = false;
        config.kline = false;
        config.fetch_history = false;
        assert_eq!(
            local_feed::channels_for(&config),
            vec![local_feed::Channel::Ticker]
        );

        // History alone still needs the candle channel: that is where the chart's
        // replay cache is filled from.
        config.ticker = false;
        config.fetch_history = true;
        assert_eq!(
            local_feed::channels_for(&config),
            vec![local_feed::Channel::Ohlcv]
        );

        config.trades = true;
        config.orderbook = true;
        config.kline = true;
        assert_eq!(
            local_feed::channels_for(&config),
            vec![
                local_feed::Channel::Orderbook,
                local_feed::Channel::Trades,
                local_feed::Channel::Ohlcv
            ]
        );

        // Nothing wanted: no task at all.
        config.trades = false;
        config.orderbook = false;
        config.kline = false;
        config.fetch_history = false;
        assert!(local_feed::channels_for(&config).is_empty());
    }

    #[test]
    fn an_ordinary_failure_gives_up_after_three_tries() {
        assert_eq!(MAX_WATCH_FAILURES, 3);
        let mut health = ChannelHealth::default();
        assert_eq!(health.on_failure(), Verdict::Retry);
        assert_eq!(health.on_failure(), Verdict::Retry);
        assert_eq!(health.on_failure(), Verdict::GiveUp);
        // Staying broken keeps it given up rather than cycling back to retry.
        assert_eq!(health.on_failure(), Verdict::GiveUp);
    }

    #[test]
    fn an_update_clears_both_streaks() {
        let mut health = ChannelHealth::default();
        assert_eq!(health.on_failure(), Verdict::Retry);
        assert_eq!(health.on_failure(), Verdict::Retry);
        health.on_update();
        // Two failures already spent: the streak starts over, so a channel that works
        // most of the time never gives up.
        assert_eq!(health.on_failure(), Verdict::Retry);
        assert_eq!(health.on_failure(), Verdict::Retry);
        assert_eq!(health.on_failure(), Verdict::GiveUp);
    }

    #[test]
    fn a_stale_book_resubscribes_instead_of_counting_a_failure() {
        let mut health = ChannelHealth::default();
        // ccxt's documented answer to a stale book is "subscribe again", not "give up":
        // the first resubscribes must not touch the failure streak at all.
        for _ in 0..MAX_CHECKSUM_RESUBSCRIBES {
            assert_eq!(health.on_resync_error(), Verdict::Resubscribe);
            assert_eq!(health.failures, 0, "a stale book is not a failure");
        }
        // Only a run of resubscribes that never published a single book ends the
        // channel's socket.
        assert_eq!(health.on_resync_error(), Verdict::GiveUp);
    }

    #[test]
    fn a_channel_that_flaps_is_polled_instead_of_handshaking_for_ever() {
        // One book per resubscribe is not health: each cycle costs a handshake and a
        // fresh snapshot, and the pane still only gets a snapshot every few seconds.
        let mut health = ChannelHealth::default();
        let mut published = 0;
        while published < MAX_LIFETIME_RESYNCS {
            assert_eq!(
                health.on_resync_error(),
                Verdict::Resubscribe,
                "a single resubscribe is always worth trying"
            );
            // The consecutive streak resets, so it can never reach the cap on its own.
            health.on_update();
            assert_eq!(health.failures, 0);
            assert_eq!(health.resubscribes, 0);
            published += 1;
        }
        // The lifetime budget is what ends it: the channel moves to its poller.
        assert_eq!(health.on_resync_error(), Verdict::GiveUp);
    }

    #[test]
    fn stale_book_errors_are_recognised_by_their_display_text() {
        let checksum = anyhow::anyhow!(
            "[ChecksumError] binance BTC/USDT : orderbook data checksum validation failed. \
             You can reconnect by calling watchOrderBook again"
        );
        assert!(is_resync_error(&checksum));
        // OKX reports a skipped sequence as a nonce error; the recovery is the same
        // resubscribe, so it must not be counted against the channel.
        assert!(is_resync_error(&anyhow::anyhow!(
            "[InvalidNonce] okx watchOrderBook received invalid nonce"
        )));
        assert!(!is_resync_error(&anyhow::anyhow!(
            "[NetworkError] error sending request"
        )));
        assert!(!is_resync_error(&anyhow::anyhow!("no markets")));
    }

    #[test]
    fn a_stale_book_drops_only_that_channels_client() {
        // The resubscribe path evicts one cache entry: the other channels keep their
        // clients (and their sockets) untouched.
        let exchange = "binance";
        let product = MarketType::Spot;
        let key = |channel| ProKey {
            exchange: exchange.to_string(),
            account_type: DeskMarket::from_product(product).ccxt_type(exchange),
            channel,
        };
        let book = std::sync::Arc::new(tokio::sync::Mutex::new(ProClient {
            exchange: exchange.to_string(),
            account_type: key(local_feed::Channel::Orderbook).account_type,
            client: ccxt_pro::from_id(exchange, None).expect("pro client"),
            markets_loaded: false,
        }));
        let stale_ticker = std::sync::Arc::new(tokio::sync::Mutex::new(ProClient {
            exchange: exchange.to_string(),
            account_type: key(local_feed::Channel::Ticker).account_type,
            client: ccxt_pro::from_id(exchange, None).expect("pro client"),
            markets_loaded: false,
        }));
        with_clients(|cache| {
            cache.insert(key(local_feed::Channel::Orderbook), book.clone());
            cache.insert(key(local_feed::Channel::Ticker), stale_ticker.clone());
        });

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(drop_client(
            exchange,
            product,
            local_feed::Channel::Orderbook,
        ));

        with_clients(|cache| {
            assert!(!cache.contains_key(&key(local_feed::Channel::Orderbook)));
            assert!(cache.contains_key(&key(local_feed::Channel::Ticker)));
            cache.remove(&key(local_feed::Channel::Ticker));
        });
        // Silence the unused handles warning while keeping them alive across the call.
        let _ = (&book, &stale_ticker);
    }

    #[tokio::test]
    async fn a_failing_channel_degrades_alone() {
        use std::sync::atomic::{AtomicBool, Ordering};

        // The book's socket gives up: its REST arm runs, and it reports Rest.
        let book_polled = AtomicBool::new(false);
        let route = serve_channel_with(
            local_feed::Channel::Orderbook,
            "BINANCE BTC/USDT (1m)",
            async { Err(anyhow::anyhow!("book socket gave up")) },
            || async { book_polled.store(true, Ordering::SeqCst) },
        )
        .await;
        assert_eq!(route, ChannelRoute::Rest);
        assert!(book_polled.load(Ordering::SeqCst));

        // The ticker's socket is fine: nothing is polled for it, so the book's failure
        // never touched this channel.
        let ticker_polled = AtomicBool::new(false);
        let route = serve_channel_with(
            local_feed::Channel::Ticker,
            "BINANCE BTC/USDT (1m)",
            async { Ok(()) },
            || async { ticker_polled.store(true, Ordering::SeqCst) },
        )
        .await;
        assert_eq!(route, ChannelRoute::Socket);
        assert!(!ticker_polled.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_panicking_watch_call_falls_back_instead_of_dying_silently() {
        use std::sync::atomic::{AtomicBool, Ordering};

        // ccxt-pro panics on some parameters (a book depth off the venue's menu). A
        // panic that escapes would kill the channel's task with its socket still open:
        // the pane would neither receive data nor ever fall back.
        let guard = guarded(async { panic!("boom") }).await;
        assert!(guard.is_err());
        assert!(guarded(async { Ok(true) }).await.expect("plain result"));

        // Wrapped by the channel rule, the panic is an ordinary failure: this channel
        // goes to its poller and reports Rest.
        let polled = AtomicBool::new(false);
        let route = serve_channel_with(
            local_feed::Channel::Orderbook,
            "KRAKEN BTC/USD (1m)",
            async { guarded(async { panic!("boom") }).await.map(|_| ()) },
            || async { polled.store(true, Ordering::SeqCst) },
        )
        .await;
        assert_eq!(route, ChannelRoute::Rest);
        assert!(polled.load(Ordering::SeqCst));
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

        // Nor may a half-built one: venues push a one-sided book while the other side is
        // still streaming in, and publishing it would blank that side of the panel.
        let one_sided = CcxtOrderBook {
            bids: vec![[100.0, 1.0]],
            asks: Vec::new(),
            ..CcxtOrderBook::default()
        };
        assert!(book_snapshot("binance", "BTC/USDT", &one_sided, 20).is_none());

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
