//! One normalization layer: any vendor's market data becomes FinTer's.
//!
//! A market pane consumes exactly four shapes — [`UnifiedTick`],
//! [`OhlcvCandle`](crate::data::models::OhlcvCandle),
//! [`OrderBook`] and its [`PriceLevel`]s — and it must not care which vendor
//! produced them. This module is the seam: every transport hands it a decoded JSON
//! value plus a [`DecodeCtx`], and gets back [`MarketEvent`]s in those canonical
//! types. Nothing here knows about sockets, panes or retries; nothing outside here
//! knows about vendors.
//!
//! # Formats
//!
//! | [`PayloadFormat`] | what it speaks |
//! |-------------------|----------------|
//! | [`PayloadFormat::Native`] | FinTer's own envelope and bodies (`{"op":"data",…}`) |
//! | [`PayloadFormat::Ccxt`] | ccxt unified JSON (rows of arrays, `{bids, asks}`, ticker/trade objects) |
//! | [`PayloadFormat::Polygon`] | Polygon aggregates, snapshots and `XT`/`A`/`T`/`Q` messages |
//! | [`PayloadFormat::Databento`] | DBN-JSON records (`ohlcv-*`, `trades`, `mbp-10`) |
//! | [`PayloadFormat::Mapped`] | any vendor, described by a [`Mapping`] in `feeds.json` |
//!
//! # The contract
//!
//! - timestamps are **milliseconds** since the Unix epoch. Nanoseconds, microseconds,
//!   seconds and ISO-8601 are accepted and converted ([`units::timestamp_ms`]);
//! - prices and sizes are `f64`, finite, price > 0, size ≥ 0
//!   ([`sanitize`]);
//! - sides are `buy`/`sell`/`unknown`, from words or `B`/`S`/`A`/`N` letters
//!   ([`units::side`]);
//! - a book is best-first on both sides and capped, and an empty book is not
//!   published;
//! - every frame is capped, and a malformed item is dropped rather than defaulted.
//!
//! # What the context carries
//!
//! [`DecodeCtx`] is what a decoder may know besides the payload: the pane's identity
//! (used to label a body that omits `exchange`/`symbol`), the vendor's symbol
//! spelling, the timeframe, a fixed clock (so tests and decoders agree on "now"), the
//! mapping for [`PayloadFormat::Mapped`], and three vendor knobs a subscribe frame
//! can need — `apikey` (Polygon's in-band auth), `dataset` (Databento's dataset) and
//! `limit` (how many rows this channel asked for). The API key is never printed: the
//! `Debug` implementation redacts it, exactly like [`crate::data::feed_sources`]
//! does for a feed's headers.

pub mod ccxt;
pub mod databento;
pub mod mapped;
pub mod native;
pub mod polygon;
pub mod sanitize;
pub mod units;

pub use mapped::Mapping;

use std::fmt;

use serde_json::Value;

use crate::data::feed_sources::FeedChannel;
use crate::data::local_feed::PollContext;
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::OrderBook;
use crate::data::products::MarketType;
use crate::data::tick::UnifiedTick;

/// Live candles kept in the replay cache (matches `CandleFeed`'s buffer size).
const MAX_CACHED_CANDLES: usize = 10_000;

/// The wire format a declared feed speaks.
///
/// Parsing is case-insensitive and trims, because it comes from a hand-written JSON
/// file. An unknown value is *not* defaulted here — the registry skips the entry and
/// says why, so a typo never silently becomes `native`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PayloadFormat {
    /// FinTer's own envelope and bodies. The default, so every existing
    /// `feeds.json` behaves exactly as it did.
    #[default]
    Native,
    /// ccxt unified JSON — what the venue pollers already speak.
    Ccxt,
    /// Polygon aggregates, snapshots and WebSocket events.
    Polygon,
    /// Databento DBN-JSON records.
    Databento,
    /// Any vendor, described by a [`Mapping`].
    Mapped,
}

