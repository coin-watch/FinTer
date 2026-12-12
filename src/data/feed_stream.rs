//! Custom-feed provider: any socket or REST endpoint, in any vendor's shape.
//!
//! This is the other source behind the market bridge. ccxt talks to a venue and a
//! *custom feed* is whatever an operator declares in
//! [`crate::data::feed_sources`]. Where it used to accept only FinTer's own frames,
//! it now hands every payload to [`crate::data::normalize`], so a Polygon aggregate, a
//! Databento record, a ccxt row array and a config-only `mapped` body all become the
//! same canonical types — and the panes never learn which vendor answered.
//!
//! # What this module owns, and what it does not
//!
//! Owned here: the transports (WebSocket and REST), reconnection with bounded backoff,
//! the silence watchdog, frame-size limits, sequence tracking with resync, and the
//! snapshot-versus-merge semantics of a book. Owned by [`crate::data::normalize`]:
//! what a payload means, which numbers are usable, and how a value is published.
//!
//! That split is deliberate. A vendor format cannot change when a pane reconnects or
//! how a delta merges, and a transport change cannot alter how a Polygon trade is
//! decoded.
//!
//! # Credentials
//!
//! The handshake presents the feed's own `headers` exactly as written. A feed that
//! declares no usable `apikey`/`Authorization` header is authenticated with the key
//! stored for it in the encrypted credential store ([`crate::data::feed_keys`]), which
//! composes the header its format wants; a declared header always wins, so a feed that
//! still carries a plaintext key keeps working while the operator migrates it. The key
//! is resolved once per connection (and once per REST poll) and is never logged, so
//! saving one is picked up by the next reconnect without a restart.
//!
//! # Frames
//!
//! A native feed still speaks the documented envelope:
//!
//! ```text
//! {"op":"data","channel":"ticker|trades|orderbook|ohlcv","data":<body or [bodies]>}
//! ```
//!
//! `type` is accepted for `op`; `snapshot` and `delta` are accepted for `data` and
//! select replace-versus-merge semantics. `hello`, `ack`, `pong` and
//! `{"op":"error","message":..}` are control frames. A body that omits
//! `exchange`/`symbol` is labelled from the pane's [`BridgeConfig`] rather than
//! dropped.
//!
//! Any other format is decoded per frame (a socket interleaves its subscriptions, so
//! the frame itself says which channel it belongs to), and the frames *we* send come
//! from [`normalize::subscription_frames`]: a vendor feed never receives FinTer's
//! `{"op":"sub"}`.
//!
//! Sequenced frames are gap-checked: a delta whose `seq` skips a number drops the
//! stream until the next snapshot and asks the feed to `resync`, so the panes see a
//! consistent book instead of a stitched one. Exactly `+1` is the only continuous
//! step, and a snapshot is the only thing that restores the stream.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use zeroize::Zeroizing;

use crate::data::bridge::BridgeConfig;
use crate::data::feed_keys;
use crate::data::feed_sources::{self, FeedChannel, FeedKind, FeedSpec};
use crate::data::local_feed::{self, PollContext};
use crate::data::models::OhlcvCandle;
use crate::data::normalize::{
    self, DecodeCtx, MarketEvent, PayloadFormat, native, sanitize, units,
};
use crate::data::orderbook::OrderBook;
use crate::data::tick::UnifiedTick;

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// Largest frame accepted from a feed (1 MiB).
///
/// A book snapshot at full depth is tens of kilobytes; anything at this size is
/// either a mistake or an attempt to make the client allocate. The *data* caps
/// (levels per side, items per frame) live in [`normalize::sanitize`], where every
/// format is held to them.
pub(crate) const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Trade ids remembered to keep the tape exact.
const MAX_TRACKED_TRADES: usize = 8_192;

/// How long a feed may stay silent after subscribing before we say so.
const SILENCE_WARN: Duration = Duration::from_secs(30);

/// Watchdog tick while waiting for frames.
const WATCHDOG_TICK: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// Credentials
// ---------------------------------------------------------------------------

/// Header names that carry a credential. A feed that declares either one has said how it
/// authenticates, and the stored key is never consulted.
const APIKEY_HEADER: &str = "apikey";
const AUTHORIZATION_HEADER: &str = "authorization";

/// The credentials one feed session presents.
///
/// [`effective_headers`] is the whole policy: the feed's declared headers, plus — only
/// when the feed declares no usable `apikey`/`Authorization` of its own — the key stored
/// for it in the encrypted credential store, already composed into the header its format
/// wants by [`feed_keys::headers_for`]. That is why a feed with a stored key needs no
/// `headers` entry at all, and why a key never reaches `feeds.json`.
///
/// Deliberately no `Debug`: the pair it holds may be a credential, and the one value that
/// has to travel in-band or into a `{apikey}` template is kept in [`Zeroizing`] so it is
/// not left in freed memory.
struct FeedAuth {
    headers: Vec<(String, String)>,
    apikey: Option<Zeroizing<String>>,
}

impl FeedAuth {
    /// Resolve the credentials for one connection or one REST task.
    ///
    /// Called per connection rather than per frame: the store is read (and decrypted) once
    /// per session, and a reconnect — or the next REST poll — sees a key saved in the
    /// meantime.
    fn resolve(spec: &FeedSpec) -> Self {
        let headers = effective_headers(spec);
        let apikey = headers
            .iter()
            .find(|(name, _)| name.trim().eq_ignore_ascii_case(APIKEY_HEADER))
            .map(|(_, value)| value.trim())
            .filter(|value| !value.is_empty())
            .map(|value| Zeroizing::new(value.to_string()));
        Self { headers, apikey }
    }

    /// Header pairs for a handshake or a REST request, in the order they are applied.
    fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// The key a format may put in an in-band auth frame or interpolate as `{apikey}`.
    fn apikey(&self) -> Option<&str> {
        self.apikey.as_deref().map(String::as_str)
    }
}

/// The headers one session sends: the feed's own, then the stored key when the feed
/// declares no credential of its own.
///
/// A declared header always wins, which is the back-compat rule and the migration path: a
/// feed carrying a plaintext `apikey` keeps sending exactly that value until the operator
/// moves it into the store. This function only builds the list it returns — it never
/// writes, and nothing here can delete a declared header from `feeds.json`.
fn effective_headers(spec: &FeedSpec) -> Vec<(String, String)> {
    let mut headers = spec.header_pairs().to_vec();
    // A declared `apikey` (the accessor's own rule) or a non-empty `Authorization` means
    // the feed has already said how it authenticates.
    let declares_authorization = headers.iter().any(|(name, value)| {
        !value.trim().is_empty() && name.trim().eq_ignore_ascii_case(AUTHORIZATION_HEADER)
    });
    if spec.apikey().is_some() || declares_authorization {
        return headers;
    }
    for (name, value) in feed_keys::headers_for(&spec.id, spec.format) {
        // A declared pair with this name exists only when it was empty or unusable — the
        // rule above already returned otherwise — so the stored value fills it in for this
        // session while the file keeps what the operator wrote.
        match headers
            .iter_mut()
            .find(|(existing, _)| existing.trim().eq_ignore_ascii_case(&name))
        {
            Some(slot) => slot.1 = value,
            None => headers.push((name, value)),
        }
    }
    headers
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

/// Parse frame text into a JSON value, refusing oversized payloads.
///
/// The size limit is a transport concern (a 1 MiB frame is a mistake or an attempt to
/// make the client allocate), so it stays here; what the frame *means* is the
/// [`normalize`] layer's business.
fn frame_value(text: &str) -> Option<Value> {
    if text.len() > MAX_FRAME_BYTES {
        warn!(
            "feed: dropping a {} byte frame (limit {MAX_FRAME_BYTES})",
            text.len()
        );
        return None;
    }
    match serde_json::from_str::<Value>(text) {
        Ok(value) => Some(value),
        Err(err) => {
            warn!("feed: frame is not JSON: {err}");
            None
        }
    }
}

/// The decode context for one pane reading one feed.
///
/// Carries the vendor's symbol spelling, the session's API key (never logged: either the
/// feed's declared header or the key stored for it), its dataset, the row limit the
/// channel asked for, and — for a `mapped` feed only — the mapping it decodes through.
/// Every decoder gets the same context, which is why a format cannot invent its own notion
/// of "now" or of the pane's identity.
fn decode_ctx<'a>(
    config: &'a BridgeConfig,
    spec: &'a FeedSpec,
    vendor_symbol: &'a str,
    limit: u32,
    now_ms: i64,
    apikey: Option<&'a str>,
) -> normalize::DecodeCtx<'a> {
    let mut ctx = normalize::DecodeCtx::new(&config.exchange, &config.symbol, &config.timeframe)
        .with_vendor_symbol(vendor_symbol)
        .with_limit(limit)
        .with_now(now_ms);
    if let Some(mapping) = spec.mapping.as_ref()
        && spec.format.needs_mapping()
    {
        // Only a `mapped` feed decodes through its mapping; on any other format the
        // key is preserved in the file but never consulted here.
        ctx = ctx.with_mapping(mapping);
    }
    if let Some(apikey) = apikey {
        ctx = ctx.with_apikey(apikey);
    }
    if let Some(dataset) = spec.dataset.as_deref() {
        ctx = ctx.with_dataset(dataset);
    }
    ctx
}

