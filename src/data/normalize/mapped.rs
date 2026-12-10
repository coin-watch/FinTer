//! The config-only adapter: any vendor, no build.
//!
//! Every other decoder in this module knows a vendor. This one knows nothing: it
//! reads a [`Mapping`] — a handful of JSON paths out of `feeds.json` — and applies
//! it. A venue whose shape fits "rows of objects with these keys" or "an object with
//! two level arrays" needs no code at all, which is the difference between a new
//! integration and a JSON edit.
//!
//! Paths are dot-separated keys with numeric indices for arrays (`data.0.items`).
//! Every path has the default the field is named after (`o`, `h`, `l`, `c`, `v`,
//! `t`, `price`, `amount`, `side`, `timestamp`, `trade_id`, `bids`, `asks`), so a
//! mapping only states what differs — and an *empty* mapping is rejected at load
//! time, because "mapped" with nothing mapped is a configuration mistake, not a
//! format.
//!
//! ```json
//! {"format":"mapped",
//!  "mapping":{"envelope":"result","rows":"data","timestamp":"time","open":"open",
//!             "volume":"vol","price":"last","amount":"size"}}
//! ```

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::data::feed_sources::FeedChannel;
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::{OrderBook, PriceLevel};
use crate::data::tick::UnifiedTick;

use super::sanitize::{self, MAX_CANDLES_PER_FRAME, MAX_TICKS_PER_FRAME, capped};
use super::units;
use super::{DecodeCtx, DecodeError, MarketEvent};

/// Where a vendor puts the fields FinTer needs.
///
/// Every field is optional and falls back to the conventional key of the same name,
/// so the shortest useful mapping is one line. Unknown keys are accepted and kept:
/// a mapping written by a newer build must not be rejected by this one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    /// Object the payload hangs from, e.g. `"result"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<String>,
    /// Array of rows inside the payload, e.g. `"data"`. Absent means the payload is
    /// the array (or a single row).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<String>,
    // -- candles ---------------------------------------------------------
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<String>,
    /// Candle timestamp. Also used by ticks when `timestamp` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    // -- ticks -----------------------------------------------------------
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_id: Option<String>,
    // -- books -----------------------------------------------------------
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bids: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
    /// Level shape when it is an object: the price path (`"price"` by default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level_price: Option<String>,
    /// Level shape when it is an object: the quantity path (`"quantity"` by default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level_quantity: Option<String>,
}

impl Mapping {
    /// True when nothing at all was configured.
    ///
    /// A `mapped` feed with an empty mapping has no vendor knowledge to apply, so the
    /// registry refuses it with a reason instead of silently decoding nothing.
    pub fn is_empty(&self) -> bool {
        *self == Mapping::default()
    }

    /// The dot path for one field, or the conventional key it is named after.
    ///
    /// A blank value means "not set", exactly like an absent key: the mapping is
    /// hand-written JSON in `feeds.json` (and edited as raw JSON on the settings
    /// page), and an empty path is the empty string, which [`at`] resolves to the row
    /// *itself* — every field would then read from the row object instead of from its
    /// conventional key.
    fn path<'a>(field: &'a Option<String>, default: &'a str) -> &'a str {
        field
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .unwrap_or(default)
    }

    /// The rows a body holds, after `envelope` and `rows`.
    fn rows<'a>(&self, body: &'a Value) -> Option<&'a Value> {
        let mut current = body;
        if let Some(envelope) = self
            .envelope
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            current = at(current, envelope)?;
        }
        match self
            .rows
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            Some(rows) => Some(at(current, rows).unwrap_or(current)),
            None => Some(current),
        }
    }
}

/// Resolve a dot-separated path (`data.0.items`) in a JSON value.
pub fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for step in path.split('.').filter(|step| !step.is_empty()) {
        current = match current {
            Value::Array(items) => items.get(step.parse::<usize>().ok()?)?,
            Value::Object(map) => map.get(step)?,
            _ => return None,
        };
    }
    Some(current)
}

