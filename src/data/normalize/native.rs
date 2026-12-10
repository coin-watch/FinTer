//! FinTer's own feed shape: the envelope and the bodies the README documents.
//!
//! This is the format every existing `feeds.json` uses, and it keeps its behaviour
//! exactly: `{"op":"data","channel":"ticker","data":<body>}` with `snapshot`/`delta`
//! selecting replace-versus-merge semantics, plus a *bare* body — a body without an
//! envelope — which a simple endpoint returns and which is treated as a complete
//! value for the channel that asked.
//!
//! The envelope is parsed here rather than in the provider because the provider needs
//! the channel, the sequence number and the snapshot marker before it can decide what
//! to publish; the bodies are decoded here because [`super::decode_rest`] and
//! [`super::decode_ws`] have to answer with canonical types for the same input.

use serde_json::Value;
use tracing::debug;

use crate::data::feed_sources::FeedChannel;
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::PriceLevel;
use crate::data::tick::UnifiedTick;

use super::sanitize::{
    self, MAX_CANDLES_PER_FRAME, MAX_LEVELS_PER_SIDE, MAX_TICKS_PER_FRAME, capped,
};
use super::units;
use super::{DecodeCtx, DecodeError, MarketEvent};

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
pub(crate) fn infer_channel(body: &Value) -> Option<FeedChannel> {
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

/// Fill the identity fields a body may leave out.
fn fill_identity(object: &mut serde_json::Map<String, Value>, ctx: &DecodeCtx<'_>) {
    if !object.contains_key("exchange") {
        object.insert(
            "exchange".to_string(),
            Value::String(ctx.exchange.to_string()),
        );
    }
    if !object.contains_key("symbol") {
        object.insert("symbol".to_string(), Value::String(ctx.symbol.to_string()));
    }
}

/// Decode one tick body (a single object, or an array of them).
pub(crate) fn ticks(body: &Value, ctx: &DecodeCtx<'_>) -> Vec<UnifiedTick> {
    let items: Vec<&Value> = match body {
        Value::Array(items) => capped(items, MAX_TICKS_PER_FRAME).iter().collect(),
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
        fill_identity(map, ctx);
        if !map.contains_key("side") {
            map.insert("side".to_string(), Value::String("unknown".to_string()));
        }
        if !map.contains_key("timestamp_ms")
            && let Some(alias) = map.get("timestamp").cloned()
        {
            map.insert("timestamp_ms".to_string(), alias);
        }
        if !map.contains_key("timestamp_ms") {
            map.insert("timestamp_ms".to_string(), Value::from(ctx.now_ms));
        }
        let Ok(tick) = serde_json::from_value::<UnifiedTick>(value) else {
            debug!("feed: dropping a tick that does not match the wire shape");
            continue;
        };
        if let Some(tick) = sanitize::tick(tick) {
            ticks.push(tick);
        }
    }
    ticks
}

/// Levels from one book side, validated.
///
/// `allow_zero` keeps zero-quantity levels, which a delta uses to delete a price
/// level. A malformed level is dropped, never defaulted.
pub(crate) fn levels(rows: Option<&Value>, allow_zero: bool) -> Vec<PriceLevel> {
    let Some(rows) = rows.and_then(Value::as_array) else {
        return Vec::new();
    };
    capped(rows, MAX_LEVELS_PER_SIDE)
        .iter()
        .filter_map(|row| {
            let price = units::number_at(row, "price").or_else(|| units::number_at(row, "p"))?;
            let quantity = units::number_at(row, "quantity")
                .or_else(|| units::number_at(row, "amount"))
                .or_else(|| units::number_at(row, "q"))?;
            sanitize::level(price, quantity, allow_zero)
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

/// Decode a book body, filling a missing identity from the decode context.
pub(crate) fn book_update(
    body: &Value,
    ctx: &DecodeCtx<'_>,
    allow_zero: bool,
) -> Option<BookUpdate> {
    let object = body.as_object()?;
    if !object.contains_key("bids") && !object.contains_key("asks") {
        return None;
    }
    let bids = levels(object.get("bids"), allow_zero);
    let asks = levels(object.get("asks"), allow_zero);
    if bids.is_empty() && asks.is_empty() {
        return None;
    }
    let exchange = units::text_at(body, "exchange")
        .map(str::to_string)
        .unwrap_or_else(|| ctx.exchange.to_string());
    let symbol = units::text_at(body, "symbol")
        .map(str::to_string)
        .unwrap_or_else(|| ctx.symbol.to_string());
    let timestamp_ms = object
        .get("timestamp_ms")
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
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

/// Decode candle bodies: a single object, an array, or OHLCV row arrays.
pub(crate) fn candles(body: &Value) -> Vec<OhlcvCandle> {
    let items: Vec<&Value> = match body {
        Value::Array(items) => capped(items, MAX_CANDLES_PER_FRAME).iter().collect(),
        other => vec![other],
    };
    let mut candles = Vec::with_capacity(items.len());
    for item in items {
        let Some(candle) = candle(item) else {
            continue;
        };
        candles.push(candle);
    }
    // Oldest first: the chart's merge assumes it and the pager's `until` filter does
    // too.
    candles.sort_by_key(|candle| candle.timestamp);
    candles
}

/// Parse and validate one candle from a native body.
fn candle(item: &Value) -> Option<OhlcvCandle> {
    let candle: OhlcvCandle = serde_json::from_value(item.clone()).ok()?;
    sanitize::candle(candle)
}

/// The native view of one REST body for `channel`.
///
/// A bare body is the channel's shape (what a simple endpoint returns); an envelope
/// is honoured when the body carries one, so a `rest` feed may serve `{"op":"data",
/// "channel":"ohlcv","data":[...]}` from the same URL it serves bare candles.
pub(crate) fn decode_body(
    channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let (channel, body) = match parse_frame(body) {
        Some(FeedFrame::Data(data)) => (data.channel, data.body),
        Some(FeedFrame::Control(_)) => return Ok(Vec::new()),
        None => (channel, body.clone()),
    };
    let events = match channel {
        FeedChannel::Ticker | FeedChannel::Trades => ticks(&body, ctx)
            .into_iter()
            .map(|tick| match channel {
                FeedChannel::Trades => MarketEvent::Trade(tick),
                _ => MarketEvent::Ticker(tick),
            })
            .collect::<Vec<_>>(),
        FeedChannel::Orderbook => book_update(&body, ctx, false)
            .and_then(|update| {
                sanitize::book(
                    &update.exchange,
                    &update.symbol,
                    update.bids,
                    update.asks,
                    update.timestamp_ms,
                    update.nonce,
                )
            })
            .map(|book| vec![MarketEvent::Book(book)])
            .unwrap_or_default(),
        FeedChannel::Ohlcv => {
            let candles = candles(&body);
            if candles.is_empty() {
                Vec::new()
            } else {
                vec![MarketEvent::Candles(candles)]
            }
        }
    };
    if events.is_empty() {
        return Err(DecodeError::NoUsableData {
            format: "native",
            channel: channel.as_str(),
        });
    }
    Ok(events)
}

/// The native view of one WebSocket frame.
///
/// A control frame is silent (the provider logs it), an unknown frame is ignored, and
/// a data frame decodes on its own declared channel.
pub(crate) fn decode_frame(
    value: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    match parse_frame(value) {
        Some(FeedFrame::Data(data)) => decode_body(data.channel, &data.body, ctx),
        Some(FeedFrame::Control(_)) | None => Ok(Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// Frames FinTer sends
// ---------------------------------------------------------------------------

/// The subscription frame for one channel: the only frame a native feed expects.
pub(crate) fn subscription_frame(channel: FeedChannel, ctx: &DecodeCtx<'_>) -> Value {
    serde_json::json!({
        "op": "sub",
        "channel": channel.as_str(),
        "exchange": ctx.exchange,
        "symbol": ctx.symbol,
        "timeframe": ctx.timeframe,
        "limit": ctx.limit,
    })
}

/// Ask a native feed to resend a channel after a sequence gap.
pub(crate) fn resync_frame(channel: FeedChannel) -> Value {
    serde_json::json!({"op": "resync", "channel": channel.as_str()})
}

/// The greeting a native feed may answer; other formats have no such verb.
pub(crate) fn hello_frame() -> Value {
    serde_json::json!({
        "op": "hello",
        "client": "finter",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::products::MarketType;
    use crate::data::tick::TradeSide;

    fn ctx() -> DecodeCtx<'static> {
        DecodeCtx {
            exchange: "binance",
            symbol: "BTC/USDT",
            product: MarketType::Spot,
            timeframe: "1m",
            now_ms: 1_796_739_000_000,
            mapping: None,
            vendor_symbol: "BTC/USDT",
            apikey: None,
            dataset: None,
            limit: 0,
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

        // The op may name the semantics instead.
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
        let ticks = ticks(&body, &ctx());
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
        let ticks = ticks(&body, &ctx());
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
                ticks(&body, &ctx()).is_empty(),
                "untrusted numbers must be refused: {body}"
            );
        }
        // An absurd timestamp is clamped to now rather than trusted.
        let tick = ticks(
            &serde_json::json!({"price": 1.0, "amount": 1.0, "timestamp_ms": -5}),
            &ctx(),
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
        assert_eq!(ticks(&body, &ctx()).len(), MAX_TICKS_PER_FRAME);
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
        let update = book_update(&body, &ctx(), false).expect("update");
        let book = sanitize::book(
            &update.exchange,
            &update.symbol,
            update.bids,
            update.asks,
            update.timestamp_ms,
            update.nonce,
        )
        .expect("book");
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
    fn book_levels_are_capped_per_side() {
        let bids: Vec<Value> = (1..=(MAX_LEVELS_PER_SIDE as i32 + 100))
            .map(|index| serde_json::json!({"price": index as f64, "quantity": 1.0}))
            .collect();
        let body = serde_json::json!({ "bids": bids, "asks": [] });
        let update = book_update(&body, &ctx(), false).expect("update");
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
        assert_eq!(candles(&single).len(), 1);
        let candles = candles(&many);
        assert_eq!(candles.len(), 2);
        // Sorted oldest-first, because the chart assumes it.
        assert_eq!(candles[0].timestamp, 1_796_738_940_000);
        assert_eq!(candles[1].timestamp, 1_796_739_000_000);
    }

    #[test]
    fn an_iso_timestamp_is_accepted() {
        let candles = candles(&serde_json::json!({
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
        assert!(candles(&body).is_empty());
    }

    // -- bare bodies through the shared entry point -----------------------

    #[test]
    fn a_bare_body_decodes_for_the_channel_that_asked() {
        let tick = decode_body(
            FeedChannel::Ticker,
            &serde_json::json!({"price": 47000.5, "amount": 0.0}),
            &ctx(),
        )
        .expect("events");
        assert!(matches!(tick.as_slice(), [MarketEvent::Ticker(_)]));

        let envelope = decode_body(
            FeedChannel::Ticker,
            &serde_json::json!({"op":"data","channel":"trades","data":{"price":1.0,"amount":1.0}}),
            &ctx(),
        )
        .expect("events");
        assert!(
            matches!(envelope.as_slice(), [MarketEvent::Trade(_)]),
            "an envelope's own channel wins over the polled one"
        );

        assert_eq!(
            decode_body(FeedChannel::Ticker, &serde_json::json!({}), &ctx()).unwrap_err(),
            DecodeError::NoUsableData {
                format: "native",
                channel: "ticker"
            }
        );
    }

    #[test]
    fn a_socket_frame_decodes_on_its_declared_channel() {
        let events = decode_frame(
            &serde_json::json!({"op":"data","channel":"trades",
                "data":{"price":1.0,"amount":1.0,"side":"buy"}}),
            &ctx(),
        )
        .expect("trade");
        assert!(matches!(events.as_slice(), [MarketEvent::Trade(_)]));
        // Control frames carry no data and are not an error.
        assert!(
            decode_frame(&serde_json::json!({"op":"hello"}), &ctx())
                .expect("a control frame is silent")
                .is_empty()
        );
        assert!(
            decode_frame(&serde_json::json!({"op":"funding"}), &ctx())
                .expect("an unknown op is ignored")
                .is_empty()
        );
    }

    #[test]
    fn outgoing_frames_carry_the_pane_knobs() {
        let ctx = ctx().with_limit(20);
        let frame = subscription_frame(FeedChannel::Orderbook, &ctx);
        assert_eq!(frame["op"], "sub");
        assert_eq!(frame["channel"], "orderbook");
        assert_eq!(frame["exchange"], "binance");
        assert_eq!(frame["symbol"], "BTC/USDT");
        assert_eq!(frame["timeframe"], "1m");
        assert_eq!(frame["limit"], serde_json::json!(20));
        assert_eq!(resync_frame(FeedChannel::Trades)["op"], "resync");
        assert_eq!(hello_frame()["client"], "finter");
    }
}