/// Frames a session sends to subscribe to `channel`, in this feed's own protocol.
///
/// A native feed gets FinTer's `{"op":"sub"}`; a vendor gets its protocol's frame and
/// never sees ours. The greeting is native-only for the same reason. `apikey` is the
/// session's credential, which is what a vendor that authenticates in-band puts in its
/// auth frame.
fn subscribe_frames(
    ctx: &PollContext,
    spec: &FeedSpec,
    channel: FeedChannel,
    apikey: Option<&str>,
) -> Vec<Value> {
    let config = &ctx.config;
    let vendor_symbol = spec.vendor_symbol(spec.venue_for(&config.exchange), &config.symbol);
    let limit = channel_limit(config, channel);
    let now = units::now_ms();
    let decode = decode_ctx(config, spec, &vendor_symbol, limit, now, apikey);
    normalize::subscription_frames(spec.format, channel, &decode)
}

/// Re-subscribe after a sequence gap, in the feed's own protocol.
fn resubscribe_frames(
    ctx: &PollContext,
    spec: &FeedSpec,
    channel: FeedChannel,
    apikey: Option<&str>,
) -> Vec<Value> {
    let config = &ctx.config;
    let vendor_symbol = spec.vendor_symbol(spec.venue_for(&config.exchange), &config.symbol);
    let limit = channel_limit(config, channel);
    let now = units::now_ms();
    let decode = decode_ctx(config, spec, &vendor_symbol, limit, now, apikey);
    normalize::resync_frames(spec.format, channel, &decode)
}

/// Frames already sent on one connection, as the exact text the socket received.
///
/// Two channels can name the same vendor subscription — Polygon answers both the
/// ticker and the tape with `XT.*` — and a venue that is subscribed twice answers
/// twice. Comparing whole frames keeps the channels apart: two frames that differ in
/// any byte are two subscriptions and both are sent, so nothing is merged into
/// something the vendor never offered.
///
/// The memory lives for the connection, and a re-subscription after a sequence gap
/// goes through it too. A native `resync` is a different frame from the subscribe it
/// follows, so a gap still reaches the feed; a vendor format reports no gaps at all
/// today, so its resubscribe is never needed after connect.
#[derive(Default)]
struct SentFrames {
    texts: HashSet<String>,
}

impl SentFrames {
    /// The frames in `frames` this connection has not sent yet, ready to send.
    fn fresh(&mut self, frames: Vec<Value>) -> Vec<String> {
        let mut fresh = Vec::with_capacity(frames.len());
        for frame in frames {
            let text = frame.to_string();
            if self.texts.insert(text.clone()) {
                fresh.push(text);
            }
        }
        fresh
    }
}

/// The URL for one REST poll of `channel`.
///
/// `{symbol}` is how *this vendor* spells the pair ([`FeedSpec::vendor_symbol`]), the
/// same string the decoders and the subscribe frames use: a Polygon template asks for
/// `X:BTC-USD`, not for the pane's `BTC/USDT`. `{timeframe}` is the vendor's word for
/// the pane's window, `{limit}` the row budget the channel gets from the pane, and
/// `{exchange}`/`{apikey}` are passed through as declared. The key comes from the
/// session's [`FeedAuth`], so a stored key expands into `{apikey}` exactly like a
/// declared header does. A feed with no `symbol` key resolves to the pane symbol, so a
/// feed written before the key existed is unchanged.
fn rest_url(
    spec: &FeedSpec,
    config: &BridgeConfig,
    channel: FeedChannel,
    template: &str,
    apikey: Option<&str>,
) -> String {
    let vendor_symbol = spec.vendor_symbol(spec.venue_for(&config.exchange), &config.symbol);
    let vars = feed_sources::TemplateVars {
        exchange: spec.venue_for(&config.exchange),
        symbol: &vendor_symbol,
        timeframe: spec.vendor_timeframe(&config.timeframe),
        limit: channel_limit(config, channel),
        apikey,
    };
    feed_sources::expand_template(template, &vars)
}

// ---------------------------------------------------------------------------
// Stream state
// ---------------------------------------------------------------------------

/// Per-connection state: sequence numbers, books under construction and the tape's
/// de-duplication memory.
#[derive(Default)]
pub(crate) struct FeedState {
    /// Feed id, for log lines that must name the feed the operator declared.
    id: String,
    last_seq: HashMap<FeedChannel, u64>,
    awaiting_snapshot: HashSet<FeedChannel>,
    books: HashMap<FeedChannel, OrderBook>,
    trade_keys: HashSet<String>,
}

