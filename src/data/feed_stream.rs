//! Custom-feed provider: any socket or REST endpoint that speaks FinTer's feed
//! shape ([`crate::data::feed_sources`] holds the declarations).
//!
//! This is the third source behind the market bridge. The gateway pushes its own v2
//! protocol and ccxt polls venues; a custom feed speaks *FinTer's* shapes directly —
//! the serde shapes the panes already consume — so an aggregator, a strategy runner
//! or a recorded replay can drive every pane without FinTer knowing what it is.
//!
//! # What is shared with the other sources
//!
//! The provider fills the bridge's existing broadcast senders and caches through
//! [`PollContext`], exactly like [`crate::data::local_feed`]: ticks mark the trade
//! desk's price, trades go to the tape, books seed the mid only when no mark price
//! exists, and candles land in the chart's replay cache. Nothing downstream knows a
//! feed produced them.
//!
//! # Trust boundary
//!
//! A feed is *trusted input from the operator* and *untrusted data*. Every number is
//! validated before it reaches a pane: prices must be finite and positive, sizes
//! finite and non-negative, books are capped per side, per-frame item counts are
//! capped, frames larger than [`MAX_FRAME_BYTES`] are refused, and every rejected
//! item is counted so a malformed feed degrades to a warning instead of a bad chart.
//!
//! # Frame contract
//!
//! ```text
//! {"op":"data","channel":"ticker|trades|orderbook|ohlcv","data":<body or [bodies]>}
//! ```
//!
//! `type` is accepted for `op`; `snapshot` and `delta` are accepted for `data` and
//! select replace-versus-merge semantics. `hello`, `ack`, `pong` and
//! `{"op":"error","message":..}` are control frames. Bodies are the wire shapes from
//! `README.md` (§ Custom data feeds). A body that omits `exchange`/`symbol` is
//! labelled from the pane's [`BridgeConfig`] rather than dropped.
//!
//! Sequenced frames are gap-checked with the gateway's rule: a delta whose `seq`
//! skips a number drops the stream until the next snapshot and asks the feed to
//! `resync`, so the panes see a consistent book instead of a stitched one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::data::bridge::BridgeConfig;
use crate::data::feed_sources::{self, FeedChannel, FeedKind, FeedSpec};
use crate::data::local_feed::{self, PollContext};
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::{OrderBook, PriceLevel};
use crate::data::tick::UnifiedTick;

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// Largest frame accepted from a feed (1 MiB).
///
/// A book snapshot at full depth is tens of kilobytes; anything at this size is
/// either a mistake or an attempt to make the client allocate.
pub(crate) const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Levels kept per book side.
pub(crate) const MAX_LEVELS_PER_SIDE: usize = 1_000;

/// Items accepted from one frame, per channel.
pub(crate) const MAX_TICKS_PER_FRAME: usize = 500;
pub(crate) const MAX_CANDLES_PER_FRAME: usize = 5_000;

/// Live candles kept in the replay cache (matches `CandleFeed`'s buffer size).
const MAX_CACHED_CANDLES: usize = 10_000;

/// Trade ids remembered to keep the tape exact.
const MAX_TRACKED_TRADES: usize = 8_192;

/// How long a feed may stay silent after subscribing before we say so.
const SILENCE_WARN: Duration = Duration::from_secs(30);

/// Watchdog tick while waiting for frames.
const WATCHDOG_TICK: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

/// A control frame a feed may send at any time.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ControlFrame {
    Hello,
    Ack,
    Pong,
    Error(String),
}

/// One data frame: where it belongs, how it should be applied, and its body.
#[derive(Debug)]
pub(crate) struct FeedData {
    pub channel: FeedChannel,
    pub seq: Option<u64>,
    /// `true` replaces state, `false` merges into it.
    pub snapshot: bool,
    pub body: Value,
}

/// A parsed feed frame.
#[derive(Debug)]
pub(crate) enum FeedFrame {
    Control(ControlFrame),
    Data(FeedData),
}