/// Decode one payload for `channel` through `ctx.mapping`.
pub(crate) fn decode(
    channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let mapping = ctx.mapping.ok_or(DecodeError::MappingRequired)?;
    let events = match channel {
        FeedChannel::Ohlcv => {
            let candles = candles(mapping, body);
            if candles.is_empty() {
                Vec::new()
            } else {
                vec![MarketEvent::Candles(candles)]
            }
        }
        FeedChannel::Ticker => first_row(mapping, body)
            .and_then(|row| tick(mapping, row, ctx, false))
            .map(|tick| vec![MarketEvent::Ticker(tick)])
            .unwrap_or_default(),
        FeedChannel::Trades => ticks(mapping, body, ctx),
        FeedChannel::Orderbook => book(mapping, body, ctx)
            .map(|book| vec![MarketEvent::Book(book)])
            .unwrap_or_default(),
    };
    if events.is_empty() {
        return Err(DecodeError::NoUsableData {
            format: "mapped",
            channel: channel.as_str(),
        });
    }
    Ok(events)
}

/// Decode one socket frame, reading the channel out of the mapping and the shape.
///
/// The mapping says where to look; the shape of the row says what it is: an object
/// with the mapped bid/ask arrays is a book, a row with the mapped open+close is a
/// candle, and a row with a mapped price is a fill. A mapping with no rows and no
/// level arrays is a configuration that cannot describe a frame.
pub(crate) fn decode_frame(
    frame: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let mapping = ctx.mapping.ok_or(DecodeError::MappingRequired)?;
    let channel = infer_channel(mapping, frame).ok_or_else(|| DecodeError::UnexpectedShape {
        format: "mapped",
        detail: "frame shape names no channel".to_string(),
    })?;
    decode(channel, frame, ctx)
}

/// The channel one mapped frame belongs to, judged by where its fields are.
fn infer_channel(mapping: &Mapping, frame: &Value) -> Option<FeedChannel> {
    let root = match mapping.envelope.as_deref().map(str::trim) {
        Some(envelope) if !envelope.is_empty() => at(frame, envelope).unwrap_or(frame),
        _ => frame,
    };
    if at(root, Mapping::path(&mapping.bids, "bids")).is_some()
        || at(root, Mapping::path(&mapping.asks, "asks")).is_some()
    {
        return Some(FeedChannel::Orderbook);
    }
    let rows = mapping.rows(frame)?;
    let probe = rows
        .as_array()
        .and_then(|items| items.first())
        .unwrap_or(rows);
    if at(probe, Mapping::path(&mapping.open, "o")).is_some()
        && at(probe, Mapping::path(&mapping.close, "c")).is_some()
    {
        Some(FeedChannel::Ohlcv)
    } else if at(probe, Mapping::path(&mapping.price, "price")).is_some() {
        // A row with a price and an amount moved size, so it is a fill; a row with a
        // price and no amount is a ticker, and must not be dropped as a sizeless trade.
        if at(probe, Mapping::path(&mapping.amount, "amount")).is_some() {
            Some(FeedChannel::Trades)
        } else {
            Some(FeedChannel::Ticker)
        }
    } else {
        None
    }
}

/// Frames a WebSocket session must send: none.
///
/// A mapped socket speaks whatever its vendor speaks, and FinTer cannot invent a
/// subscribe frame for a protocol it was not told about — the operator's endpoint has
/// to start streaming on connect, or the feed is declared `rest`.
pub(crate) fn subscription_frames() -> Vec<Value> {
    Vec::new()
}

/// The first row a body holds, after `envelope` and `rows`.
///
/// A ticker body is the object itself, a one-element array, or an object nested in the
/// feed's envelope; all three describe the same ticker. The envelope is applied when
/// the body carries it and skipped when it does not — a vendor whose ticker endpoint
/// answers bare while its other endpoints answer enveloped is common enough that a
/// strict reading would leave the price pane empty.
fn first_row<'a>(mapping: &Mapping, body: &'a Value) -> Option<&'a Value> {
    match mapping.rows(body).unwrap_or(body) {
        Value::Array(items) => items.first(),
        other => Some(other),
    }
}