impl PayloadFormat {
    /// Every format, in the order the settings page offers them.
    pub const ALL: [PayloadFormat; 5] = [
        PayloadFormat::Native,
        PayloadFormat::Ccxt,
        PayloadFormat::Polygon,
        PayloadFormat::Databento,
        PayloadFormat::Mapped,
    ];

    /// The word used in `feeds.json`, in logs and on the settings page.
    pub const fn as_str(self) -> &'static str {
        match self {
            PayloadFormat::Native => "native",
            PayloadFormat::Ccxt => "ccxt",
            PayloadFormat::Polygon => "polygon",
            PayloadFormat::Databento => "databento",
            PayloadFormat::Mapped => "mapped",
        }
    }

    /// One-sentence description for the settings page.
    pub const fn description(self) -> &'static str {
        match self {
            PayloadFormat::Native => "FinTer's own frame contract.",
            PayloadFormat::Ccxt => "ccxt unified JSON straight from a venue.",
            PayloadFormat::Polygon => "Polygon aggregates, snapshots and sockets.",
            PayloadFormat::Databento => "Databento DBN-JSON records.",
            PayloadFormat::Mapped => "Any vendor, described by a mapping below.",
        }
    }

    /// Parse a format name, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        PayloadFormat::ALL
            .into_iter()
            .find(|format| raw.eq_ignore_ascii_case(format.as_str()))
    }

    /// True for the format that needs a [`Mapping`] to decode anything.
    pub const fn needs_mapping(self) -> bool {
        matches!(self, PayloadFormat::Mapped)
    }
}

/// What a decoder may know about the pane and the vendor besides the payload.
///
/// `Debug` is written by hand: [`DecodeCtx::apikey`] is a credential, and a derived
/// `Debug` would print it the first time somebody logged a context.
pub struct DecodeCtx<'a> {
    /// Exchange id the pane reads (`binance`, `polygon`, `vendor-x`).
    pub exchange: &'a str,
    /// FinTer symbol the pane reads (`BTC/USDT`).
    pub symbol: &'a str,
    /// Catalog product family, for formats whose schema depends on it.
    pub product: MarketType,
    /// Pane timeframe (`1m`), used by subscribe frames and aggregates.
    pub timeframe: &'a str,
    /// Fixed clock, so a decoder and its tests agree on "now".
    pub now_ms: i64,
    /// The mapping, for [`PayloadFormat::Mapped`].
    pub mapping: Option<&'a Mapping>,
    /// The vendor's own spelling of the symbol (`X:BTC-USD`, `BTC-USDT`).
    pub vendor_symbol: &'a str,
    /// The feed's `apikey` header value, for vendors that authenticate in-band.
    pub apikey: Option<&'a str>,
    /// The vendor dataset a subscribe frame must name (Databento).
    pub dataset: Option<&'a str>,
    /// Rows this channel asked for, carried into the native subscription frame.
    pub limit: u32,
}

impl<'a> DecodeCtx<'a> {
    /// A context for one pane, with the pane's own identity and the current clock.
    pub fn new(exchange: &'a str, symbol: &'a str, timeframe: &'a str) -> Self {
        Self {
            exchange,
            symbol,
            product: crate::data::products::infer_product(exchange, symbol, None),
            timeframe,
            now_ms: units::now_ms(),
            mapping: None,
            vendor_symbol: symbol,
            apikey: None,
            dataset: None,
            limit: 100,
        }
    }

    /// Replace the decoders' clock.
    pub fn with_now(mut self, now_ms: i64) -> Self {
        self.now_ms = now_ms;
        self
    }

    /// Replace the vendor's symbol spelling.
    pub fn with_vendor_symbol(mut self, vendor_symbol: &'a str) -> Self {
        self.vendor_symbol = vendor_symbol;
        self
    }

    /// Attach the mapping a `mapped` feed declared.
    pub fn with_mapping(mut self, mapping: &'a Mapping) -> Self {
        self.mapping = Some(mapping);
        self
    }

    /// Attach the feed's API key (never logged).
    pub fn with_apikey(mut self, apikey: &'a str) -> Self {
        self.apikey = Some(apikey);
        self
    }