/// Parse one decoded JSON frame.
///
/// Returns `None` for frames this client does not understand — an unknown `op`, a
/// data frame whose channel is neither declared nor inferable, or a body-less data
/// frame. A feed is allowed to grow new frame types without breaking FinTer.
pub(crate) fn parse_frame(value: &Value) -> Option<FeedFrame> {
    let object = value.as_object()?;
    let op = object
        .get("op")
        .or_else(|| object.get("type"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();

    match op.as_str() {
        "hello" => return Some(FeedFrame::Control(ControlFrame::Hello)),
        "ack" => return Some(FeedFrame::Control(ControlFrame::Ack)),
        "pong" => return Some(FeedFrame::Control(ControlFrame::Pong)),
        "error" => {
            let message = object
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("no message")
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect::<String>();
            return Some(FeedFrame::Control(ControlFrame::Error(message)));
        }
        // Data, either spelled out or implied by the body key.
        "" | "data" | "snapshot" | "delta" | "update" => {}
        _ => {
            debug!("feed: ignoring unknown op `{}`", op);
            return None;
        }
    }

    let declared_channel = object
        .get("channel")
        .and_then(Value::as_str)
        .map(|channel| (channel.to_string(), FeedChannel::parse(channel)));
    let body = object
        .get("snapshot")
        .or_else(|| object.get("delta"))
        .or_else(|| object.get("data"))
        .or_else(|| object.get("payload"))?;
    if body.is_null() {
        return None;
    }

    // Replace versus merge. An unqualified `data` body is a *complete* value: the
    // documented shapes are whole ticks, whole books and whole candles. Incremental
    // updates must say `delta`, which keeps a book from accumulating levels that were
    // never meant to survive. A `snapshot` marker wins if a frame carries both.
    let snapshot_marked = op == "snapshot" || object.contains_key("snapshot");
    let delta_marked = op == "delta" || op == "update" || object.contains_key("delta");
    let snapshot = snapshot_marked || !delta_marked;
    let seq = object.get("seq").and_then(Value::as_u64);

    let channel = match declared_channel {
        // A channel the app does not know is dropped rather than guessed: the contract
        // says exactly four, and rendering a stray one would invent state.
        Some((name, None)) => {
            debug!("feed: dropping unknown channel `{name}`");
            return None;
        }
        Some((_, channel)) => channel?,
        None => infer_channel(body)?,
    };

    Some(FeedFrame::Data(FeedData {
        channel,
        seq,
        snapshot,
        body: body.clone(),
    }))
}

/// Infer a channel from a body that did not declare one.
///
/// Best effort, and deliberately narrow: books and candles are recognisable by their
/// required fields, and everything else with a `price` is a tick. A tape feed must
/// say `"channel":"trades"` — a tick and a trade are the same shape, so guessing
/// would route fills to the wrong pane.
fn infer_channel(body: &Value) -> Option<FeedChannel> {
    let probe = body
        .as_array()
        .and_then(|items| items.first())
        .unwrap_or(body);
    let object = probe.as_object()?;
    if object.contains_key("bids") || object.contains_key("asks") {
        Some(FeedChannel::Orderbook)
    } else if object.contains_key("open")
        || object.contains_key("high")
        || object.contains_key("close")
        || object.contains_key("volume")
    {
        Some(FeedChannel::Ohlcv)
    } else if object.contains_key("price") || object.contains_key("timestamp_ms") {
        Some(FeedChannel::Ticker)
    } else {
        None
    }
}

/// Parse frame text, refusing oversized payloads.
pub(crate) fn parse_frame_text(text: &str) -> Option<FeedFrame> {
    if text.len() > MAX_FRAME_BYTES {
        warn!(
            "feed: dropping a {} byte frame (limit {MAX_FRAME_BYTES})",
            text.len()
        );
        return None;
    }
    match serde_json::from_str::<Value>(text) {
        Ok(value) => parse_frame(&value),
        Err(err) => {
            warn!("feed: frame is not JSON: {err}");
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Body decoding (pure)
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Venues and feeds disagree about seconds; FinTer is always milliseconds.
fn to_millis(raw: i64) -> i64 {
    if raw > 0 && raw < 10_000_000_000 {
        raw.saturating_mul(1_000)
    } else {
        raw
    }
}

/// Clamp a feed timestamp into "plausible", falling back to now.
///
/// A feed that stamps every tick with `0` (or with the year 3000) would otherwise
/// break the tape's ordering, the 24-hour windows and the chart's last-bar clock.
fn sane_timestamp(raw: i64) -> i64 {
    let now = now_ms();
    let millis = to_millis(raw);
    if millis <= 0 || (millis as i128) > (now as i128) + 86_400_000 {
        return now;
    }
    millis
}

/// Fill the identity fields a feed may leave out.
fn fill_identity(object: &mut serde_json::Map<String, Value>, config: &BridgeConfig) {
    if !object.contains_key("exchange") {
        object.insert(
            "exchange".to_string(),
            Value::String(config.exchange.clone()),
        );
    }
    if !object.contains_key("symbol") {
        object.insert("symbol".to_string(), Value::String(config.symbol.clone()));
    }
}

/// Validate a decoded tick: finite positive price, finite non-negative size.
fn sanitize_tick(mut tick: UnifiedTick) -> Option<UnifiedTick> {
    if !tick.price.is_finite() || tick.price <= 0.0 {
        return None;
    }
    if !tick.amount.is_finite() || tick.amount < 0.0 {
        return None;
    }
    tick.timestamp_ms = sane_timestamp(tick.timestamp_ms);
    tick.change_24h_percent = tick.change_24h_percent.filter(|value| value.is_finite());
    tick.quote_volume_24h = tick
        .quote_volume_24h
        .filter(|value| value.is_finite() && *value >= 0.0);
    tick.open_24h = tick
        .open_24h
        .filter(|value| value.is_finite() && *value > 0.0);
    tick.high_24h = tick
        .high_24h
        .filter(|value| value.is_finite() && *value > 0.0);
    tick.low_24h = tick
        .low_24h
        .filter(|value| value.is_finite() && *value > 0.0);
    tick.trade_id = tick.trade_id.filter(|id| !id.trim().is_empty());
    Some(tick)
}

/// Decode one tick body (a single object, or an array of them).
pub(crate) fn decode_ticks(body: &Value, config: &BridgeConfig) -> Vec<UnifiedTick> {
    let items: Vec<&Value> = match body {
        Value::Array(items) => items.iter().take(MAX_TICKS_PER_FRAME).collect(),
        other => vec![other],
    };
    let mut ticks = Vec::with_capacity(items.len());
    for item in items {
        if !item.is_object() {
            continue;
        }
        let mut value = item.clone();
        let Some(map) = value.as_object_mut() else {
            continue;
        };
        fill_identity(map, config);
        if !map.contains_key("side") {
            map.insert("side".to_string(), Value::String("unknown".to_string()));
        }
        if !map.contains_key("timestamp_ms")
            && let Some(alias) = map.get("timestamp").cloned()
        {
            map.insert("timestamp_ms".to_string(), alias);
        }
        if !map.contains_key("timestamp_ms") {
            map.insert("timestamp_ms".to_string(), Value::from(now_ms()));
        }
        let Ok(tick) = serde_json::from_value::<UnifiedTick>(value) else {
            debug!("feed: dropping a tick that does not match the wire shape");
            continue;
        };
        if let Some(tick) = sanitize_tick(tick) {
            ticks.push(tick);
        }
    }
    ticks
}

/// Levels from one book side, validated.
///
/// `allow_zero` keeps zero-quantity levels, which a delta uses to delete a price
/// level. A malformed level is dropped, never defaulted.
fn decode_levels(rows: Option<&Value>, allow_zero: bool) -> Vec<PriceLevel> {
    let Some(rows) = rows.and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .take(MAX_LEVELS_PER_SIDE)
        .filter_map(|row| {
            let price = row
                .get("price")
                .and_then(Value::as_f64)
                .or_else(|| row.get("p").and_then(Value::as_f64))?;
            let quantity = row
                .get("quantity")
                .and_then(Value::as_f64)
                .or_else(|| row.get("amount").and_then(Value::as_f64))
                .or_else(|| row.get("q").and_then(Value::as_f64))?;
            if !price.is_finite() || price <= 0.0 || !quantity.is_finite() {
                return None;
            }
            if quantity < 0.0 || (!allow_zero && quantity == 0.0) {
                return None;
            }
            Some(PriceLevel::new(price, quantity))
        })
        .collect()
}

/// One decoded book body.
#[derive(Debug, Clone)]
pub(crate) struct BookUpdate {
    pub bids: Vec<PriceLevel>,
    pub asks: Vec<PriceLevel>,
    pub timestamp_ms: i64,
    pub nonce: Option<u64>,
    pub exchange: String,
    pub symbol: String,
}

/// True when a feed item belongs to the pane that subscribed.
///
/// A feed may multiplex many symbols onto one socket; publishing another pair's
/// ticks would corrupt this pane's mark price and tape. Symbols are compared with
/// the gateway's key ([`crate::data::bridge::normalize_symbol_key`]) so
/// `BTC/USDT`, `BTC-USDT` and `BTCUSDT` are the same market, and a missing identity
/// is accepted because the feed spoke to this subscription.
pub(crate) fn matches_pane(config: &BridgeConfig, exchange: &str, symbol: &str) -> bool {
    if !exchange.trim().is_empty() && !exchange.trim().eq_ignore_ascii_case(config.exchange.trim())
    {
        return false;
    }
    if symbol.trim().is_empty() {
        return true;
    }
    crate::data::bridge::normalize_symbol_key(symbol)
        == crate::data::bridge::normalize_symbol_key(&config.symbol)
}

/// Relabel a matched tick with the pane's own exchange/symbol spelling.
///
/// The frame's variant (`BTCUSDT`) matched the pane's key, but downstream keys
/// (the trade desk's mark price, the tape's headers) are looked up by the config
/// symbol, so publishing the pane's spelling keeps every lookup working.
fn adopt_identity(mut tick: UnifiedTick, config: &BridgeConfig) -> UnifiedTick {
    tick.exchange = config.exchange.clone();
    tick.symbol = config.symbol.clone();
    tick
}

/// Decode a book body, filling a missing identity from the pane's config.
pub(crate) fn decode_book_update(
    body: &Value,
    config: &BridgeConfig,
    allow_zero: bool,
) -> Option<BookUpdate> {
    let object = body.as_object()?;
    if !object.contains_key("bids") && !object.contains_key("asks") {
        return None;
    }
    let bids = decode_levels(object.get("bids"), allow_zero);
    let asks = decode_levels(object.get("asks"), allow_zero);
    if bids.is_empty() && asks.is_empty() {
        return None;
    }
    let exchange = object
        .get("exchange")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| config.exchange.clone());
    let symbol = object
        .get("symbol")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| config.symbol.clone());
    let timestamp_ms = object
        .get("timestamp_ms")
        .and_then(Value::as_i64)
        .map(sane_timestamp)
        .unwrap_or_else(now_ms);
    let nonce = object.get("nonce").and_then(Value::as_u64);
    Some(BookUpdate {
        bids,
        asks,
        timestamp_ms,
        nonce,
        exchange,
        symbol,
    })
}

/// Sort a side best-first and cap it.
fn sort_side(side: &mut Vec<PriceLevel>, descending: bool) {
    side.sort_by(|a, b| {
        if descending {
            b.price.total_cmp(&a.price)
        } else {
            a.price.total_cmp(&b.price)
        }
    });
    side.truncate(MAX_LEVELS_PER_SIDE);
}

/// Apply delta levels to a side: quantity `0` deletes, anything else upserts.
pub(crate) fn merge_levels(side: &mut Vec<PriceLevel>, updates: &[PriceLevel]) {
    for update in updates {
        match side.iter().position(|level| level.price == update.price) {
            Some(index) if update.quantity <= 0.0 => {
                side.remove(index);
            }
            Some(index) => side[index].quantity = update.quantity,
            None if update.quantity > 0.0 => side.push(update.clone()),
            None => {}
        }
    }
}

/// Build a full book from a snapshot update.
fn book_from_update(update: &BookUpdate) -> OrderBook {
    let mut bids = update.bids.clone();
    let mut asks = update.asks.clone();
    sort_side(&mut bids, true);
    sort_side(&mut asks, false);
    let mut book = OrderBook::new(
        update.exchange.clone(),
        update.symbol.clone(),
        bids,
        asks,
        update.timestamp_ms,
    );
    book.nonce = update.nonce;
    book
}

/// Apply a delta to a stored book.
fn apply_book_delta(book: &mut OrderBook, update: &BookUpdate) {
    merge_levels(&mut book.bids, &update.bids);
    merge_levels(&mut book.asks, &update.asks);
    sort_side(&mut book.bids, true);
    sort_side(&mut book.asks, false);
    book.timestamp_ms = update.timestamp_ms;
    if update.nonce.is_some() {
        book.nonce = update.nonce;
    }
}

/// Decode candle bodies: a single object, an array, or OHLCV row arrays.
pub(crate) fn decode_candles(body: &Value) -> Vec<OhlcvCandle> {
    let items: Vec<&Value> = match body {
        Value::Array(items) => items.iter().take(MAX_CANDLES_PER_FRAME).collect(),
        other => vec![other],
    };
    let mut candles = Vec::with_capacity(items.len());
    for item in items {
        let Some(candle) = sanitize_candle(item) else {
            continue;
        };
        candles.push(candle);
    }
    // Oldest first: the chart's merge assumes it and the pager's `until` filter does
    // too.
    candles.sort_by_key(|candle| candle.timestamp);
    candles
}

/// Parse and validate one candle: finite positive prices, non-negative volume.
fn sanitize_candle(item: &Value) -> Option<OhlcvCandle> {
    let candle: OhlcvCandle = serde_json::from_value(item.clone()).ok()?;
    let prices = [candle.open, candle.high, candle.low, candle.close];
    if prices
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return None;
    }
    if !candle.volume.is_finite() || candle.volume < 0.0 {
        return None;
    }
    let timestamp = to_millis(candle.timestamp);
    if timestamp <= 0 {
        return None;
    }
    Some(OhlcvCandle {
        timestamp,
        ..candle
    })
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

    /// Apply one frame, returning the channel a `resync` must be requested for.
    ///
    /// Everything it touches is bounded: one book per channel, one sequence number per
    /// channel, and a trade-id set that is rebuilt (never emptied) once it grows past
    /// [`MAX_TRACKED_TRADES`], so a long session cannot reprint the tape.
    pub(crate) fn handle(&mut self, frame: FeedFrame, ctx: &PollContext) -> Option<FeedChannel> {
        let data = match frame {
            FeedFrame::Control(ControlFrame::Error(message)) => {
                warn!("feed {}: server reported an error: {message}", self.id);
                return None;
            }
            FeedFrame::Control(ControlFrame::Hello) => {
                debug!("feed {}: hello", self.id);
                return None;
            }
            FeedFrame::Control(ControlFrame::Ack) => return None,
            FeedFrame::Control(ControlFrame::Pong) => return None,
            FeedFrame::Data(data) => data,
        };

        // Gap check, with the gateway's rule: a delta that skips a sequence number
        // means state was missed, so drop the stream until a snapshot resets it.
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

        match data.channel {
            FeedChannel::Ticker => {
                for tick in decode_ticks(&data.body, &ctx.config) {
                    if !matches_pane(&ctx.config, &tick.exchange, &tick.symbol) {
                        continue;
                    }
                    publish_tick(ctx, adopt_identity(tick, &ctx.config));
                }
                None
            }
            FeedChannel::Trades => {
                let mut fresh: Vec<UnifiedTick> = Vec::new();
                let mut batch_keys: Vec<String> = Vec::new();
                for tick in decode_ticks(&data.body, &ctx.config) {
                    if !matches_pane(&ctx.config, &tick.exchange, &tick.symbol) {
                        continue;
                    }
                    let tick = adopt_identity(tick, &ctx.config);
                    let key = local_feed::trade_key(&tick);
                    if self.trade_keys.insert(key.clone()) {
                        fresh.push(tick);
                    }
                    batch_keys.push(key);
                }
                if self.trade_keys.len() > MAX_TRACKED_TRADES {
                    // Rebuild from this batch, never clear: the next frame overlaps it.
                    self.trade_keys.clear();
                    self.trade_keys.extend(batch_keys);
                }
                if !fresh.is_empty() {
                    if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
                        for tick in &fresh {
                            store.set_mark_price(&tick.symbol, tick.price);
                        }
                    }
                    for tick in fresh {
                        let _ = ctx.trade_tx.send(Arc::new(tick));
                    }
                }
                None
            }
            FeedChannel::Orderbook => {
                let Some(update) = decode_book_update(&data.body, &ctx.config, !data.snapshot)
                else {
                    debug!("feed {}: dropping an unusable order book body", self.id);
                    return None;
                };
                if !matches_pane(&ctx.config, &update.exchange, &update.symbol) {
                    // Another pair's book on a multiplexed feed: not this pane's.
                    return None;
                }
                let update = BookUpdate {
                    exchange: ctx.config.exchange.clone(),
                    symbol: ctx.config.symbol.clone(),
                    ..update
                };
                let book = if data.snapshot {
                    book_from_update(&update)
                } else {
                    let mut book = self.books.remove(&data.channel).unwrap_or_else(|| {
                        book_from_update(&BookUpdate {
                            bids: Vec::new(),
                            asks: Vec::new(),
                            ..update.clone()
                        })
                    });
                    apply_book_delta(&mut book, &update);
                    book
                };
                if book.bids.is_empty() && book.asks.is_empty() {
                    debug!("feed {}: dropping an empty order book", self.id);
                    return None;
                }
                self.books.insert(data.channel, book.clone());
                publish_book(ctx, book);
                None
            }
            FeedChannel::Ohlcv => {
                let candles = decode_candles(&data.body);
                if candles.is_empty() {
                    debug!(
                        "feed {}: dropping a candle body with no usable candle",
                        self.id
                    );
                    return None;
                }
                publish_candles(ctx, candles);
                None
            }
        }
    }
}

/// Publish a tick to a pane's channels, cache and trade desk.
///
/// Shared by every push source (`pro_stream`'s sockets use it too) so a tick that
/// arrives over a socket and one that arrives in a custom-feed frame land exactly the
/// same way: replay cache, mark price, broadcast.
pub(crate) fn publish_tick(ctx: &PollContext, tick: UnifiedTick) {
    let tick = Arc::new(tick);
    if let Ok(mut cache) = ctx.last_tick.lock() {
        *cache = Some(Arc::clone(&tick));
    }
    if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
        store.set_mark_price(&tick.symbol, tick.price);
    }
    let _ = ctx.tick_tx.send(tick);
}