impl FeedState {
    pub(crate) fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            ..Self::default()
        }
    }

    /// Apply one native frame, returning the channel a `resync` must be requested for.
    ///
    /// Everything it touches is bounded: one book per channel, one sequence number per
    /// channel, and a trade-id set that is rebuilt (never emptied) once it grows past
    /// [`MAX_TRACKED_TRADES`], so a long session cannot reprint the tape.
    pub(crate) fn handle(
        &mut self,
        frame: native::FeedFrame,
        ctx: &PollContext,
    ) -> Option<FeedChannel> {
        let data = match frame {
            native::FeedFrame::Control(native::ControlFrame::Error(message)) => {
                warn!("feed {}: server reported an error: {message}", self.id);
                return None;
            }
            native::FeedFrame::Control(native::ControlFrame::Hello) => {
                debug!("feed {}: hello", self.id);
                return None;
            }
            native::FeedFrame::Control(native::ControlFrame::Ack) => return None,
            native::FeedFrame::Control(native::ControlFrame::Pong) => return None,
            native::FeedFrame::Data(data) => data,
        };

        // Gap check: a delta that skips a sequence number means state was missed, so
        // drop the stream until a snapshot resets it.
        if let Some(seq) = data.seq {
            if let Some(last) = self.last_seq.get(&data.channel).copied()
                && !data.snapshot
                // Exactly +1 is the only continuous step.
                && seq > last.saturating_add(1)
            {
                warn!(
                    "feed {}: sequence gap on {} ({last} -> {seq}); dropping deltas until \
                     the next snapshot",
                    self.id,
                    data.channel.as_str()
                );
                self.last_seq.insert(data.channel, seq);
                self.awaiting_snapshot.insert(data.channel);
                self.books.remove(&data.channel);
                return Some(data.channel);
            }
            self.last_seq.insert(data.channel, seq);
        }

        if !data.snapshot && self.awaiting_snapshot.contains(&data.channel) {
            debug!(
                "feed {}: holding {} delta until the next snapshot",
                self.id,
                data.channel.as_str()
            );
            return None;
        }
        if data.snapshot {
            self.awaiting_snapshot.remove(&data.channel);
        }

        // The pane's identity and clock, in the one shape every decoder takes.
        let identity = DecodeCtx::new(
            &ctx.config.exchange,
            &ctx.config.symbol,
            &ctx.config.timeframe,
        );

        match data.channel {
            FeedChannel::Ticker => {
                for tick in native::ticks(&data.body, &identity) {
                    if !normalize::matches_pane(&identity, &tick.exchange, &tick.symbol) {
                        continue;
                    }
                    normalize::publish_tick(ctx, normalize::adopt_identity(tick, &identity));
                }
                None
            }
            FeedChannel::Trades => {
                let ticks: Vec<MarketEvent> = native::ticks(&data.body, &identity)
                    .into_iter()
                    .filter(|tick| normalize::matches_pane(&identity, &tick.exchange, &tick.symbol))
                    .map(|tick| MarketEvent::Trade(normalize::adopt_identity(tick, &identity)))
                    .collect();
                self.publish_events(ticks, ctx);
                None
            }
            FeedChannel::Orderbook => {
                let Some(update) = native::book_update(&data.body, &identity, !data.snapshot)
                else {
                    debug!("feed {}: dropping an unusable order book body", self.id);
                    return None;
                };
                if !normalize::matches_pane(&identity, &update.exchange, &update.symbol) {
                    // Another pair's book on a multiplexed feed: not this pane's.
                    return None;
                }
                let update = native::BookUpdate {
                    exchange: ctx.config.exchange.clone(),
                    symbol: ctx.config.symbol.clone(),
                    ..update
                };
                // Snapshot replaces, delta merges into the book this stream built.
                let (mut bids, mut asks) = if data.snapshot {
                    (update.bids.clone(), update.asks.clone())
                } else {
                    let stored = self.books.remove(&data.channel).unwrap_or_else(|| {
                        OrderBook::new(
                            update.exchange.clone(),
                            update.symbol.clone(),
                            Vec::new(),
                            Vec::new(),
                            update.timestamp_ms,
                        )
                    });
                    (stored.bids, stored.asks)
                };
                if !data.snapshot {
                    sanitize::merge_levels(&mut bids, &update.bids);
                    sanitize::merge_levels(&mut asks, &update.asks);
                }
                if bids.is_empty() && asks.is_empty() {
                    debug!("feed {}: dropping an empty order book", self.id);
                    return None;
                }
                let Some(book) = sanitize::book(
                    &update.exchange,
                    &update.symbol,
                    bids,
                    asks,
                    update.timestamp_ms,
                    update.nonce,
                ) else {
                    debug!("feed {}: dropping an empty order book", self.id);
                    return None;
                };
                self.books.insert(data.channel, book.clone());
                normalize::publish_book(ctx, book);
                None
            }
            FeedChannel::Ohlcv => {
                let candles = native::candles(&data.body);
                if candles.is_empty() {
                    debug!(
                        "feed {}: dropping a candle body with no usable candle",
                        self.id
                    );
                    return None;
                }
                normalize::publish_candles(ctx, candles);
                None
            }
        }
    }

    /// Apply already-decoded events from a vendor format.
    ///
    /// The tape's de-duplication is the one piece of state a decoder cannot own (it
    /// needs to have seen earlier frames), so it stays here and applies to every
    /// format: a vendor that re-sends an overlapping window prints each fill once.
    pub(crate) fn publish_events(&mut self, events: Vec<MarketEvent>, ctx: &PollContext) {
        if events.is_empty() {
            return;
        }
        let mut fresh: Vec<MarketEvent> = Vec::with_capacity(events.len());
        let mut batch_keys: Vec<String> = Vec::new();
        for event in events {
            match event {
                MarketEvent::Trade(tick) => {
                    let key = local_feed::trade_key(&tick);
                    if self.trade_keys.insert(key.clone()) {
                        fresh.push(MarketEvent::Trade(tick));
                    }
                    batch_keys.push(key);
                }
                other => fresh.push(other),
            }
        }
        if self.trade_keys.len() > MAX_TRACKED_TRADES {
            // Rebuild from this batch, never clear: the next frame overlaps it.
            self.trade_keys.clear();
            self.trade_keys.extend(batch_keys);
        }
        normalize::publish(fresh, ctx);
    }
}

// ---------------------------------------------------------------------------
// Supervision
// ---------------------------------------------------------------------------

/// Run the provider for one bridge until it is dropped.
///
/// `ws` feeds reconnect with the local feed's bounded backoff; `rest` feeds poll each
/// configured channel on its own task so a slow endpoint cannot starve another.
pub(crate) async fn supervise(ctx: PollContext, spec: FeedSpec, cancel: CancellationToken) {
    if ctx.config.exchange.trim().is_empty() || ctx.config.symbol.trim().is_empty() {
        warn!(
            "feed {}: pane has no exchange/symbol; nothing to subscribe to",
            spec.id
        );
        return;
    }

    let channels = subscriptions(&ctx.config, &spec);
    if channels.is_empty() {
        warn!(
            "feed {}: declares {:?} but this pane needs none of them",
            spec.id, spec.channels
        );
        return;
    }
    info!(
        "feed {}: starting {} feed for {} {} on {:?}",
        spec.id,
        spec.kind.as_str(),
        ctx.config.exchange,
        ctx.config.symbol,
        channels
    );

    match spec.kind {
        FeedKind::Ws => ws_loop(ctx, spec, cancel).await,
        FeedKind::Rest => rest_loop(ctx, spec, channels, cancel).await,
    }
}

/// Channels the pane needs, intersected with what the feed declares.
pub(crate) fn subscriptions(config: &BridgeConfig, spec: &FeedSpec) -> Vec<FeedChannel> {
    let wanted = [
        (config.ticker, FeedChannel::Ticker),
        (config.trades, FeedChannel::Trades),
        (config.orderbook, FeedChannel::Orderbook),
        (config.kline || config.fetch_history, FeedChannel::Ohlcv),
    ];
    let mut channels = Vec::new();
    for (needed, channel) in wanted {
        if !needed {
            continue;
        }
        if spec.speaks(channel) {
            channels.push(channel);
        } else {
            debug!(
                "feed {}: pane needs {} but the feed does not declare it",
                spec.id,
                channel.as_str()
            );
        }
    }
    channels
}

fn channel_limit(config: &BridgeConfig, channel: FeedChannel) -> u32 {
    match channel {
        FeedChannel::Ticker => 1,
        FeedChannel::Trades => config.trade_limit.clamp(1, 1_000),
        FeedChannel::Orderbook => config.orderbook_depth.clamp(1, 500),
        FeedChannel::Ohlcv => config.ohlcv_limit.clamp(1, 5_000),
    }
}

// ---------------------------------------------------------------------------
// WebSocket provider
// ---------------------------------------------------------------------------

async fn ws_loop(ctx: PollContext, spec: FeedSpec, cancel: CancellationToken) {
    let base = Duration::from_millis(crate::data::feed_sources::DEFAULT_FEED_POLL_MS);
    let mut attempts: u32 = 0;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match ws_session(&ctx, &spec, &cancel).await {
            Ok(()) => {
                attempts = 0;
                if cancel.is_cancelled() {
                    return;
                }
                debug!("feed {}: socket closed; reconnecting", spec.id);
            }
            Err(err) => {
                attempts = attempts.saturating_add(1);
                // The error text describes the transport; header values never reach it.
                warn!(
                    "feed {}: {err} (attempt {attempts}); retrying in {:?}",
                    spec.id,
                    local_feed::backoff(base, attempts)
                );
            }
        }
        if local_feed::wait_or_cancel(&cancel, local_feed::backoff(base, attempts))
            .await
            .is_none()
        {
            return;
        }
    }
}