    /// Attach the vendor dataset a subscribe frame names.
    pub fn with_dataset(mut self, dataset: &'a str) -> Self {
        self.dataset = Some(dataset);
        self
    }

    /// Set the row limit for the channel being subscribed or polled.
    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit;
        self
    }
}

impl fmt::Debug for DecodeCtx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodeCtx")
            .field("exchange", &self.exchange)
            .field("symbol", &self.symbol)
            .field("product", &self.product)
            .field("timeframe", &self.timeframe)
            .field("now_ms", &self.now_ms)
            .field("mapping", &self.mapping)
            .field("vendor_symbol", &self.vendor_symbol)
            .field("apikey", &self.apikey.map(|_| "<redacted>"))
            .field("dataset", &self.dataset)
            .field("limit", &self.limit)
            .finish()
    }
}

/// One decoded market datum, in the canonical type its pane consumes.
#[derive(Clone, Debug)]
pub enum MarketEvent {
    /// A price snapshot: the ticker channel and the trade desk's mark price.
    Ticker(UnifiedTick),
    /// One fill for the tape.
    Trade(UnifiedTick),
    /// A complete book for the depth pane.
    Book(OrderBook),
    /// One batch of candles, oldest first.
    Candles(Vec<OhlcvCandle>),
}

impl MarketEvent {
    /// The channel this event belongs to.
    pub const fn channel(&self) -> FeedChannel {
        match self {
            MarketEvent::Ticker(_) => FeedChannel::Ticker,
            MarketEvent::Trade(_) => FeedChannel::Trades,
            MarketEvent::Book(_) => FeedChannel::Orderbook,
            MarketEvent::Candles(_) => FeedChannel::Ohlcv,
        }
    }
}