/// Rows as candles.
fn candles(mapping: &Mapping, body: &Value) -> Vec<OhlcvCandle> {
    let some_rows = |value: &Value| -> Vec<Value> {
        match value {
            Value::Array(items) => capped(items, MAX_CANDLES_PER_FRAME).to_vec(),
            other => vec![other.clone()],
        }
    };
    let rows = mapping.rows(body).map(some_rows).unwrap_or_default();
    let mut candles: Vec<OhlcvCandle> = rows
        .iter()
        .filter_map(|row| {
            let timestamp = at(row, Mapping::path(&mapping.timestamp, "t"))
                .or_else(|| at(row, "timestamp"))
                .and_then(units::timestamp_ms)?;
            sanitize::candle(OhlcvCandle {
                timestamp,
                open: units::number(at(row, Mapping::path(&mapping.open, "o"))?)?,
                high: units::number(at(row, Mapping::path(&mapping.high, "h"))?)?,
                low: units::number(at(row, Mapping::path(&mapping.low, "l"))?)?,
                close: units::number(at(row, Mapping::path(&mapping.close, "c"))?)?,
                volume: units::number(at(row, Mapping::path(&mapping.volume, "v"))?).unwrap_or(0.0),
            })
        })
        .collect();
    candles.sort_by_key(|candle| candle.timestamp);
    candles
}

/// Rows or a single object as trade ticks.
fn ticks(mapping: &Mapping, body: &Value, ctx: &DecodeCtx<'_>) -> Vec<MarketEvent> {
    let rows: Vec<Value> = match mapping.rows(body) {
        Some(Value::Array(items)) => capped(items, MAX_TICKS_PER_FRAME).to_vec(),
        Some(other) => vec![other.clone()],
        None => Vec::new(),
    };
    rows.iter()
        .filter_map(|row| tick(mapping, row, ctx, true))
        .map(MarketEvent::Trade)
        .collect()
}