/// One connection: handshake, subscribe, read until the socket or the pane goes away.
async fn ws_session(
    ctx: &PollContext,
    spec: &FeedSpec,
    cancel: &CancellationToken,
) -> anyhow::Result<()> {
    // One resolution per connection: a key saved while this pane runs reaches the feed on
    // the next reconnect, and no frame on this connection re-reads the store.
    let auth = FeedAuth::resolve(spec);
    let mut request = spec
        .url
        .as_str()
        .into_client_request()
        .map_err(|err| anyhow::anyhow!("invalid feed URL: {err}"))?;
    for (name, value) in auth.headers() {
        let header_name =
            tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow::anyhow!("header `{name}` is not a valid name"))?;
        let header_value = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value)
            .map_err(|_| anyhow::anyhow!("header `{name}` has an invalid value"))?;
        request.headers_mut().insert(header_name, header_value);
    }

    let (mut socket, _) = connect_async(request).await?;
    // The greeting belongs to FinTer's own protocol: a vendor socket would see an
    // `{"op":"hello"}` it never asked for, so only a native feed gets one.
    if spec.format == PayloadFormat::Native {
        socket
            .send(Message::Text(native::hello_frame().to_string()))
            .await?;
    }
    // One send per distinct frame: two channels that name the same vendor
    // subscription must not subscribe twice on this connection.
    let mut sent = SentFrames::default();
    for channel in subscriptions(&ctx.config, spec) {
        for text in sent.fresh(subscribe_frames(ctx, spec, channel, auth.apikey())) {
            socket.send(Message::Text(text)).await?;
        }
    }
    let vendor_symbol =
        spec.vendor_symbol(spec.venue_for(&ctx.config.exchange), &ctx.config.symbol);

    let mut state = FeedState::new(&spec.id);
    let mut last_frame = Instant::now();
    let mut silence_reported = false;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tokio::time::sleep(WATCHDOG_TICK) => {
                if !silence_reported && last_frame.elapsed() >= SILENCE_WARN {
                    silence_reported = true;
                    // A feed that accepts the handshake and then says nothing is a
                    // configuration problem, not a transient one: say so once.
                    warn!(
                        "feed {}: no frames for {}s after subscribing (exchange={} symbol={}); \
                         check the feed's frame contract",
                        spec.id,
                        last_frame.elapsed().as_secs(),
                        ctx.config.exchange,
                        ctx.config.symbol
                    );
                }
            }
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    last_frame = Instant::now();
                    let Some(value) = frame_value(&text) else { continue };
                    let resync = if spec.format == PayloadFormat::Native {
                        match native::parse_frame(&value) {
                            Some(frame) => state.handle(frame, ctx),
                            None => None,
                        }
                    } else {
                        let decode = decode_ctx(
                            &ctx.config,
                            spec,
                            &vendor_symbol,
                            0,
                            units::now_ms(),
                            auth.apikey(),
                        );
                        match normalize::decode_ws(spec.format, &value, &decode) {
                            Ok(events) => {
                                state.publish_events(events, ctx);
                                None
                            }
                            Err(err) => {
                                // A frame this format cannot read is a feed problem,
                                // not a transport one: name it once per frame.
                                debug!("feed {}: {err}", spec.id);
                                None
                            }
                        }
                    };
                    if let Some(channel) = resync {
                        // The same memory, so a resync cannot re-send a frame this
                        // connection already sent. A native `resync` is its own verb
                        // and therefore always goes out; a vendor's resubscribe is its
                        // subscribe frame again, which this connection has sent.
                        for text in sent.fresh(resubscribe_frames(
                            ctx,
                            spec,
                            channel,
                            auth.apikey(),
                        )) {
                            let _ = socket.send(Message::Text(text)).await;
                        }
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Close(_))) => return Ok(()),
                Some(Ok(_)) => {}
                Some(Err(err)) => return Err(err.into()),
                None => return Ok(()),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// REST provider
// ---------------------------------------------------------------------------

async fn rest_loop(
    ctx: PollContext,
    spec: FeedSpec,
    channels: Vec<FeedChannel>,
    cancel: CancellationToken,
) {
    let client = reqwest::Client::new();
    let mut tasks: Vec<JoinHandle<()>> = Vec::new();
    for channel in channels {
        let Some(template) = spec.rest.for_channel(channel).map(str::to_string) else {
            // Declaring a channel without a template is allowed; the pane simply gets
            // nothing on it, and saying why once beats polling nothing.
            debug!(
                "feed {}: no rest.{} template; leaving that channel silent",
                spec.id,
                channel.template_key()
            );
            continue;
        };
        tasks.push(tokio::spawn(rest_channel_loop(
            ctx.clone(),
            spec.clone(),
            channel,
            template,
            client.clone(),
            cancel.clone(),
        )));
    }
    if tasks.is_empty() {
        warn!(
            "feed {}: a rest feed with no usable template for the channels this pane needs",
            spec.id
        );
        return;
    }

    cancel.cancelled().await;
    for task in tasks {
        let _ = task.await;
    }
}

async fn rest_channel_loop(
    ctx: PollContext,
    spec: FeedSpec,
    channel: FeedChannel,
    template: String,
    client: reqwest::Client,
    cancel: CancellationToken,
) {
    let interval = spec.interval_for(channel);
    let mut state = FeedState::new(&spec.id);
    let mut attempts: u32 = 0;
    let vendor_symbol =
        spec.vendor_symbol(spec.venue_for(&ctx.config.exchange), &ctx.config.symbol);

    loop {
        if cancel.is_cancelled() {
            return;
        }
        // Resolved per poll, not per task: the URL itself carries `{apikey}` and the
        // header is the credential, so a key saved while this pane runs is used on the
        // next tick instead of after a restart. One small file read (and one cached
        // decrypt) per HTTP request is the price of that.
        let auth = FeedAuth::resolve(&spec);
        let url = rest_url(&spec, &ctx.config, channel, &template, auth.apikey());
        match fetch_json(&client, &url, &auth).await {
            Ok(value) if spec.format == PayloadFormat::Native => {
                attempts = 0;
                // Accept the envelope or a bare body; a bare body is the channel's
                // shape, which is what most simple endpoints return.
                let frames = match native::parse_frame(&value) {
                    Some(frame) => vec![frame],
                    None => vec![native::FeedFrame::Data(native::FeedData {
                        channel,
                        seq: None,
                        snapshot: true,
                        body: value,
                    })],
                };
                for frame in frames {
                    state.handle(frame, &ctx);
                }
            }
            Ok(value) => {
                attempts = 0;
                let decode = decode_ctx(
                    &ctx.config,
                    &spec,
                    &vendor_symbol,
                    channel_limit(&ctx.config, channel),
                    units::now_ms(),
                    auth.apikey(),
                );
                match normalize::decode_rest(spec.format, channel, &value, &decode) {
                    Ok(events) => state.publish_events(events, &ctx),
                    Err(err) => debug!(
                        "feed {}: {} poll decoded nothing: {err}",
                        spec.id,
                        channel.as_str()
                    ),
                }
            }
            Err(err) => {
                attempts = attempts.saturating_add(1);
                warn!(
                    "feed {}: {} poll failed (attempt {attempts}): {err}",
                    spec.id,
                    channel.as_str()
                );
            }
        }
        let wait = if attempts == 0 {
            interval
        } else {
            local_feed::backoff(interval, attempts)
        };
        if local_feed::wait_or_cancel(&cancel, wait).await.is_none() {
            return;
        }
    }
}

/// One REST request with the session's credentials, decoded as JSON.
///
/// The headers are the session's ([`FeedAuth`]): a bare error text is all a caller ever
/// sees, because a header value never reaches an error or a log line.
async fn fetch_json(client: &reqwest::Client, url: &str, auth: &FeedAuth) -> anyhow::Result<Value> {
    let mut request = client.get(url).timeout(Duration::from_secs(15));
    for (name, value) in auth.headers() {
        let header_name =
            tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow::anyhow!("header `{name}` is not a valid name"))?;
        let header_value = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value)
            .map_err(|_| anyhow::anyhow!("header `{name}` has an invalid value"))?;
        request = request.header(header_name.as_str(), header_value.as_bytes());
    }
    let response = request.send().await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        anyhow::bail!("HTTP {status}");
    }
    if text.len() > MAX_FRAME_BYTES {
        anyhow::bail!("response of {} bytes exceeds the frame limit", text.len());
    }
    Ok(serde_json::from_str(&text)?)
}

// ---------------------------------------------------------------------------
// History and snapshot entry points used by the bridge
// ---------------------------------------------------------------------------

/// Candles from one REST body, whatever format the feed speaks.
fn decode_history(
    spec: &FeedSpec,
    config: &BridgeConfig,
    value: &Value,
    apikey: Option<&str>,
) -> Vec<OhlcvCandle> {
    if spec.format == PayloadFormat::Native {
        // Native accepts the envelope or a bare body, exactly as before.
        let body = match native::parse_frame(value) {
            Some(native::FeedFrame::Data(data)) => data.body,
            _ => value.clone(),
        };
        return native::candles(&body);
    }
    let vendor_symbol = spec.vendor_symbol(spec.venue_for(&config.exchange), &config.symbol);
    let decode = decode_ctx(
        config,
        spec,
        &vendor_symbol,
        config.ohlcv_limit.clamp(1, 5_000),
        units::now_ms(),
        apikey,
    );
    match normalize::decode_rest(spec.format, FeedChannel::Ohlcv, value, &decode) {
        Ok(events) => events
            .into_iter()
            .find_map(|event| match event {
                MarketEvent::Candles(candles) => Some(candles),
                _ => None,
            })
            .unwrap_or_default(),
        Err(err) => {
            debug!("feed {}: history did not decode: {err}", spec.id);
            Vec::new()
        }
    }
}