/// Why a body did not decode.
///
/// Deliberately *not* an `anyhow::Error`: the provider decides whether a failure is
/// worth a log line, and a shape error must never carry a payload (a payload can hold
/// a credential in a feed that echoes its request).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The format cannot serve that channel at all.
    UnsupportedChannel {
        format: &'static str,
        channel: &'static str,
    },
    /// The body is not the shape this format documents.
    UnexpectedShape {
        format: &'static str,
        detail: String,
    },
    /// The right shape, but nothing in it survived validation.
    NoUsableData {
        format: &'static str,
        channel: &'static str,
    },
    /// A `mapped` feed without a mapping to apply.
    MappingRequired,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::UnsupportedChannel { format, channel } => {
                write!(f, "`{format}` has no decoder for the {channel} channel")
            }
            DecodeError::UnexpectedShape { format, detail } => {
                write!(f, "`{format}` body is not the documented shape: {detail}")
            }
            DecodeError::NoUsableData { format, channel } => {
                write!(f, "`{format}` body carried no usable {channel} data")
            }
            DecodeError::MappingRequired => {
                write!(f, "a `mapped` feed needs a `mapping` object in feeds.json")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// Decode one REST body for `channel`.
///
/// The caller says which channel it polled; a self-describing payload (the native
/// envelope, a Polygon `results` block, a Databento record) may still override it.
pub fn decode_rest(
    format: PayloadFormat,
    channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    match format {
        PayloadFormat::Native => native::decode_body(channel, body, ctx),
        PayloadFormat::Ccxt => ccxt::decode(channel, body, ctx),
        PayloadFormat::Polygon => polygon::decode_rest(channel, body, ctx),
        PayloadFormat::Databento => databento::decode(channel, body, ctx),
        PayloadFormat::Mapped => mapped::decode(channel, body, ctx),
    }
}

/// Decode one WebSocket frame.
///
/// Unlike [`decode_rest`] there is no channel argument: a socket interleaves its
/// subscription, so each format reads the channel out of the frame (the native
/// envelope declares it, Polygon's `ev` implies it, Databento's record shape decides,
/// and ccxt's shape is unambiguous).
pub fn decode_ws(
    format: PayloadFormat,
    frame: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    match format {
        PayloadFormat::Native => native::decode_frame(frame, ctx),
        PayloadFormat::Ccxt => ccxt::decode_frame(frame, ctx),
        PayloadFormat::Polygon => polygon::decode_ws(frame, ctx),
        PayloadFormat::Databento => databento::decode_frame(frame, ctx),
        PayloadFormat::Mapped => mapped::decode_frame(frame, ctx),
    }
}

/// The frames a WebSocket session must send for `channel`.
///
/// `native` speaks FinTer's `{"op":"sub"}`; Polygon authenticates and subscribes;
/// Databento subscribes with a schema; ccxt and mapped feeds have no subscribe
/// protocol FinTer could invent, so they send nothing. This is also what a resync
/// re-sends, which is why a vendor socket never sees FinTer's own frame.
pub fn subscription_frames(
    format: PayloadFormat,
    channel: FeedChannel,
    ctx: &DecodeCtx<'_>,
) -> Vec<Value> {
    match format {
        PayloadFormat::Native => vec![native::subscription_frame(channel, ctx)],
        PayloadFormat::Ccxt => Vec::new(),
        PayloadFormat::Polygon => polygon::subscription_frames(channel, ctx),
        PayloadFormat::Databento => databento::subscription_frames(channel, ctx),
        PayloadFormat::Mapped => mapped::subscription_frames(),
    }
}

/// The re-subscription frame a resync sends, if the format has one.
pub fn resync_frames(
    format: PayloadFormat,
    channel: FeedChannel,
    ctx: &DecodeCtx<'_>,
) -> Vec<Value> {
    match format {
        PayloadFormat::Native => vec![native::resync_frame(channel)],
        // A vendor has no resync verb: asking again in its own protocol is the
        // closest thing, and it is what its subscribe frame does.
        _ => subscription_frames(format, channel, ctx),
    }
}

/// True when a decoded item belongs to the pane that subscribed.
///
/// A feed may multiplex many symbols onto one socket; publishing another pair's
/// ticks would corrupt this pane's mark price and tape. Symbols are compared with
/// the bridge's key ([`crate::data::bridge::normalize_symbol_key`]) so `BTC/USDT`,
/// `BTC-USDT` and `BTCUSDT` are the same market, and a missing identity is accepted
/// because the feed spoke to this subscription.
pub(crate) fn matches_pane(ctx: &DecodeCtx<'_>, exchange: &str, symbol: &str) -> bool {
    if !exchange.trim().is_empty() && !exchange.trim().eq_ignore_ascii_case(ctx.exchange.trim()) {
        return false;
    }
    if symbol.trim().is_empty() {
        return true;
    }
    crate::data::bridge::normalize_symbol_key(symbol)
        == crate::data::bridge::normalize_symbol_key(ctx.symbol)
}

/// Relabel a matched tick with the pane's own exchange/symbol spelling.
///
/// The frame's variant (`BTCUSDT`) matched the pane's key, but downstream keys (the
/// trade desk's mark price, the tape's headers) are looked up by the config symbol,
/// so publishing the pane's spelling keeps every lookup working.
pub(crate) fn adopt_identity(mut tick: UnifiedTick, ctx: &DecodeCtx<'_>) -> UnifiedTick {
    tick.exchange = ctx.exchange.to_string();
    tick.symbol = ctx.symbol.to_string();
    tick
}

// ---------------------------------------------------------------------------
// Publishing
// ---------------------------------------------------------------------------

/// Publish decoded events on a pane's channels, exactly once each.
///
/// This is the single place a decoded value becomes state: the ticker's replay cache
/// and mark price, the tape's broadcast, the book's mid-price rule and cache, and the
/// chart's merged history. Both the native provider and the venue pollers call it, so
/// a tick that arrives over a socket and one that arrives in a JSON body land the same
/// way — which is the whole point of the seam.
///
/// Duplicate suppression is the *caller's* job: the tape's memory lives in
/// [`crate::data::feed_stream::FeedState`], which sees frames in order.
pub fn publish(events: Vec<MarketEvent>, ctx: &PollContext) {
    for event in events {
        match event {
            MarketEvent::Ticker(tick) => publish_tick(ctx, tick),
            MarketEvent::Trade(tick) => publish_trade(ctx, tick),
            MarketEvent::Book(book) => publish_book(ctx, book),
            MarketEvent::Candles(candles) => publish_candles(ctx, candles),
        }
    }
}

/// A ticker: replay cache, mark price, broadcast.
pub fn publish_tick(ctx: &PollContext, tick: UnifiedTick) {
    let tick = std::sync::Arc::new(tick);
    if let Ok(mut cache) = ctx.last_tick.lock() {
        *cache = Some(std::sync::Arc::clone(&tick));
    }
    if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
        store.set_mark_price(&tick.symbol, tick.price);
    }
    let _ = ctx.tick_tx.send(tick);
}