/// Publish a book snapshot (cache, mid-price rule, broadcast).
pub(crate) fn publish_book(ctx: &PollContext, book: OrderBook) {
    let book = Arc::new(book);
    if let Ok(mut cache) = ctx.last_book.lock() {
        *cache = Some(Arc::clone(&book));
    }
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

/// Publish candles: merge into the chart's replay cache and broadcast the batch.
pub(crate) fn publish_candles(ctx: &PollContext, candles: Vec<OhlcvCandle>) {
    // Merge into the replay cache so a chart pane that attaches later still gets the
    // history the feed already delivered.
    if let Ok(mut cache) = ctx.history.lock() {
        let mut merged = cache.take().map(|arc| (*arc).clone()).unwrap_or_default();
        crate::data::local_market::merge_candles(&mut merged, &candles);
        if merged.len() > MAX_CACHED_CANDLES {
            let excess = merged.len() - MAX_CACHED_CANDLES;
            merged.drain(..excess);
        }
        *cache = Some(Arc::new(merged));
    }
    if ctx.ohlcv_tx.receiver_count() > 0 {
        let _ = ctx.ohlcv_tx.send(Arc::new(candles));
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

fn subscription_frame(config: &BridgeConfig, channel: FeedChannel) -> Value {
    serde_json::json!({
        "op": "sub",
        "channel": channel.as_str(),
        "exchange": config.exchange,
        "symbol": config.symbol,
        "timeframe": config.timeframe,
        "limit": channel_limit(config, channel),
    })
}

fn resync_frame(channel: FeedChannel) -> Value {
    serde_json::json!({"op": "resync", "channel": channel.as_str()})
}

fn hello_frame() -> Value {
    serde_json::json!({
        "op": "hello",
        "client": "finter",
        "version": env!("CARGO_PKG_VERSION"),
    })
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
    let mut request = spec
        .url
        .as_str()
        .into_client_request()
        .map_err(|err| anyhow::anyhow!("invalid feed URL: {err}"))?;
    for (name, value) in spec.header_pairs() {
        let header_name =
            tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow::anyhow!("header `{name}` is not a valid name"))?;
        let header_value = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value)
            .map_err(|_| anyhow::anyhow!("header `{name}` has an invalid value"))?;
        request.headers_mut().insert(header_name, header_value);
    }

    let (mut socket, _) = connect_async(request).await?;
    socket
        .send(Message::Text(hello_frame().to_string()))
        .await?;
    for channel in subscriptions(&ctx.config, spec) {
        socket
            .send(Message::Text(
                subscription_frame(&ctx.config, channel).to_string(),
            ))
            .await?;
    }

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
                    let Some(frame) = parse_frame_text(&text) else { continue };
                    if let Some(channel) = state.handle(frame, ctx) {
                        let _ = socket
                            .send(Message::Text(resync_frame(channel).to_string()))
                            .await;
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

    loop {
        if cancel.is_cancelled() {
            return;
        }
        let vars = feed_sources::TemplateVars {
            exchange: &ctx.config.exchange,
            symbol: &ctx.config.symbol,
            timeframe: &ctx.config.timeframe,
            limit: channel_limit(&ctx.config, channel),
        };
        let url = feed_sources::expand_template(&template, &vars);
        match fetch_json(&client, &spec, &url).await {
            Ok(value) => {
                attempts = 0;
                // Accept the envelope or a bare body; a bare body is the channel's
                // shape, which is what most simple endpoints return.
                let frames = match parse_frame(&value) {
                    Some(frame) => vec![frame],
                    None => vec![FeedFrame::Data(FeedData {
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

async fn fetch_json(client: &reqwest::Client, spec: &FeedSpec, url: &str) -> anyhow::Result<Value> {
    let mut request = client.get(url).timeout(Duration::from_secs(15));
    for (name, value) in spec.header_pairs() {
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
            "feed {} has no ohlcv history endpoint — configure rest.ohlcv or use \
             FINTER_MARKET_SOURCE=local",
            spec.id
        );
    };
    let vars = feed_sources::TemplateVars {
        exchange: &config.exchange,
        symbol: &config.symbol,
        timeframe: &config.timeframe,
        limit: config.ohlcv_limit.clamp(1, 5_000),
    };
    let url = feed_sources::expand_template(template, &vars);
    let client = reqwest::Client::new();
    let value = fetch_json(&client, spec, &url).await?;
    let body = match parse_frame(&value) {
        Some(FeedFrame::Data(data)) => data.body,
        _ => value,
    };
    let mut candles = decode_candles(&body);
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
            "feed {} has no rest.ticker endpoint — configure rest.ticker or use \
             FINTER_MARKET_SOURCE=local",
            spec.id
        );
        return None;
    };
    let vars = feed_sources::TemplateVars {
        exchange: &config.exchange,
        symbol: &config.symbol,
        timeframe: &config.timeframe,
        limit: 1,
    };
    let url = feed_sources::expand_template(template, &vars);
    let client = reqwest::Client::new();
    match fetch_json(&client, spec, &url).await {
        Ok(value) => {
            let body = match parse_frame(&value) {
                Some(FeedFrame::Data(data)) => data.body,
                _ => value,
            };
            decode_ticks(&body, config).into_iter().next()
        }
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
    use tokio::sync::broadcast;

    fn config() -> BridgeConfig {
        let mut config = BridgeConfig::default_dev("binance", "BTC/USDT");
        // Pin every fixture to the gateway route so no test can drift into a live
        // fetch if the default `Auto` resolution ever changes again.
        config.source = crate::data::local_market::MarketSource::Gateway;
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

    fn frame(json: &str) -> FeedFrame {
        parse_frame(&serde_json::from_str(json).expect("json")).expect("frame")
    }

    // -- envelope ---------------------------------------------------------

    #[test]
    fn control_frames_parse() {
        assert!(matches!(
            frame(r#"{"op":"hello"}"#),
            FeedFrame::Control(ControlFrame::Hello)
        ));
        assert!(matches!(
            frame(r#"{"op":"ack"}"#),
            FeedFrame::Control(ControlFrame::Ack)
        ));
        assert!(matches!(
            frame(r#"{"op":"pong"}"#),
            FeedFrame::Control(ControlFrame::Pong)
        ));
        match frame(r#"{"op":"error","message":"bad token"}"#) {
            FeedFrame::Control(ControlFrame::Error(message)) => assert_eq!(message, "bad token"),
            other => panic!("expected an error frame, got {other:?}"),
        }
    }

    #[test]
    fn type_is_accepted_in_place_of_op() {
        let parsed = frame(r#"{"type":"data","channel":"ticker","data":{"price":47000.5}}"#);
        match parsed {
            FeedFrame::Data(data) => {
                assert_eq!(data.channel, FeedChannel::Ticker);
                assert!(data.snapshot, "an unqualified body is a complete value");
            }
            other => panic!("expected data, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_and_delta_keys_select_the_semantics() {
        let snapshot = frame(r#"{"op":"data","channel":"orderbook","snapshot":{"bids":[]}}"#);
        let delta = frame(r#"{"op":"data","channel":"orderbook","delta":{"bids":[]}}"#);
        match (snapshot, delta) {
            (FeedFrame::Data(a), FeedFrame::Data(b)) => {
                assert!(a.snapshot);
                assert!(!b.snapshot);
            }
            other => panic!("expected two data frames, got {other:?}"),
        }

        // Gateway-style op names work too.
        let op_snapshot = frame(r#"{"op":"snapshot","channel":"trades","data":[]}"#);
        let op_delta = frame(r#"{"op":"delta","channel":"trades","data":[]}"#);
        match (op_snapshot, op_delta) {
            (FeedFrame::Data(a), FeedFrame::Data(b)) => {
                assert!(a.snapshot);
                assert!(!b.snapshot);
            }
            other => panic!("expected two data frames, got {other:?}"),
        }
    }

    #[test]
    fn unknown_channels_and_ops_are_dropped() {
        assert!(
            parse_frame(&serde_json::json!({"op":"data","channel":"news","data":{}})).is_none(),
            "an unknown channel must not be guessed"
        );
        assert!(
            parse_frame(&serde_json::json!({"op":"funding","data":{}})).is_none(),
            "an unknown op must not be interpreted"
        );
        assert!(
            parse_frame(&serde_json::json!({"op":"data","channel":"ticker"})).is_none(),
            "a frame without a body is empty"
        );
    }

    #[test]
    fn a_channel_may_be_inferred_from_the_body() {
        let book = parse_frame(&serde_json::json!({"op":"data","data":{"bids":[],"asks":[]}}));
        let candles =
            parse_frame(&serde_json::json!({"op":"data","data":[{"open":1.0,"high":1.0}]}));
        let tick = parse_frame(&serde_json::json!({"op":"data","data":{"price":1.0}}));
        match book {
            Some(FeedFrame::Data(data)) => assert_eq!(data.channel, FeedChannel::Orderbook),
            other => panic!("expected a book frame, got {other:?}"),
        }
        match candles {
            Some(FeedFrame::Data(data)) => assert_eq!(data.channel, FeedChannel::Ohlcv),
            other => panic!("expected a candle frame, got {other:?}"),
        }
        match tick {
            Some(FeedFrame::Data(data)) => assert_eq!(data.channel, FeedChannel::Ticker),
            other => panic!("expected a tick frame, got {other:?}"),
        }
    }

    #[test]
    fn oversized_and_invalid_frames_are_refused() {
        let huge = "x".repeat(MAX_FRAME_BYTES + 1);
        assert!(parse_frame_text(&huge).is_none());
        assert!(parse_frame_text("not json").is_none());
        assert!(parse_frame_text("[]").is_none());
    }

    // -- ticks ------------------------------------------------------------

    #[test]
    fn a_tick_body_matches_the_documented_shape() {
        let body = serde_json::json!({
            "exchange": "binance",
            "symbol": "BTC/USDT",
            "price": 47000.5,
            "amount": 0.12,
            "side": "buy",
            "timestamp_ms": 1_796_739_000_000i64,
            "trade_id": "12345",
            "change_24h_percent": 1.2,
            "quote_volume_24h": 500000.0,
            "open_24h": 46500.0,
            "high_24h": 47200.0,
            "low_24h": 46100.0
        });
        let ticks = decode_ticks(&body, &config());
        assert_eq!(ticks.len(), 1);
        let tick = &ticks[0];
        assert_eq!(tick.exchange, "binance");
        assert_eq!(tick.symbol, "BTC/USDT");
        assert_eq!(tick.price, 47000.5);
        assert_eq!(tick.amount, 0.12);
        assert_eq!(tick.side, TradeSide::Buy);
        assert_eq!(tick.timestamp_ms, 1_796_739_000_000);
        assert_eq!(tick.trade_id.as_deref(), Some("12345"));
        assert_eq!(tick.change_24h_percent, Some(1.2));
    }

    #[test]
    fn a_tick_without_identity_is_labelled_from_the_pane() {
        let body = serde_json::json!({"price": 47000.5, "amount": 1.0});
        let ticks = decode_ticks(&body, &config());
        assert_eq!(ticks.len(), 1);
        assert_eq!(ticks[0].exchange, "binance");
        assert_eq!(ticks[0].symbol, "BTC/USDT");
        assert_eq!(
            ticks[0].side,
            TradeSide::Unknown,
            "a missing side is unknown"
        );
        assert!(ticks[0].timestamp_ms > 0, "a missing stamp becomes now");
    }

    #[test]
    fn tick_numbers_are_validated() {
        let config = config();
        for body in [
            serde_json::json!({"price": 0.0, "amount": 1.0}),
            serde_json::json!({"price": -1.0, "amount": 1.0}),
            serde_json::json!({"price": f64::NAN, "amount": 1.0}),
            serde_json::json!({"price": 1.0, "amount": -0.5}),
            serde_json::json!({"price": 1.0, "amount": f64::INFINITY}),
            // No price at all.
            serde_json::json!({"amount": 1.0}),
        ] {
            assert!(
                decode_ticks(&body, &config).is_empty(),
                "untrusted numbers must be refused: {body}"
            );
        }
        // An absurd timestamp is clamped to now rather than trusted.
        let tick = decode_ticks(
            &serde_json::json!({"price": 1.0, "amount": 1.0, "timestamp_ms": -5}),
            &config,
        );
        assert_eq!(tick.len(), 1);
        assert!(tick[0].timestamp_ms > 0);
    }

    #[test]
    fn arrays_of_ticks_are_capped() {
        let body = Value::Array(
            (0..MAX_TICKS_PER_FRAME + 50)
                .map(|index| serde_json::json!({"price": 1.0 + index as f64, "amount": 1.0}))
                .collect(),
        );
        assert_eq!(decode_ticks(&body, &config()).len(), MAX_TICKS_PER_FRAME);
    }

    // -- books ------------------------------------------------------------

    #[test]
    fn a_book_snapshot_is_sorted_and_validated() {
        let body = serde_json::json!({
            "bids": [
                {"price": 100.0, "quantity": 1.0},
                {"price": 0.0, "quantity": 1.0},
                {"price": 102.0, "quantity": 2.0},
                {"price": 101.0, "quantity": 0.0},
                {"price": 99.0, "quantity": -1.0}
            ],
            "asks": [
                {"price": 105.0, "quantity": 1.0},
                {"price": 103.0, "quantity": 2.0}
            ],
            "timestamp_ms": 1_796_739_000_000i64,
            "nonce": 42
        });
        let update = decode_book_update(&body, &config(), false).expect("update");
        let book = book_from_update(&update);
        assert_eq!(
            book.bids
                .iter()
                .map(|level| level.price)
                .collect::<Vec<_>>(),
            vec![102.0, 100.0]
        );
        assert_eq!(
            book.asks
                .iter()
                .map(|level| level.price)
                .collect::<Vec<_>>(),
            vec![103.0, 105.0]
        );
        assert_eq!(book.nonce, Some(42));
        assert_eq!(book.best_bid(), Some(102.0));
    }

    #[test]
    fn a_snapshot_replaces_and_a_delta_merges() {
        let config = config();
        let snapshot = decode_book_update(
            &serde_json::json!({
                "bids": [{"price": 100.0, "quantity": 1.0}, {"price": 99.0, "quantity": 1.0}],
                "asks": [{"price": 101.0, "quantity": 1.0}]
            }),
            &config,
            false,
        )
        .expect("snapshot");
        let mut book = book_from_update(&snapshot);
        let before = book.clone();

        let delta = decode_book_update(
            &serde_json::json!({
                "bids": [{"price": 100.0, "quantity": 5.0}, {"price": 98.0, "quantity": 2.0}],
                "asks": [{"price": 101.0, "quantity": 0.0}]
            }),
            &config,
            true,
        )
        .expect("delta");
        apply_book_delta(&mut book, &delta);

        // 100.0 was updated in place, 98.0 added, 99.0 kept, 101.0 deleted.
        assert_eq!(book.bids.len(), 3);
        assert_eq!(book.bids[0].price, 100.0);
        assert_eq!(book.bids[0].quantity, 5.0);
        assert!(book.asks.is_empty(), "a zero quantity deletes a level");
        // The snapshot itself was untouched.
        assert_eq!(before.asks.len(), 1);
    }

    #[test]
    fn book_levels_are_capped_per_side() {
        let bids: Vec<Value> = (1..=(MAX_LEVELS_PER_SIDE as i32 + 100))
            .map(|index| serde_json::json!({"price": index as f64, "quantity": 1.0}))
            .collect();
        let body = serde_json::json!({ "bids": bids, "asks": [] });
        let update = decode_book_update(&body, &config(), false).expect("update");
        assert_eq!(update.bids.len(), MAX_LEVELS_PER_SIDE);
    }

    // -- candles ----------------------------------------------------------

    #[test]
    fn candles_decode_from_an_object_and_an_array() {
        let single = serde_json::json!({
            "timestamp": 1_796_739_000_000i64,
            "open": 100.0, "high": 110.0, "low": 90.0, "close": 105.0, "volume": 12.5
        });
        let many = serde_json::json!([
            {"timestamp": 1_796_739_000_000i64, "open": 100.0, "high": 110.0, "low": 90.0,
             "close": 105.0, "volume": 12.5},
            {"timestamp": 1_796_738_940_000i64, "open": 99.0, "high": 101.0, "low": 98.0,
             "close": 100.0, "volume": 3.0}
        ]);
        assert_eq!(decode_candles(&single).len(), 1);
        let candles = decode_candles(&many);
        assert_eq!(candles.len(), 2);
        // Sorted oldest-first, because the chart assumes it.
        assert_eq!(candles[0].timestamp, 1_796_738_940_000);
        assert_eq!(candles[1].timestamp, 1_796_739_000_000);
    }

    #[test]
    fn an_iso_timestamp_is_accepted() {
        let candles = decode_candles(&serde_json::json!({
            "timestamp": "2026-12-08T13:30:00.000Z",
            "open": 1.0, "high": 2.0, "low": 0.5, "close": 1.5, "volume": 1.0
        }));
        assert_eq!(candles.len(), 1);
        assert!(candles[0].timestamp > 1_700_000_000_000);
    }

    #[test]
    fn broken_candles_are_dropped() {
        let body = serde_json::json!([
            {"timestamp": 1_796_739_000_000i64, "open": 0.0, "high": 1.0, "low": 1.0,
             "close": 1.0, "volume": 1.0},
            {"timestamp": 1_796_739_000_000i64, "open": 1.0, "high": 1.0, "low": 1.0,
             "close": 1.0, "volume": -1.0},
            {"timestamp": 0, "open": 1.0, "high": 1.0, "low": 1.0, "close": 1.0, "volume": 1.0},
            {"open": 1.0}
        ]);
        assert!(decode_candles(&body).is_empty());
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
    fn subscription_frames_carry_the_pane_knobs() {
        let config = config();
        let frame = subscription_frame(&config, FeedChannel::Orderbook);
        assert_eq!(frame["op"], "sub");
        assert_eq!(frame["channel"], "orderbook");
        assert_eq!(frame["exchange"], "binance");
        assert_eq!(frame["symbol"], "BTC/USDT");
        assert_eq!(frame["timeframe"], "1m");
        assert_eq!(frame["limit"], serde_json::json!(20));
        assert_eq!(resync_frame(FeedChannel::Trades)["op"], "resync");
        assert_eq!(hello_frame()["client"], "finter");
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
        assert!(matches_pane(&config, "binance", "BTC/USDT"));
        assert!(matches_pane(&config, "BINANCE", "btc-usdt"));
        assert!(matches_pane(&config, "binance", "BTCUSDT"));
        // An empty identity came from this subscription, so it is accepted.
        assert!(matches_pane(&config, "", ""));
        assert!(!matches_pane(&config, "binance", "ETH/USDT"));
        assert!(!matches_pane(&config, "okx", "BTC/USDT"));
    }

    #[test]
    fn an_error_frame_is_not_data() {
        let mut harness = context();
        let mut state = FeedState::new("test-feed");
        let parsed = frame(r#"{"op":"error","message":"invalid symbol"}"#);
        assert!(state.handle(parsed, &harness.ctx).is_none());
        assert!(harness.tick_rx.try_recv().is_err());
    }
}