/// One ticker tick from one REST body, whatever format the feed speaks.
fn decode_snapshot_tick(
    spec: &FeedSpec,
    config: &BridgeConfig,
    value: &Value,
    apikey: Option<&str>,
) -> Option<UnifiedTick> {
    if spec.format == PayloadFormat::Native {
        let body = match native::parse_frame(value) {
            Some(native::FeedFrame::Data(data)) => data.body,
            _ => value.clone(),
        };
        let identity = DecodeCtx::new(&config.exchange, &config.symbol, &config.timeframe);
        return native::ticks(&body, &identity).into_iter().next();
    }
    let vendor_symbol = spec.vendor_symbol(spec.venue_for(&config.exchange), &config.symbol);
    let decode = decode_ctx(config, spec, &vendor_symbol, 1, units::now_ms(), apikey);
    match normalize::decode_rest(spec.format, FeedChannel::Ticker, value, &decode) {
        Ok(events) => events.into_iter().find_map(|event| match event {
            MarketEvent::Ticker(tick) => Some(tick),
            _ => None,
        }),
        Err(err) => {
            debug!("feed {}: ticker snapshot did not decode: {err}", spec.id);
            None
        }
    }
}

/// Candle history from a feed's `rest.ohlcv` template.
///
/// A socket-only feed has no history endpoint; the error says exactly which knob to
/// turn, because the chart surfaces this text in its error state.
pub(crate) async fn fetch_history(
    spec: &FeedSpec,
    config: &BridgeConfig,
    until: Option<i64>,
) -> anyhow::Result<Vec<OhlcvCandle>> {
    let Some(template) = spec.rest.ohlcv.as_deref() else {
        anyhow::bail!(
            "feed {} has no ohlcv history endpoint — configure rest.ohlcv, or pick the \
             ccxt source for this pane",
            spec.id
        );
    };
    let auth = FeedAuth::resolve(spec);
    let url = rest_url(spec, config, FeedChannel::Ohlcv, template, auth.apikey());
    let client = reqwest::Client::new();
    let value = fetch_json(&client, &url, &auth).await?;
    let mut candles = decode_history(spec, config, &value, auth.apikey());
    if let Some(until) = until {
        candles.retain(|candle| candle.timestamp < until);
    }
    let limit = config.ohlcv_limit.max(1) as usize;
    if candles.len() > limit {
        let excess = candles.len() - limit;
        candles.drain(..excess);
    }
    if candles.is_empty() {
        anyhow::bail!("feed {} returned no candles for this window", spec.id);
    }
    Ok(candles)
}