/// A fill: mark price and the tape's broadcast.
pub fn publish_trade(ctx: &PollContext, tick: UnifiedTick) {
    if let Ok(mut store) = crate::data::trade_store::TradeStore::global().lock() {
        store.set_mark_price(&tick.symbol, tick.price);
    }
    let _ = ctx.trade_tx.send(std::sync::Arc::new(tick));
}

/// A book snapshot: cache, mid-price seed, broadcast.
///
/// The mid only seeds a *missing* mark price, so a depth poll can never overwrite the
/// last trade price.
pub fn publish_book(ctx: &PollContext, book: OrderBook) {
    let book = std::sync::Arc::new(book);
    if let Ok(mut cache) = ctx.last_book.lock() {
        *cache = Some(std::sync::Arc::clone(&book));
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

/// Candles: merge into the chart's replay cache and broadcast the batch.
pub fn publish_candles(ctx: &PollContext, candles: Vec<OhlcvCandle>) {
    if let Ok(mut cache) = ctx.history.lock() {
        let mut merged = cache.take().map(|arc| (*arc).clone()).unwrap_or_default();
        crate::data::local_market::merge_candles(&mut merged, &candles);
        if merged.len() > MAX_CACHED_CANDLES {
            let excess = merged.len() - MAX_CACHED_CANDLES;
            merged.drain(..excess);
        }
        *cache = Some(std::sync::Arc::new(merged));
    }
    if ctx.ohlcv_tx.receiver_count() > 0 {
        let _ = ctx.ohlcv_tx.send(std::sync::Arc::new(candles));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_parse_case_insensitively_and_round_trip() {
        for format in PayloadFormat::ALL {
            assert_eq!(
                PayloadFormat::parse(format.as_str()),
                Some(format),
                "{} round-trips",
                format.as_str()
            );
            assert_eq!(
                PayloadFormat::parse(&format.as_str().to_ascii_uppercase()),
                Some(format)
            );
        }
        assert_eq!(
            PayloadFormat::parse(" native "),
            Some(PayloadFormat::Native)
        );
        assert_eq!(PayloadFormat::parse(""), None);
        assert_eq!(PayloadFormat::parse("bloomberg"), None);
        assert_eq!(PayloadFormat::default(), PayloadFormat::Native);
        assert!(PayloadFormat::Mapped.needs_mapping());
        assert!(!PayloadFormat::Polygon.needs_mapping());
    }

    #[test]
    fn a_context_never_prints_its_api_key() {
        let ctx = DecodeCtx::new("polygon", "BTC/USDT", "1m").with_apikey("super-secret");
        let printed = format!("{ctx:?}");
        assert!(printed.contains("<redacted>"));
        assert!(
            !printed.contains("super-secret"),
            "a credential must not reach a log line: {printed}"
        );
    }

    #[test]
    fn a_context_labels_the_pane_and_the_vendor_separately() {
        let ctx = DecodeCtx::new("polygon", "BTC/USDT", "1m").with_vendor_symbol("X:BTC-USD");
        assert_eq!(ctx.symbol, "BTC/USDT");
        assert_eq!(ctx.vendor_symbol, "X:BTC-USD");
        assert_eq!(ctx.now_ms, units::now_ms());
    }
}