/// One row as a tick; `as_trade` decides whether an amount is required.
///
/// A ticker is not a fill: it keeps the more permissive rule (a price, no size), which
/// is what [`sanitize::tick`] enforces, while a trade must have moved size.
fn tick(
    mapping: &Mapping,
    row: &Value,
    ctx: &DecodeCtx<'_>,
    as_trade: bool,
) -> Option<UnifiedTick> {
    let price = units::number(at(row, Mapping::path(&mapping.price, "price"))?)?;
    let amount =
        units::number(at(row, Mapping::path(&mapping.amount, "amount")).unwrap_or(&Value::Null))
            .unwrap_or(0.0);
    if as_trade && amount <= 0.0 {
        return None;
    }
    let timestamp_ms = at(row, Mapping::path(&mapping.timestamp, "timestamp"))
        .or_else(|| at(row, "t"))
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    let side = at(row, Mapping::path(&mapping.side, "side"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut tick = UnifiedTick::new(
        ctx.exchange,
        ctx.symbol,
        price,
        amount,
        units::side(side.as_deref()),
        timestamp_ms,
    );
    tick.trade_id = at(row, Mapping::path(&mapping.trade_id, "trade_id"))
        .and_then(|value| match value {
            Value::String(id) => Some(id.trim().to_string()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .filter(|id| !id.is_empty());
    if as_trade {
        sanitize::trade(tick)
    } else {
        sanitize::tick(tick)
    }
}

/// Two level arrays as a book.
fn book(mapping: &Mapping, body: &Value, ctx: &DecodeCtx<'_>) -> Option<OrderBook> {
    let root = match mapping.envelope.as_deref().map(str::trim) {
        Some(envelope) if !envelope.is_empty() => at(body, envelope).unwrap_or(body),
        _ => body,
    };
    let bids = levels(mapping, at(root, Mapping::path(&mapping.bids, "bids")));
    let asks = levels(mapping, at(root, Mapping::path(&mapping.asks, "asks")));
    let timestamp_ms = at(root, Mapping::path(&mapping.timestamp, "timestamp"))
        .and_then(units::timestamp_ms)
        .unwrap_or(ctx.now_ms);
    sanitize::book(ctx.exchange, ctx.symbol, bids, asks, timestamp_ms, None)
}

/// Levels from one side: `[price, quantity]` pairs, or objects when a level path is
/// configured.
fn levels(mapping: &Mapping, rows: Option<&Value>) -> Vec<PriceLevel> {
    let Some(Value::Array(rows)) = rows else {
        return Vec::new();
    };
    let price_path = Mapping::path(&mapping.level_price, "price");
    let quantity_path = Mapping::path(&mapping.level_quantity, "quantity");
    capped(rows, sanitize::MAX_LEVELS_PER_SIDE)
        .iter()
        .filter_map(|row| match row {
            Value::Array(pair) => {
                let price = units::number(at(row, "0").or_else(|| pair.first())?)?;
                let quantity = units::number(at(row, "1").or_else(|| pair.get(1))?)?;
                sanitize::level(price, quantity, false)
            }
            Value::Object(_) => {
                let price = units::number(at(row, price_path)?)?;
                let quantity = units::number(
                    at(row, quantity_path)
                        .or_else(|| at(row, "quantity"))
                        .or_else(|| at(row, "amount"))?,
                )?;
                sanitize::level(price, quantity, false)
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::products::MarketType;
    use crate::data::tick::TradeSide;

    fn mapping(json: &str) -> Mapping {
        serde_json::from_str(json).expect("mapping")
    }

    fn ctx(mapping: &Mapping) -> DecodeCtx<'_> {
        DecodeCtx {
            exchange: "vendor-x",
            symbol: "BTC/USDT",
            product: MarketType::Spot,
            timeframe: "1h",
            now_ms: 1_796_739_000_000,
            mapping: Some(mapping),
            vendor_symbol: "BTC-USDT",
            apikey: None,
            dataset: None,
            limit: 0,
        }
    }

    #[test]
    fn paths_are_dot_separated_with_indices() {
        let body = serde_json::json!({"data": {"items": [{"p": 1.0}, {"p": 2.0}]}});
        assert_eq!(at(&body, "data.items.1.p"), Some(&serde_json::json!(2.0)));
        assert_eq!(at(&body, "data.items.9.p"), None);
        assert_eq!(at(&body, "missing"), None);
        assert_eq!(at(&body, ""), Some(&body));
    }

    #[test]
    fn a_minimal_mapping_decodes_the_conventional_keys() {
        let mapping = mapping(r#"{"rows":"data"}"#);
        let body = serde_json::json!({
            "data": [
                {"t": 1_796_739_000_000i64, "o": 100.0, "h": 110.0, "l": 90.0, "c": 105.0, "v": 12.5},
                {"t": 1_796_738_940_000i64, "o": 99.0, "h": 101.0, "l": 98.0, "c": 100.0, "v": 3.0}
            ]
        });
        let events = decode(FeedChannel::Ohlcv, &body, &ctx(&mapping)).expect("candles");
        match events.as_slice() {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles.len(), 2);
                assert_eq!(candles[0].timestamp, 1_796_738_940_000);
                assert_eq!(candles[1].close, 105.0);
            }
            other => panic!("expected candles, got {other:?}"),
        }
    }

    #[test]
    fn mapped_paths_rename_every_field() {
        let mapping = mapping(
            r#"{"envelope":"result","rows":"bars","timestamp":"time","open":"open",
                "high":"high","low":"low","close":"close","volume":"vol"}"#,
        );
        let body = serde_json::json!({
            "result": {"bars": [
                {"time": "2026-12-08T13:30:00Z", "open": "100.0", "high": "110.0",
                 "low": "90.0", "close": "105.0", "vol": "12.5"}
            ]}
        });
        let events = decode(FeedChannel::Ohlcv, &body, &ctx(&mapping)).expect("candles");
        match events.as_slice() {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles[0].timestamp, 1_796_736_600_000);
                assert_eq!(candles[0].volume, 12.5);
            }
            other => panic!("expected candles, got {other:?}"),
        }
    }

    #[test]
    fn tick_and_book_shapes_are_mapped_too() {
        let tick_mapping = mapping(
            r#"{"rows":"data","price":"last","amount":"size","side":"dir",
                "timestamp":"time","trade_id":"seq"}"#,
        );
        let body = serde_json::json!({
            "data": [{"last": "47000.5", "size": "0.25", "dir": "buy",
                      "time": 1_796_739_000_000i64, "seq": 77}]
        });
        match decode(FeedChannel::Trades, &body, &ctx(&tick_mapping))
            .expect("trades")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => {
                assert_eq!(tick.price, 47_000.5);
                assert_eq!(tick.amount, 0.25);
                assert_eq!(tick.side, TradeSide::Buy);
                assert_eq!(tick.trade_id.as_deref(), Some("77"));
            }
            other => panic!("expected a trade, got {other:?}"),
        }

        let book_mapping =
            mapping(r#"{"bids":"buy","asks":"sell","level_price":"p","level_quantity":"q"}"#);
        let body = serde_json::json!({
            "buy": [{"p": 100.0, "q": 1.0}, {"p": 99.0, "q": 2.0}],
            "sell": [{"p": 101.0, "q": 1.0}]
        });
        match decode(FeedChannel::Orderbook, &body, &ctx(&book_mapping))
            .expect("book")
            .as_slice()
        {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.best_bid(), Some(100.0));
                assert_eq!(book.best_ask(), Some(101.0));
                assert_eq!(book.bids.len(), 2);
            }
            other => panic!("expected a book, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_mapping_is_an_error_not_a_guess() {
        let empty = Mapping::default();
        let without = DecodeCtx {
            mapping: None,
            ..ctx(&empty)
        };
        let Err(error) = decode(FeedChannel::Ohlcv, &serde_json::json!([]), &without) else {
            panic!("a mapped feed without a mapping cannot decode");
        };
        assert_eq!(error, DecodeError::MappingRequired);
    }

    #[test]
    fn an_empty_mapping_is_empty_and_a_full_one_is_not() {
        assert!(Mapping::default().is_empty());
        assert!(!mapping(r#"{"rows":"data"}"#).is_empty());
        // Unknown keys are tolerated: a newer build's mapping still loads.
        let forward = mapping(r#"{"rows":"data","something_new":"x"}"#);
        assert_eq!(forward.rows.as_deref(), Some("data"));
    }

    #[test]
    fn mapped_websockets_have_no_subscribe_frame() {
        assert!(subscription_frames().is_empty());
    }

    #[test]
    fn a_mapped_socket_frame_finds_its_channel() {
        let mapping = mapping(r#"{"rows":"data"}"#);
        let context = ctx(&mapping);
        let bar = serde_json::json!({"data": [{"t": 1_796_739_000_000i64, "o": 1.0,
            "h": 2.0, "l": 0.5, "c": 1.5, "v": 1.0}]});
        assert_eq!(
            decode_frame(&bar, &context).expect("candles")[0].channel(),
            FeedChannel::Ohlcv
        );
        let tick = serde_json::json!({"data": [{"price": "1.5", "amount": "1"}]});
        assert_eq!(
            decode_frame(&tick, &context).expect("trades")[0].channel(),
            FeedChannel::Trades
        );
        let book = serde_json::json!({"bids": [[1.0, 1.0]], "asks": [[2.0, 1.0]]});
        assert_eq!(
            decode_frame(&book, &context).expect("book")[0].channel(),
            FeedChannel::Orderbook
        );
        assert!(decode_frame(&serde_json::json!({"nope": 1}), &context).is_err());
    }

    #[test]
    fn a_price_without_an_amount_is_a_ticker_not_a_sizeless_trade() {
        let mapping = mapping(r#"{"rows":"data"}"#);
        let context = ctx(&mapping);
        // A ticker row carries a price and no size; reading it as a fill would drop
        // it (a trade needs a size) and leave the pane blank.
        let ticker = serde_json::json!({"data": [{"price": "47000.5", "t": 1_796_739_000_000i64}]});
        match decode_frame(&ticker, &context).expect("ticker").as_slice() {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_000.5);
                assert_eq!(tick.amount, 0.0, "a ticker is not a fill");
            }
            other => panic!("expected a ticker, got {other:?}"),
        }
        // The same row with an amount is a fill.
        let fill = serde_json::json!({"data": [{"price": "47000.5", "amount": "0.25"}]});
        assert_eq!(
            decode_frame(&fill, &context).expect("trade")[0].channel(),
            FeedChannel::Trades
        );
    }

    #[test]
    fn an_enveloped_ticker_is_read_through_the_envelope() {
        // The ticker channel must apply `envelope`/`rows` like every other channel
        // does, or an enveloped vendor answers with nothing at all.
        let envelope_mapping = mapping(r#"{"envelope":"result","price":"last","amount":"size"}"#);
        let body = serde_json::json!({
            "result": {"last": "47000.5", "size": "0.0", "high": "47200.0", "low": "46100.0"}
        });
        match decode(FeedChannel::Ticker, &body, &ctx(&envelope_mapping))
            .expect("tick")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_000.5);
                // A mapping has no 24-hour paths, so the statistics stay absent rather
                // than being read from the wrong field.
                assert_eq!(tick.high_24h, None);
            }
            other => panic!("expected a tick, got {other:?}"),
        }
        // A vendor whose ticker endpoint answers bare while the mapping declares an
        // envelope: the price pane must not go empty because of it.
        let bare = serde_json::json!({"last": 47000.5, "ts": 1_796_739_000_000i64});
        match decode(FeedChannel::Ticker, &bare, &ctx(&envelope_mapping))
            .expect("tick")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => assert_eq!(tick.price, 47_000.5),
            other => panic!("expected a tick, got {other:?}"),
        }
        // A one-object `rows` body is the same ticker, and so is an array of them.
        let rows_mapping = mapping(r#"{"envelope":"result","rows":"tick","price":"last"}"#);
        for body in [
            serde_json::json!({"result": {"tick": {"last": 47000.5}}}),
            serde_json::json!({"result": {"tick": [{"last": 47000.5}]}}),
        ] {
            match decode(FeedChannel::Ticker, &body, &ctx(&rows_mapping))
                .expect("tick")
                .as_slice()
            {
                [MarketEvent::Ticker(tick)] => assert_eq!(tick.price, 47_000.5),
                other => panic!("expected a tick, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_blank_path_falls_back_to_the_conventional_key() {
        // The mapping is hand-written JSON: a key present but empty is "not set", not
        // a path to nowhere. `at(row, "")` is the row itself, so a blank path used to
        // make every candle unreadable.
        let blank =
            mapping(r#"{"rows":"data","open":"","high":" ","low":null,"close":"","volume":"v"}"#);
        let body = serde_json::json!({
            "data": [{"t": 1_796_739_000_000i64, "o": 100.0, "h": 110.0, "l": 90.0,
                      "c": 105.0, "v": 12.5}]
        });
        match decode(FeedChannel::Ohlcv, &body, &ctx(&blank))
            .expect("candles")
            .as_slice()
        {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles[0].close, 105.0);
                assert_eq!(candles[0].volume, 12.5);
            }
            other => panic!("expected candles, got {other:?}"),
        }
        // The level paths default the same way for object-shaped levels.
        let book_mapping =
            mapping(r#"{"bids":"buy","asks":"sell","level_price":" ","level_quantity":""}"#);
        let book_body = serde_json::json!({
            "buy": [{"price": 100.0, "quantity": 1.0}],
            "sell": [{"price": 101.0, "quantity": 2.0}]
        });
        match decode(FeedChannel::Orderbook, &book_body, &ctx(&book_mapping))
            .expect("book")
            .as_slice()
        {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.best_bid(), Some(100.0));
                assert_eq!(book.best_ask(), Some(101.0));
            }
            other => panic!("expected a book, got {other:?}"),
        }
    }
}