/// One ticker snapshot from a feed's `rest.ticker` template.
pub(crate) async fn fetch_ticker(spec: &FeedSpec, config: &BridgeConfig) -> Option<UnifiedTick> {
    let Some(template) = spec.rest.ticker.as_deref() else {
        warn!(
            "feed {} has no rest.ticker endpoint — configure rest.ticker, or pick the ccxt \
             source for this pane",
            spec.id
        );
        return None;
    };
    let auth = FeedAuth::resolve(spec);
    let url = rest_url(spec, config, FeedChannel::Ticker, template, auth.apikey());
    let client = reqwest::Client::new();
    match fetch_json(&client, &url, &auth).await {
        Ok(value) => decode_snapshot_tick(spec, config, &value, auth.apikey()),
        Err(err) => {
            warn!("feed {}: ticker snapshot failed: {err}", spec.id);
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests — pure: no network, no filesystem, no real config dir
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::bridge::BridgeConfig;
    use crate::data::tick::TradeSide;
    use std::sync::Arc;
    use tokio::sync::broadcast;

    fn config() -> BridgeConfig {
        let mut config = BridgeConfig::default_dev("binance", "BTC/USDT");
        // Pin every fixture to the venue route: these tests decode and publish frames
        // and never dispatch on the source, so pinning keeps them independent of any
        // feed a layout in another test might name.
        config.source = crate::data::local_market::MarketSource::Local;
        config
    }

    /// The broadcast fan-out a pane gets from `Bridge`, plus the shared poll slots.
    struct Harness {
        ctx: PollContext,
        tick_rx: broadcast::Receiver<Arc<UnifiedTick>>,
        trade_rx: broadcast::Receiver<Arc<UnifiedTick>>,
        book_rx: broadcast::Receiver<Arc<OrderBook>>,
        candle_rx: broadcast::Receiver<Arc<Vec<OhlcvCandle>>>,
    }

    fn context() -> Harness {
        let (tick_tx, tick_rx) = broadcast::channel(16);
        let (trade_tx, trade_rx) = broadcast::channel(16);
        let (ob_tx, book_rx) = broadcast::channel(16);
        let (ohlcv_tx, candle_rx) = broadcast::channel(16);
        let ctx = PollContext {
            config: config(),
            tick_tx,
            trade_tx,
            ob_tx,
            ohlcv_tx,
            history: Arc::new(std::sync::Mutex::new(None)),
            last_tick: Arc::new(std::sync::Mutex::new(None)),
            last_book: Arc::new(std::sync::Mutex::new(None)),
        };
        Harness {
            ctx,
            tick_rx,
            trade_rx,
            book_rx,
            candle_rx,
        }
    }

    fn frame(json: &str) -> native::FeedFrame {
        native::parse_frame(&serde_json::from_str(json).expect("json")).expect("frame")
    }

    // -- state: routing, gaps, resync --------------------------------------

    #[test]
    fn a_ticker_frame_reaches_the_price_channel() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        let parsed = frame(
            r#"{"op":"data","channel":"ticker","data":{"price":47000.5,"amount":0.0,
                "side":"unknown","timestamp_ms":1796739000000}}"#,
        );
        assert!(state.handle(parsed, &harness.ctx).is_none());
        let tick = harness.tick_rx.try_recv().expect("a tick");
        assert_eq!(tick.symbol, "BTC/USDT");
        assert_eq!(tick.price, 47000.5);
        assert!(harness.ctx.last_tick.lock().unwrap().is_some());
    }

    #[test]
    fn a_book_frame_reaches_the_depth_channel() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        state.handle(
            frame(
                r#"{"op":"snapshot","channel":"orderbook","data":{"bids":[{"price":100.0,"quantity":1.0}],
                    "asks":[{"price":101.0,"quantity":2.0}]}}"#,
            ),
            &harness.ctx,
        );
        let book = harness.book_rx.try_recv().expect("a book");
        assert_eq!(book.best_bid(), Some(100.0));
        assert_eq!(book.best_ask(), Some(101.0));
        assert!(harness.ctx.last_book.lock().unwrap().is_some());
    }

    #[test]
    fn a_candle_frame_reaches_the_chart_channel_and_the_replay_cache() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        state.handle(
            frame(
                r#"{"op":"delta","channel":"ohlcv","data":{"timestamp":1796739000000,
                    "open":1.0,"high":2.0,"low":0.5,"close":1.5,"volume":3.0}}"#,
            ),
            &harness.ctx,
        );
        assert_eq!(harness.candle_rx.try_recv().expect("candles").len(), 1);
        let cached = harness.ctx.history.lock().unwrap().clone().expect("cached");
        assert_eq!(cached.len(), 1);
    }

    #[test]
    fn trades_are_deduplicated_by_id() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        let frame_json = r#"{"op":"delta","channel":"trades","data":[
            {"price":47000.0,"amount":1.0,"side":"buy","trade_id":"a"},
            {"price":47001.0,"amount":1.0,"side":"sell","trade_id":"b"}]}"#;
        state.handle(frame(frame_json), &harness.ctx);
        assert_eq!(
            harness
                .trade_rx
                .try_recv()
                .expect("first")
                .trade_id
                .as_deref(),
            Some("a")
        );
        assert_eq!(
            harness
                .trade_rx
                .try_recv()
                .expect("second")
                .trade_id
                .as_deref(),
            Some("b")
        );

        // The same window again prints nothing.
        state.handle(frame(frame_json), &harness.ctx);
        assert!(
            harness.trade_rx.try_recv().is_err(),
            "a re-read fill must not reprint"
        );
    }

    #[test]
    fn a_vendor_feed_gets_the_same_tape_deduplication() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        let events = || {
            vec![MarketEvent::Trade(UnifiedTick::new(
                "binance",
                "BTC/USDT",
                47_000.0,
                1.0,
                TradeSide::Buy,
                1_796_739_000_000,
            ))]
        };
        state.publish_events(events(), &harness.ctx);
        assert_eq!(harness.trade_rx.try_recv().expect("first").price, 47_000.0);
        state.publish_events(events(), &harness.ctx);
        assert!(
            harness.trade_rx.try_recv().is_err(),
            "a decoded fill arriving twice prints once"
        );
    }

    #[test]
    fn a_sequence_gap_asks_for_a_resync_and_holds_deltas() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        let tick = |seq: u64| {
            format!(
                r#"{{"op":"delta","channel":"ticker","seq":{seq},"data":{{"price":47000.0,"amount":0.0}}}}"#
            )
        };
        assert!(state.handle(frame(&tick(1)), &harness.ctx).is_none());
        assert!(harness.tick_rx.try_recv().is_ok());
        assert!(state.handle(frame(&tick(2)), &harness.ctx).is_none());
        assert!(harness.tick_rx.try_recv().is_ok());

        // 3 never arrives: the next delta is a gap.
        let resync = state.handle(frame(&tick(5)), &harness.ctx);
        assert_eq!(resync, Some(FeedChannel::Ticker));
        assert!(
            harness.tick_rx.try_recv().is_err(),
            "the gapped delta is dropped"
        );

        // Deltas stay dropped until a snapshot resets the stream.
        assert!(state.handle(frame(&tick(6)), &harness.ctx).is_none());
        assert!(harness.tick_rx.try_recv().is_err());
        state.handle(
            frame(r#"{"op":"snapshot","channel":"ticker","seq":7,"data":{"price":47000.0,"amount":0.0}}"#),
            &harness.ctx,
        );
        assert!(
            harness.tick_rx.try_recv().is_ok(),
            "a snapshot restores the stream"
        );
        assert!(state.handle(frame(&tick(8)), &harness.ctx).is_none());
        assert!(harness.tick_rx.try_recv().is_ok());
    }

    #[test]
    fn a_gap_forgets_the_stale_book() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        state.handle(
            frame(
                r#"{"op":"snapshot","channel":"orderbook","seq":1,
                    "data":{"bids":[{"price":100.0,"quantity":1.0}],"asks":[{"price":101.0,"quantity":1.0}]}}"#,
            ),
            &harness.ctx,
        );
        assert!(harness.book_rx.try_recv().is_ok());
        let resync = state.handle(
            frame(
                r#"{"op":"delta","channel":"orderbook","seq":9,
                    "data":{"bids":[{"price":99.0,"quantity":1.0}],"asks":[]}}"#,
            ),
            &harness.ctx,
        );
        assert_eq!(resync, Some(FeedChannel::Orderbook));
        // The next snapshot rebuilds from scratch: the stale 100.0 bid is gone.
        state.handle(
            frame(
                r#"{"op":"snapshot","channel":"orderbook","seq":10,
                    "data":{"bids":[{"price":98.0,"quantity":1.0}],"asks":[{"price":101.0,"quantity":1.0}]}}"#,
            ),
            &harness.ctx,
        );
        let book = harness.book_rx.try_recv().expect("book");
        assert_eq!(book.bids.len(), 1);
        assert_eq!(book.best_bid(), Some(98.0));
    }

    #[test]
    fn a_delta_merges_into_the_book_the_stream_built() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        state.handle(
            frame(
                r#"{"op":"snapshot","channel":"orderbook","data":{
                    "bids":[{"price":100.0,"quantity":1.0},{"price":99.0,"quantity":1.0}],
                    "asks":[{"price":101.0,"quantity":1.0}]}}"#,
            ),
            &harness.ctx,
        );
        assert!(harness.book_rx.try_recv().is_ok());
        state.handle(
            frame(
                r#"{"op":"delta","channel":"orderbook","data":{
                    "bids":[{"price":100.0,"quantity":5.0},{"price":98.0,"quantity":2.0}],
                    "asks":[{"price":101.0,"quantity":0.0}]}}"#,
            ),
            &harness.ctx,
        );
        let book = harness.book_rx.try_recv().expect("book");
        assert_eq!(book.bids.len(), 3, "99.0 kept, 98.0 added");
        assert_eq!(book.bids[0].price, 100.0);
        assert_eq!(
            book.bids[0].quantity, 5.0,
            "the update replaced it in place"
        );
        assert!(book.asks.is_empty(), "a zero quantity deletes a level");
    }

    // -- binding ----------------------------------------------------------

    #[test]
    fn subscriptions_follow_the_pane_flags_and_the_declaration() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"tape-only","kind":"ws","url":"wss://a.example/x",
                 "channels":["ticker","trades"]}]}"#,
        );
        let spec = registry.get("tape-only").expect("feed");

        let mut config = config();
        config.ticker = false;
        config.orderbook = false;
        config.kline = false;
        config.fetch_history = false;
        config.trades = true;
        assert_eq!(subscriptions(&config, spec), vec![FeedChannel::Trades]);

        config.ticker = true;
        config.trades = false;
        assert_eq!(subscriptions(&config, spec), vec![FeedChannel::Ticker]);

        // The pane wants candles the feed never declares: nothing to subscribe to.
        config.ticker = false;
        config.kline = true;
        config.fetch_history = true;
        assert!(subscriptions(&config, spec).is_empty());
    }

    #[test]
    fn a_native_feed_is_subscribed_in_finters_own_protocol() {
        let harness = context();
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"native","kind":"ws","url":"wss://a.example/x",
                 "channels":["ticker","orderbook"]}]}"#,
        );
        let spec = registry.get("native").expect("feed");
        let frames = subscribe_frames(&harness.ctx, spec, FeedChannel::Orderbook, spec.apikey());
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["op"], "sub");
        assert_eq!(frames[0]["channel"], "orderbook");
        assert_eq!(frames[0]["symbol"], "BTC/USDT");
        assert_eq!(frames[0]["limit"], serde_json::json!(20));
    }

    #[test]
    fn a_vendor_feed_never_receives_finters_subscribe_frame() {
        let harness = context();
        // A Polygon socket gets its own auth/subscribe handshake, not `{"op":"sub"}`.
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly","kind":"ws","format":"polygon","url":"wss://a.example/x",
                 "channels":["trades"],"headers":{"apikey":"secret-key"}}]}"#,
        );
        let spec = registry.get("poly").expect("feed");
        let frames = subscribe_frames(&harness.ctx, spec, FeedChannel::Trades, spec.apikey());
        assert_eq!(frames[0]["action"], "auth");
        assert_eq!(frames[1]["action"], "subscribe");
        assert!(
            frames.iter().all(|frame| frame.get("op").is_none()),
            "a vendor must never see FinTer's op vocabulary"
        );
        // And a resync re-sends the vendor's own frame, not a native one.
        let resync = resubscribe_frames(&harness.ctx, spec, FeedChannel::Trades, spec.apikey());
        assert!(resync.iter().all(|frame| frame.get("op").is_none()));
    }

    #[test]
    fn a_mapped_feed_sends_nothing_on_connect() {
        let harness = context();
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"vx","kind":"ws","format":"mapped","url":"wss://a.example/x",
                 "channels":["trades"],"mapping":{"rows":"data"}}]}"#,
        );
        let spec = registry.get("vx").expect("feed");
        assert!(subscribe_frames(&harness.ctx, spec, FeedChannel::Trades, None).is_empty());
    }

    #[test]
    fn frames_for_another_pair_are_dropped() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");

        // A multiplexed feed: another pair's tick and book are not this pane's.
        state.handle(
            frame(
                r#"{"op":"data","channel":"ticker","data":{"exchange":"binance","symbol":"ETH/USDT","price":3000.0,"amount":1.0}}"#,
            ),
            &harness.ctx,
        );
        assert!(harness.tick_rx.try_recv().is_err());
        state.handle(
            frame(
                r#"{"op":"snapshot","channel":"orderbook","data":{"symbol":"ETH/USDT",
                    "bids":[{"price":3000.0,"quantity":1.0}],"asks":[{"price":3001.0,"quantity":1.0}]}}"#,
            ),
            &harness.ctx,
        );
        assert!(harness.book_rx.try_recv().is_err());

        // The same market spelled the venue's way is accepted and relabelled to the
        // pane's spelling, because downstream lookups use the config symbol.
        state.handle(
            frame(
                r#"{"op":"data","channel":"ticker","data":{"exchange":"BINANCE","symbol":"BTCUSDT","price":47000.0,"amount":0.0}}"#,
            ),
            &harness.ctx,
        );
        let tick = harness.tick_rx.try_recv().expect("matched tick");
        assert_eq!(tick.exchange, "binance");
        assert_eq!(tick.symbol, "BTC/USDT");
    }

    #[test]
    fn the_pane_identity_rule_accepts_separator_variants_only() {
        let config = config();
        let identity = DecodeCtx::new(&config.exchange, &config.symbol, &config.timeframe);
        assert!(normalize::matches_pane(&identity, "binance", "BTC/USDT"));
        assert!(normalize::matches_pane(&identity, "BINANCE", "btc-usdt"));
        assert!(normalize::matches_pane(&identity, "binance", "BTCUSDT"));
        // An empty identity came from this subscription, so it is accepted.
        assert!(normalize::matches_pane(&identity, "", ""));
        assert!(!normalize::matches_pane(&identity, "binance", "ETH/USDT"));
        assert!(!normalize::matches_pane(&identity, "okx", "BTC/USDT"));
    }

    #[test]
    fn an_error_frame_is_not_data() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        let parsed = frame(r#"{"op":"error","message":"invalid symbol"}"#);
        assert!(state.handle(parsed, &harness.ctx).is_none());
        assert!(harness.tick_rx.try_recv().is_err());
    }

    #[test]
    fn an_oversized_frame_is_refused_before_it_is_parsed() {
        let huge = "x".repeat(MAX_FRAME_BYTES + 1);
        assert!(frame_value(&huge).is_none());
        assert!(frame_value("not json").is_none());
        assert!(frame_value("[]").is_some());
    }

    // -- vendor binding ---------------------------------------------------

    #[test]
    fn the_vendor_symbol_and_timeframe_come_from_the_declaration() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly","kind":"rest","format":"polygon",
                 "url":"https://api.example/aggs/{symbol}",
                 "channels":["ohlcv"],"symbol":"X:{symbol}",
                 "timeframe":{"1m":"1","1h":"60"},
                 "rest":{"ohlcv":"https://api.example/aggs/{symbol}?mult={timeframe}"}}]}"#,
        );
        let spec = registry.get("poly").expect("feed");
        assert_eq!(spec.vendor_symbol("polygon", "BTC/USDT"), "X:BTC/USDT");
        assert_eq!(spec.vendor_timeframe("1m"), "1");
        assert_eq!(spec.vendor_timeframe("1h"), "60");
        // A timeframe the feed does not map passes through.
        assert_eq!(spec.vendor_timeframe("5m"), "5m");
    }

    #[test]
    fn a_rest_template_asks_for_the_vendor_symbol() {
        // The bug this pins: the REST URL used to interpolate the pane's symbol while
        // the subscribe frame and the decoders used the vendor's, so a Polygon REST
        // feed asked for `BTC/USDT` and decoded the answer as `X:BTC-USD`.
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[
                {"id":"poly","kind":"rest","format":"polygon","url":"https://api.example",
                 "channels":["ohlcv","ticker"],"symbol":"X:{symbol}",
                 "rest":{"ohlcv":"https://api.example/aggs/{symbol}?n={limit}&key={apikey}",
                         "ticker":"https://api.example/snap/{symbol}"}},
                {"id":"poly-default","kind":"rest","format":"polygon","url":"https://api.example",
                 "channels":["ohlcv"],
                 "rest":{"ohlcv":"https://api.example/aggs/{symbol}?n={limit}"}},
                {"id":"legacy","kind":"rest","url":"https://feed.example",
                 "channels":["ohlcv"],
                 "rest":{"ohlcv":"https://feed.example/candles?sym={symbol}&tf={timeframe}&n={limit}"}}
            ]}"#,
        );
        let mut config = config();
        config.exchange = "polygon".to_string();
        config.symbol = "BTC/USD".to_string();

        let spec = registry.get("poly").expect("feed");
        let template = spec.rest.ohlcv.as_deref().expect("ohlcv template");
        assert_eq!(
            rest_url(spec, &config, FeedChannel::Ohlcv, template, None),
            "https://api.example/aggs/X%3ABTC%2FUSD?n=500&key=",
            "the vendor's spelling, encoded, with the pane's row budget"
        );
        let template = spec.rest.ticker.as_deref().expect("ticker template");
        assert_eq!(
            rest_url(spec, &config, FeedChannel::Ticker, template, None),
            "https://api.example/snap/X%3ABTC%2FUSD",
            "the ticker snapshot asks for the same pair"
        );

        // A Polygon feed with no `symbol` key gets the format's own `X:` namespace,
        // which is new code and therefore free to be right.
        let spec = registry.get("poly-default").expect("feed");
        let template = spec.rest.ohlcv.as_deref().expect("ohlcv template");
        assert_eq!(
            rest_url(spec, &config, FeedChannel::Ohlcv, template, None),
            "https://api.example/aggs/X%3ABTC-USD?n=500"
        );

        // Compatibility: a feed written before `symbol` existed has no key, so its
        // template still interpolates the pane symbol exactly as it always did.
        let spec = registry.get("legacy").expect("feed");
        let template = spec.rest.ohlcv.as_deref().expect("ohlcv template");
        assert_eq!(
            rest_url(spec, &config, FeedChannel::Ohlcv, template, None),
            "https://feed.example/candles?sym=BTC%2FUSD&tf=1m&n=500"
        );
    }

    #[test]
    fn two_channels_sharing_one_vendor_subscription_send_it_once() {
        // Polygon answers both the ticker and the tape with `XT.*`: one connection
        // subscribed twice and the venue answered twice.
        let harness = context();
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly","kind":"ws","format":"polygon","url":"wss://a.example/x",
                 "channels":["ticker","trades","orderbook","ohlcv"],"symbol":"X:{symbol}",
                 "headers":{"apikey":"local-key"}}]}"#,
        );
        let spec = registry.get("poly").expect("feed");

        let mut sent = SentFrames::default();
        let mut texts: Vec<String> = Vec::new();
        for channel in subscriptions(&harness.ctx.config, spec) {
            texts.extend(sent.fresh(subscribe_frames(&harness.ctx, spec, channel, spec.apikey())));
        }
        let frames: Vec<Value> = texts
            .iter()
            .map(|text| serde_json::from_str(text).expect("a JSON frame"))
            .collect();
        let classes: Vec<&str> = frames
            .iter()
            .filter(|frame| frame["action"] == "subscribe")
            .map(|frame| frame["params"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            classes,
            ["XT.*", "XQ.*", "XA.*"],
            "one subscribe per distinct class, in channel order"
        );
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["action"] == "auth")
                .count(),
            1,
            "the connection authenticates once: {:?}",
            texts
        );

        // Identical text is the same subscription; anything else is a new one.
        assert!(
            sent.fresh(vec![
                serde_json::json!({"action": "subscribe", "params": "XT.*"})
            ])
            .is_empty(),
            "an identical frame must not be sent twice"
        );
        assert_eq!(
            sent.fresh(vec![
                serde_json::json!({"action": "subscribe", "params": "T.*"})
            ]),
            vec![r#"{"action":"subscribe","params":"T.*"}"#.to_string()],
            "a different frame is a different subscription"
        );
    }

    #[test]
    fn a_gap_resync_is_not_swallowed_by_the_connections_own_frames() {
        let harness = context();
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[
                {"id":"native","kind":"ws","url":"wss://a.example/x","channels":["ticker"]},
                {"id":"poly","kind":"ws","format":"polygon","url":"wss://a.example/y",
                 "channels":["ticker"],"symbol":"X:{symbol}"}
            ]}"#,
        );
        let mut sent = SentFrames::default();
        let spec = registry.get("native").expect("feed");
        let connect = sent.fresh(subscribe_frames(
            &harness.ctx,
            spec,
            FeedChannel::Ticker,
            spec.apikey(),
        ));
        assert_eq!(connect.len(), 1);
        // A native resync is its own verb, so a gap reaches the feed even though this
        // connection has already subscribed.
        let resync = sent.fresh(resubscribe_frames(
            &harness.ctx,
            spec,
            FeedChannel::Ticker,
            spec.apikey(),
        ));
        assert_eq!(resync.len(), 1);
        assert_ne!(resync[0], connect[0]);
        assert!(resync[0].contains("resync"), "{}", resync[0]);

        // A vendor has no resync verb: its resubscribe is the subscribe frame again, so
        // the connection's memory suppresses it. No vendor format reports a sequence gap
        // today, which is why that costs nothing — a format that starts reporting one
        // needs a resync verb of its own instead of a second subscribe.
        let spec = registry.get("poly").expect("feed");
        let mut sent = SentFrames::default();
        let connect = sent.fresh(subscribe_frames(
            &harness.ctx,
            spec,
            FeedChannel::Ticker,
            spec.apikey(),
        ));
        assert_eq!(connect.len(), 1);
        assert!(
            sent.fresh(resubscribe_frames(
                &harness.ctx,
                spec,
                FeedChannel::Ticker,
                spec.apikey(),
            ))
            .is_empty(),
            "the subscribe frame is not sent twice on one connection"
        );
    }

    // -- credentials -------------------------------------------------------

    #[test]
    fn a_feed_with_no_key_anywhere_sends_no_credential() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly-key","label":"Polygon Desk","kind":"ws",
                 "format":"polygon","url":"wss://a.example/x","channels":["trades"],
                 "symbol":"X:{symbol}"}]}"#,
        );
        let spec = registry.get("poly-key").expect("feed");
        feed_keys::with_test_credentials_file(|_| {
            let auth = FeedAuth::resolve(spec);
            assert!(auth.headers().is_empty(), "no header without a key");
            assert!(auth.apikey().is_none(), "no in-band key either");
            let frames = subscribe_frames(&context().ctx, spec, FeedChannel::Trades, auth.apikey());
            assert_eq!(frames[0]["action"], "subscribe", "no key, no auth frame");
        });
    }

    #[test]
    fn a_stored_key_is_used_when_the_feed_declares_none() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly-key","label":"Polygon Desk","kind":"ws",
                 "format":"polygon","url":"wss://a.example/x","channels":["trades"],
                 "symbol":"X:{symbol}"}]}"#,
        );
        let spec = registry.get("poly-key").expect("feed");
        feed_keys::with_test_credentials_file(|_| {
            if !feed_keys::test_keyring_available() {
                feed_keys::skip_test("a_stored_key_is_used_when_the_feed_declares_none");
                return;
            }
            feed_keys::save(&spec.id, &spec.label, spec.format, "vendor-key").expect("save");

            // A feed with a stored key needs no `headers` entry at all.
            let auth = FeedAuth::resolve(spec);
            assert_eq!(
                auth.headers(),
                vec![("apikey".to_string(), "vendor-key".to_string())].as_slice(),
                "Polygon's key travels in its `apikey` header"
            );
            assert_eq!(auth.apikey(), Some("vendor-key"));

            // And the socket authenticates in-band with it, exactly as a declared key
            // would: the header is where the key lives, the auth frame is how it arrives.
            let frames = subscribe_frames(&context().ctx, spec, FeedChannel::Trades, auth.apikey());
            assert_eq!(frames[0]["action"], "auth");
            assert_eq!(frames[0]["params"], "vendor-key");
            assert_eq!(frames[1]["action"], "subscribe");
        });
    }

    #[test]
    fn a_rest_template_gets_the_stored_key() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly-rest","label":"Polygon REST","kind":"rest",
                 "format":"polygon","url":"https://a.example","channels":["ohlcv"],
                 "symbol":"X:{symbol}",
                 "rest":{"ohlcv":"https://a.example/aggs/{symbol}?apiKey={apikey}"}}]}"#,
        );
        let spec = registry.get("poly-rest").expect("feed");
        let mut config = config();
        config.exchange = "polygon".to_string();
        config.symbol = "BTC/USD".to_string();
        let template = spec.rest.ohlcv.as_deref().expect("ohlcv template");

        feed_keys::with_test_credentials_file(|_| {
            let auth = FeedAuth::resolve(spec);
            assert_eq!(
                rest_url(spec, &config, FeedChannel::Ohlcv, template, auth.apikey()),
                "https://a.example/aggs/X%3ABTC%2FUSD?apiKey=",
                "without a key the template expands to nothing, as before"
            );
            if !feed_keys::test_keyring_available() {
                feed_keys::skip_test("a_rest_template_gets_the_stored_key");
                return;
            }
            feed_keys::save(&spec.id, &spec.label, spec.format, "rest-key").expect("save");
            let auth = FeedAuth::resolve(spec);
            assert_eq!(
                rest_url(spec, &config, FeedChannel::Ohlcv, template, auth.apikey()),
                "https://a.example/aggs/X%3ABTC%2FUSD?apiKey=rest-key",
                "the next poll asks with the stored key, no restart"
            );
        });
    }

    #[test]
    fn a_declared_header_still_wins_over_the_stored_key() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly-declared","label":"Polygon Declared","kind":"ws",
                 "format":"polygon","url":"wss://a.example/x","channels":["trades"],
                 "headers":{"X-Tenant":"desk","apikey":"declared-key"}}]}"#,
        );
        let spec = registry.get("poly-declared").expect("feed");
        feed_keys::with_test_credentials_file(|_| {
            let auth = FeedAuth::resolve(spec);
            assert_eq!(
                auth.headers(),
                spec.header_pairs(),
                "a declared header is used verbatim, in file order"
            );
            assert_eq!(auth.apikey(), Some("declared-key"));

            if !feed_keys::test_keyring_available() {
                feed_keys::skip_test("a_declared_header_still_wins_over_the_stored_key");
                return;
            }
            // The migration case: a plaintext key still in the file while a stored key
            // also exists. Back-compat means the declaration wins until the operator
            // moves it, and nothing in this layer deletes it.
            feed_keys::save(&spec.id, &spec.label, spec.format, "stored-key").expect("save");
            let auth = FeedAuth::resolve(spec);
            assert_eq!(auth.apikey(), Some("declared-key"), "the declaration wins");
            assert_eq!(
                auth.headers(),
                spec.header_pairs(),
                "nothing is appended to, or rewritten in, a declared credential"
            );
            assert_eq!(spec.header_pairs().len(), 2, "the file keeps both headers");
            assert!(
                feed_keys::has(&spec.id),
                "the stored key stays saved, unused"
            );
        });
    }

    #[test]
    fn a_feed_with_other_headers_still_gets_the_stored_key() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"ccxt-desk","label":"ccxt Desk","kind":"ws",
                 "format":"ccxt","url":"wss://a.example/x","channels":["trades"],
                 "headers":{"X-Tenant":"desk"}}]}"#,
        );
        let spec = registry.get("ccxt-desk").expect("feed");
        feed_keys::with_test_credentials_file(|_| {
            if !feed_keys::test_keyring_available() {
                feed_keys::skip_test("a_feed_with_other_headers_still_gets_the_stored_key");
                return;
            }
            feed_keys::save(&spec.id, &spec.label, spec.format, "ccxt-key").expect("save");
            let auth = FeedAuth::resolve(spec);
            assert_eq!(
                auth.headers(),
                vec![
                    ("X-Tenant".to_string(), "desk".to_string()),
                    ("X-API-KEY".to_string(), "ccxt-key".to_string()),
                ]
                .as_slice(),
                "declared headers first, then the stored key's header"
            );
            // A ccxt key is a header only: it is not Polygon's in-band credential.
            assert_eq!(auth.apikey(), None);
        });
    }

    #[test]
    fn an_empty_declared_header_is_filled_in_for_the_session() {
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"poly-empty","label":"Polygon Empty","kind":"ws",
                 "format":"polygon","url":"wss://a.example/x","channels":["trades"],
                 "headers":{"apikey":""}}]}"#,
        );
        let spec = registry.get("poly-empty").expect("feed");
        feed_keys::with_test_credentials_file(|_| {
            if !feed_keys::test_keyring_available() {
                feed_keys::skip_test("an_empty_declared_header_is_filled_in_for_the_session");
                return;
            }
            feed_keys::save(&spec.id, &spec.label, spec.format, "vendor-key").expect("save");
            let auth = FeedAuth::resolve(spec);
            assert_eq!(
                auth.headers(),
                vec![("apikey".to_string(), "vendor-key".to_string())].as_slice(),
                "an empty pair is filled in on the wire, not duplicated"
            );
            assert_eq!(
                spec.header_pairs(),
                [("apikey".to_string(), String::new())].as_slice(),
                "the file keeps what the operator wrote"
            );
        });
    }
}
