//! The ccxt shape, in both of its dresses.
//!
//! ccxt is the vocabulary the venue pollers already speak, so it is also the
//! cheapest format for a *custom* feed to emit: a thin proxy in front of any ccxt
//! exchange can forward `fetch_ohlcv`, `fetch_order_book`, `fetch_ticker` and
//! `fetch_trades` bodies verbatim.
//!
//! Two entry points share one translator:
//!
//! - the **struct** mappers ([`candle_from_row`], [`book_from`], [`ticker`],
//!   [`trade`]) turn a typed `ccxt` value into FinTer's canonical types, and are what
//!   [`crate::data::local_market`] and [`crate::data::pro_stream`] call — so the
//!   REST poller, the socket provider and a JSON feed cannot drift apart;
//! - [`decode`] reads the *unified JSON* forms (rows of arrays, `{bids, asks}`,
//!   ticker objects, trade objects) into the same types.
//!
//! ccxt unified symbols (`BTC/USDT`, `BTC/USDT:USDT`) are ordinary FinTer symbols,
//! so no symbol translation happens here.

use ccxt::types::{OHLCV, OrderBook as CcxtOrderBook, Ticker, Trade};
use serde_json::Value;

use crate::data::feed_sources::FeedChannel;
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::{OrderBook, PriceLevel};
use crate::data::tick::{TradeSide, UnifiedTick};

use super::sanitize::{self, MAX_CANDLES_PER_FRAME, MAX_TICKS_PER_FRAME, capped};
use super::units;
use super::{DecodeCtx, DecodeError, MarketEvent};

// ---------------------------------------------------------------------------
// Typed ccxt values
// ---------------------------------------------------------------------------

/// One ccxt OHLCV row as a candle.
///
/// Rows with a non-positive timestamp or a non-finite/non-positive price are
/// dropped: venues do emit zeroed rows for illiquid windows, and one NaN high
/// poisons every indicator downstream.
pub fn candle_from_row(row: &OHLCV) -> Option<OhlcvCandle> {
    sanitize::candle(OhlcvCandle {
        timestamp: row[0] as i64,
        open: row[1],
        high: row[2],
        low: row[3],
        close: row[4],
        volume: row[5],
    })
}

/// One ccxt book side as FinTer levels, best-first.
fn side_levels(rows: &[[f64; 2]], descending: bool) -> Vec<PriceLevel> {
    let mut levels: Vec<PriceLevel> = rows
        .iter()
        .filter_map(|[price, quantity]| sanitize::level(*price, *quantity, false))
        .collect();
    // ccxt does not promise side order on every adapter, and the panel's depth bars
    // assume best-first, so sort here rather than trusting the venue.
    sanitize::sort_side(&mut levels, descending);
    levels.truncate(sanitize::MAX_LEVELS_PER_SIDE);
    levels
}

/// A ccxt book snapshot as FinTer's [`OrderBook`].
///
/// Always returns a book, empty sides included: the depth pane draws its own empty
/// state, and a dropped snapshot would leave the previous one on screen.
pub fn book_from(book: &CcxtOrderBook, exchange: &str, symbol: &str) -> OrderBook {
    let timestamp_ms = book
        .timestamp
        .map(units::to_millis)
        .filter(|timestamp| *timestamp > 0)
        .map(|timestamp| units::sane_timestamp(timestamp, units::now_ms()))
        .unwrap_or_else(units::now_ms);
    let mut mapped = OrderBook::new(
        exchange,
        symbol,
        side_levels(&book.bids, true),
        side_levels(&book.asks, false),
        timestamp_ms,
    );
    // FinTer's nonce is unsigned; a negative venue sequence is not a gap marker we
    // can use, so drop it instead of wrapping.
    mapped.nonce = book.nonce.and_then(|nonce| u64::try_from(nonce).ok());
    mapped
}

/// A ccxt ticker as a [`UnifiedTick`] carrying 24-hour statistics.
///
/// `amount` is zero and the side is [`TradeSide::Unknown`] on purpose: a ticker is
/// not a fill, and the tape must never count a snapshot as a trade.
pub fn ticker(exchange: &str, symbol: &str, ticker: &Ticker) -> Option<UnifiedTick> {
    ticker_at(exchange, symbol, ticker, units::now_ms())
}

/// [`ticker`] with an explicit clock, so a decoder and a test agree on "now".
fn ticker_at(exchange: &str, symbol: &str, ticker: &Ticker, now_ms: i64) -> Option<UnifiedTick> {
    let price = ticker
        .last
        .or(ticker.close)
        .filter(|price| price.is_finite() && *price > 0.0)?;
    let timestamp_ms = ticker
        .timestamp
        .map(units::to_millis)
        .filter(|timestamp| *timestamp > 0)
        .map(|raw| units::sane_timestamp(raw, now_ms))
        .unwrap_or(now_ms);
    let open_24h = ticker
        .open
        .filter(|value| value.is_finite() && *value > 0.0);
    let mut tick = UnifiedTick::new(
        exchange,
        symbol,
        price,
        0.0,
        TradeSide::Unknown,
        timestamp_ms,
    );
    tick.change_24h_percent = ticker
        .percentage
        .filter(|value| value.is_finite())
        .or_else(|| {
            let open = open_24h?;
            Some(((price - open) / open) * 100.0)
        });
    tick.quote_volume_24h = ticker.quote_volume.filter(|value| value.is_finite());
    tick.open_24h = open_24h;
    tick.high_24h = ticker.high.filter(|value| value.is_finite());
    tick.low_24h = ticker.low.filter(|value| value.is_finite());
    Some(tick)
}

/// One ccxt trade as a tape [`UnifiedTick`].
///
/// `trade_id` is carried through because it is the only reliable way to keep a
/// polling tape from printing the same fill twice.
pub fn trade(exchange: &str, symbol: &str, trade: &Trade) -> Option<UnifiedTick> {
    trade_at(exchange, symbol, trade, units::now_ms())
}

/// [`trade`] with an explicit clock.
fn trade_at(exchange: &str, symbol: &str, trade: &Trade, now_ms: i64) -> Option<UnifiedTick> {
    let price = trade
        .price
        .filter(|price| price.is_finite() && *price > 0.0)?;
    let amount = trade
        .amount
        .filter(|amount| amount.is_finite() && *amount > 0.0)?;
    let timestamp_ms = trade
        .timestamp
        .map(units::to_millis)
        .filter(|timestamp| *timestamp > 0)
        .map(|raw| units::sane_timestamp(raw, now_ms))
        .unwrap_or(now_ms);
    let mut tick = UnifiedTick::new(
        exchange,
        symbol,
        price,
        amount,
        units::side(trade.side.as_deref()),
        timestamp_ms,
    );
    tick.trade_id = trade.id.clone().filter(|id| !id.trim().is_empty());
    Some(tick)
}

// ---------------------------------------------------------------------------
// ccxt unified JSON
// ---------------------------------------------------------------------------

/// Decode one ccxt JSON body for `channel`.
///
/// Accepts the unified REST shapes: rows of `[timestamp, o, h, l, c, v]`, a
/// `{bids, asks}` object, a ticker object and trade objects. Numbers may be strings
/// (a proxy that re-serialises floats does that), and identities are filled from the
/// decode context when a body omits them.
pub(crate) fn decode(
    channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let events = match channel {
        FeedChannel::Ohlcv => {
            let candles = candles(body);
            if candles.is_empty() {
                Vec::new()
            } else {
                vec![MarketEvent::Candles(candles)]
            }
        }
        FeedChannel::Orderbook => book(body, ctx)
            .map(|book| vec![MarketEvent::Book(book)])
            .unwrap_or_default(),
        FeedChannel::Ticker => ticker_body(body, ctx)
            .map(|tick| vec![MarketEvent::Ticker(tick)])
            .unwrap_or_default(),
        FeedChannel::Trades => trades(body, ctx)
            .into_iter()
            .map(MarketEvent::Trade)
            .collect(),
    };
    if events.is_empty() {
        return Err(DecodeError::NoUsableData {
            format: "ccxt",
            channel: channel.as_str(),
        });
    }
    Ok(events)
}

/// Decode one socket frame, reading the channel out of its shape.
///
/// ccxt has no subscribe protocol: a proxy that forwards venue messages sends bare
/// payloads, and the shape is what identifies them (rows of rows are candles, a
/// `{bids, asks}` object is a book, `price`+`amount` is a fill, `last`/`close` is a
/// ticker).
pub(crate) fn decode_frame(
    frame: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let channel = infer_ws_channel(frame).ok_or_else(|| DecodeError::UnexpectedShape {
        format: "ccxt",
        detail: "frame shape names no channel".to_string(),
    })?;
    decode(channel, frame, ctx)
}

/// The channel a bare ccxt payload belongs to.
fn infer_ws_channel(frame: &Value) -> Option<FeedChannel> {
    let object = match frame {
        Value::Array(items) => {
            let first = items.first()?;
            if first.is_array() {
                return Some(FeedChannel::Ohlcv);
            }
            if first.get("price").is_some() && first.get("amount").is_some() {
                return Some(FeedChannel::Trades);
            }
            first.as_object()?
        }
        other => other.as_object()?,
    };
    if object.contains_key("bids") || object.contains_key("asks") {
        Some(FeedChannel::Orderbook)
    } else if object.contains_key("last") || object.contains_key("close") {
        Some(FeedChannel::Ticker)
    } else if object.contains_key("price") && object.contains_key("amount") {
        Some(FeedChannel::Trades)
    } else {
        None
    }
}

/// Rows of `[ts, o, h, l, c, v]`, or objects carrying the same keys.
fn candles(body: &Value) -> Vec<OhlcvCandle> {
    let items: Vec<&Value> = match body {
        // Rows are arrays of scalars (`[ts, o, h, l, c, v]`) or objects with the same
        // fields; a single row is one candle. A list of rows is what `fetch_ohlcv`
        // returns, so the array-of-arrays case has to be read as a list.
        Value::Array(rows)
            if rows
                .first()
                .is_some_and(|row| row.is_object() || row.is_array()) =>
        {
            capped(rows, MAX_CANDLES_PER_FRAME).iter().collect()
        }
        Value::Array(_) => vec![body],
        object => vec![object],
    };
    let mut candles: Vec<OhlcvCandle> = items.iter().filter_map(|row| candle(row)).collect();
    candles.sort_by_key(|candle| candle.timestamp);
    candles
}

/// One row: an OHLCV array or an object with the same fields.
fn candle(row: &Value) -> Option<OhlcvCandle> {
    match row {
        Value::Array(values) => {
            if values.len() < 6 {
                return None;
            }
            let timestamp = units::timestamp_ms(values.first()?)?;
            sanitize::candle(OhlcvCandle {
                timestamp,
                open: units::number(values.get(1)?)?,
                high: units::number(values.get(2)?)?,
                low: units::number(values.get(3)?)?,
                close: units::number(values.get(4)?)?,
                volume: units::number(values.get(5)?)?,
            })
        }
        Value::Object(_) => {
            let timestamp = row
                .get("timestamp")
                .or_else(|| row.get("t"))
                .and_then(units::timestamp_ms)?;
            sanitize::candle(OhlcvCandle {
                timestamp,
                open: units::number_at(row, "open")?,
                high: units::number_at(row, "high")?,
                low: units::number_at(row, "low")?,
                close: units::number_at(row, "close")?,
                volume: units::number_at(row, "volume")?,
            })
        }
        _ => None,
    }
}

/// A `{bids, asks}` object; levels are `[price, amount]` pairs or `{price, amount}`.
fn book(body: &Value, ctx: &DecodeCtx<'_>) -> Option<OrderBook> {
    let object = body.as_object()?;
    if !object.contains_key("bids") && !object.contains_key("asks") {
        return None;
    }
    let bids = levels(object.get("bids"));
    let asks = levels(object.get("asks"));
    let timestamp_ms = object
        .get("timestamp")
        .or_else(|| object.get("timestamp_ms"))
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    let nonce = object
        .get("nonce")
        .or_else(|| object.get("seq"))
        .and_then(Value::as_u64);
    sanitize::book(ctx.exchange, ctx.symbol, bids, asks, timestamp_ms, nonce)
}

fn levels(rows: Option<&Value>) -> Vec<PriceLevel> {
    let Some(rows) = rows.and_then(Value::as_array) else {
        return Vec::new();
    };
    capped(rows, sanitize::MAX_LEVELS_PER_SIDE)
        .iter()
        .filter_map(|row| match row {
            Value::Array(pair) => {
                let price = units::number(pair.first()?)?;
                let quantity = units::number(pair.get(1)?)?;
                sanitize::level(price, quantity, false)
            }
            Value::Object(_) => {
                let price = units::number_at(row, "price")?;
                let quantity = units::number_at(row, "amount")
                    .or_else(|| units::number_at(row, "quantity"))?;
                sanitize::level(price, quantity, false)
            }
            _ => None,
        })
        .collect()
}

/// A ticker object: `last`/`close` for the price, the 24-hour fields beside it.
fn ticker_body(body: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    let objects: Vec<&Value> = match body {
        Value::Array(items) => capped(items, MAX_TICKS_PER_FRAME).iter().collect(),
        other => vec![other],
    };
    objects.into_iter().find_map(|object| {
        if !object.is_object() {
            return None;
        }
        let price = object
            .get("last")
            .and_then(units::number)
            .or_else(|| object.get("close").and_then(units::number))
            .filter(|price| *price > 0.0)?;
        let timestamp_ms = object
            .get("timestamp")
            .or_else(|| object.get("timestamp_ms"))
            .and_then(units::timestamp_ms)
            .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
            .unwrap_or(ctx.now_ms);
        let open = object
            .get("open")
            .and_then(units::number)
            .filter(|value| *value > 0.0);
        let mut tick = UnifiedTick::new(
            ctx.exchange,
            ctx.symbol,
            price,
            0.0,
            TradeSide::Unknown,
            timestamp_ms,
        );
        tick.change_24h_percent = object
            .get("percentage")
            .and_then(units::number)
            .or_else(|| {
                let open = open?;
                Some(((price - open) / open) * 100.0)
            });
        tick.quote_volume_24h = object.get("quoteVolume").and_then(units::number);
        tick.open_24h = open;
        tick.high_24h = object.get("high").and_then(units::number);
        tick.low_24h = object.get("low").and_then(units::number);
        sanitize::tick(tick)
    })
}

/// Trade objects: `{price, amount, side, timestamp, trade_id}`.
fn trades(body: &Value, ctx: &DecodeCtx<'_>) -> Vec<UnifiedTick> {
    let items: Vec<&Value> = match body {
        Value::Array(items) => capped(items, MAX_TICKS_PER_FRAME).iter().collect(),
        other => vec![other],
    };
    items
        .into_iter()
        .filter(|item| item.is_object())
        .filter_map(|item| {
            let price = units::number_at(item, "price")?;
            let amount = units::number_at(item, "amount")?;
            let timestamp_ms = item
                .get("timestamp")
                .or_else(|| item.get("timestamp_ms"))
                .and_then(units::timestamp_ms)
                .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
                .unwrap_or(ctx.now_ms);
            let mut tick = UnifiedTick::new(
                ctx.exchange,
                ctx.symbol,
                price,
                amount,
                units::side(
                    item.get("side")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("takerOrMaker").and_then(Value::as_str)),
                ),
                timestamp_ms,
            );
            tick.trade_id = item
                .get("trade_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string);
            sanitize::trade(tick)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::products::MarketType;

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

    #[test]
    fn ohlcv_rows_decode_and_sort() {
        let body = serde_json::json!([
            [1_796_739_000_000i64, "47000", 47100, 46900, 47050, "12.5"],
            [1_796_738_940_000i64, 46900, 47000, 46800, 46950, 3.0],
            [1_796_739_060_000i64, 47050, 47060, 47000, 47010, 1.0],
            // Too short, and a zeroed row the venue emitted for an illiquid window.
            [1_796_739_120_000i64, 1.0],
            [1_796_739_180_000i64, 0.0, 1.0, 1.0, 1.0, 1.0]
        ]);
        let events = decode(FeedChannel::Ohlcv, &body, &ctx()).expect("candles");
        match events.as_slice() {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles.len(), 3);
                assert_eq!(candles[0].timestamp, 1_796_738_940_000);
                assert_eq!(candles[2].timestamp, 1_796_739_060_000);
                assert_eq!(candles[2].open, 47_050.0);
                assert_eq!(candles[0].volume, 3.0);
            }
            other => panic!("expected candles, got {other:?}"),
        }
        // A single object with the same fields is one candle.
        let single = serde_json::json!({
            "timestamp": 1_796_739_000_000i64, "open": 1.0, "high": 2.0, "low": 0.5,
            "close": 1.5, "volume": 1.0
        });
        assert!(matches!(
            decode(FeedChannel::Ohlcv, &single, &ctx()).expect("one candle")[..],
            [MarketEvent::Candles(_)]
        ));
    }

    #[test]
    fn books_decode_from_pairs_and_objects() {
        let body = serde_json::json!({
            "bids": [[47000.0, 1.0], [47001.0, 2.0], [0.0, 1.0], [46999.0, -1.0]],
            "asks": [{"price": 47002.0, "amount": 1.5}],
            "timestamp": 1_796_739_000,
            "nonce": 9
        });
        let events = decode(FeedChannel::Orderbook, &body, &ctx()).expect("book");
        match events.as_slice() {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.bids.len(), 2);
                assert_eq!(book.best_bid(), Some(47_001.0));
                assert_eq!(book.best_ask(), Some(47_002.0));
                assert_eq!(book.nonce, Some(9));
                // Seconds became milliseconds.
                assert_eq!(book.timestamp_ms, 1_796_739_000_000);
                assert_eq!(book.exchange, "binance");
                assert_eq!(book.symbol, "BTC/USDT");
            }
            other => panic!("expected a book, got {other:?}"),
        }
    }

    #[test]
    fn a_ticker_object_carries_its_24_hour_statistics() {
        let body = serde_json::json!({
            "last": 47000.5, "open": 46500.0, "high": 47200.0, "low": 46100.0,
            "quoteVolume": 500000.0, "timestamp": 1_796_739_000_000i64
        });
        let events = decode(FeedChannel::Ticker, &body, &ctx()).expect("tick");
        match events.as_slice() {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_000.5);
                assert_eq!(tick.amount, 0.0, "a ticker is not a fill");
                assert_eq!(tick.side, TradeSide::Unknown);
                assert_eq!(tick.open_24h, Some(46_500.0));
                assert_eq!(tick.quote_volume_24h, Some(500_000.0));
                assert!(tick.change_24h_percent.expect("percent") > 0.0);
            }
            other => panic!("expected a ticker, got {other:?}"),
        }
    }

    #[test]
    fn trades_decode_with_ids_and_sides() {
        let body = serde_json::json!([
            {"price": 47000.0, "amount": 0.5, "side": "buy", "trade_id": "a",
             "timestamp": 1_796_739_000_000i64},
            {"price": 47001.0, "amount": 0.25, "side": "SELL", "id": "b"},
            {"price": 47002.0, "amount": 0.0, "side": "buy"},
            {"amount": 1.0}
        ]);
        let events = decode(FeedChannel::Trades, &body, &ctx()).expect("trades");
        let ticks: Vec<&UnifiedTick> = events
            .iter()
            .filter_map(|event| match event {
                MarketEvent::Trade(tick) => Some(tick),
                _ => None,
            })
            .collect();
        assert_eq!(ticks.len(), 2, "a zero size is not a fill");
        assert_eq!(ticks[0].side, TradeSide::Buy);
        assert_eq!(ticks[0].trade_id.as_deref(), Some("a"));
        assert_eq!(ticks[1].side, TradeSide::Sell);
        assert_eq!(ticks[1].trade_id.as_deref(), Some("b"));
        assert!(ticks[1].timestamp_ms > 0, "a missing stamp becomes now");
    }

    #[test]
    fn a_bare_socket_frame_finds_its_channel() {
        let cases = [
            (
                serde_json::json!([[1_796_739_000_000i64, 1.0, 2.0, 0.5, 1.5, 3.0]]),
                FeedChannel::Ohlcv,
            ),
            (
                serde_json::json!({"bids": [[1.0, 1.0]]}),
                FeedChannel::Orderbook,
            ),
            (serde_json::json!({"last": 47000.0}), FeedChannel::Ticker),
            (
                serde_json::json!([{"price": 1.0, "amount": 1.0, "side": "buy"}]),
                FeedChannel::Trades,
            ),
        ];
        for (frame, channel) in cases {
            let events = decode_frame(&frame, &ctx()).expect("decodes");
            assert_eq!(
                events[0].channel(),
                channel,
                "frame should decode as {}",
                channel.as_str()
            );
        }
        assert!(matches!(
            decode_frame(&serde_json::json!({"unrelated": 1}), &ctx()),
            Err(DecodeError::UnexpectedShape { format: "ccxt", .. })
        ));
    }

    #[test]
    fn the_documented_json_spellings_are_read() {
        // Rows may be longer than six columns, and the venue may hand them back
        // newest-first; the chart needs oldest-first either way.
        let descending = serde_json::json!([
            [
                1_796_739_060_000i64,
                47050,
                47060,
                47000,
                47010,
                1.0,
                47010.0
            ],
            [1_796_739_000_000i64, 47000, 47100, 46900, 47050, 12.5]
        ]);
        match decode(FeedChannel::Ohlcv, &descending, &ctx())
            .expect("candles")
            .as_slice()
        {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles.len(), 2);
                assert_eq!(candles[0].timestamp, 1_796_739_000_000, "oldest first");
                assert_eq!(candles[1].timestamp, 1_796_739_060_000);
            }
            other => panic!("expected candles, got {other:?}"),
        }

        // Book levels are `[price, amount]` pairs and, through a proxy that reserialises
        // floats, they arrive as strings.
        let book = serde_json::json!({
            "bids": [["47000.5", "1.0"], ["46999.0", "2"]],
            "asks": [["47001.0", "1.5"]],
            "timestamp": 1_796_739_000_000i64
        });
        match decode(FeedChannel::Orderbook, &book, &ctx())
            .expect("book")
            .as_slice()
        {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.best_bid(), Some(47_000.5));
                assert_eq!(book.bids.len(), 2);
                assert_eq!(book.best_ask(), Some(47_001.0));
            }
            other => panic!("expected a book, got {other:?}"),
        }

        // A ticker may carry `close` instead of `last`, and its statistics as strings.
        let ticker = serde_json::json!({
            "symbol": "BTC/USDT", "close": "47000.5", "percentage": "-0.5",
            "quoteVolume": "500000.0", "high": "47200.0", "low": "46100.0",
            "timestamp": 1_796_739_000_000i64
        });
        match decode(FeedChannel::Ticker, &ticker, &ctx())
            .expect("tick")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_000.5);
                assert_eq!(tick.change_24h_percent, Some(-0.5));
                assert_eq!(tick.quote_volume_24h, Some(500_000.0));
                assert_eq!(tick.amount, 0.0);
            }
            other => panic!("expected a tick, got {other:?}"),
        }
    }

    #[test]
    fn junk_is_refused_not_defaulted() {
        for body in [
            serde_json::json!({}),
            serde_json::json!(null),
            serde_json::json!("nonsense"),
            serde_json::json!([["x", 1, 2, 3, 4, 5]]),
            serde_json::json!({"bids": "nope"}),
        ] {
            assert!(
                decode(FeedChannel::Ohlcv, &body, &ctx()).is_err(),
                "unusable body must not decode: {body}"
            );
        }
        assert_eq!(
            decode(FeedChannel::Trades, &serde_json::json!([]), &ctx()).unwrap_err(),
            DecodeError::NoUsableData {
                format: "ccxt",
                channel: "trades"
            }
        );
    }

    // -- the typed mappers the pollers use --------------------------------

    #[test]
    fn a_typed_ohlcv_row_maps_to_a_candle() {
        let good =
            candle_from_row(&[1_700_000_000_000.0, 10.0, 12.0, 9.0, 11.0, 5.0]).expect("candle");
        assert_eq!(good.timestamp, 1_700_000_000_000);
        assert_eq!(good.close, 11.0);
        assert_eq!(
            candle_from_row(&[1_700_000_000.0, 1.0, 1.0, 1.0, 1.0, 0.0])
                .expect("seconds scale")
                .timestamp,
            1_700_000_000_000,
            "a venue that counts seconds is still milliseconds here"
        );
        assert_eq!(candle_from_row(&[0.0, 1.0, 1.0, 1.0, 1.0, 0.0]), None);
        assert_eq!(candle_from_row(&[1.0, f64::NAN, 1.0, 1.0, 1.0, 1.0]), None);
        assert_eq!(candle_from_row(&[1.0, 0.0, 1.0, 1.0, 1.0, 1.0]), None);
    }

    #[test]
    fn a_typed_book_is_sorted_best_first_with_its_nonce() {
        let raw = CcxtOrderBook {
            bids: vec![[100.0, 1.0], [102.0, 2.0], [101.0, 0.0]],
            asks: vec![[105.0, 1.0], [103.0, 2.0]],
            timestamp: Some(1_796_739_000_000),
            nonce: Some(7),
            ..Default::default()
        };
        let book = book_from(&raw, "binance", "BTC/USDT");
        assert_eq!(book.best_bid(), Some(102.0));
        assert_eq!(book.best_ask(), Some(103.0));
        assert_eq!(book.bids.len(), 2, "a zero size is not a level");
        assert_eq!(book.nonce, Some(7));

        let negative = CcxtOrderBook {
            nonce: Some(-1),
            ..raw
        };
        assert_eq!(book_from(&negative, "okx", "BTC/USDT").nonce, None);
    }

    #[test]
    fn a_typed_ticker_maps_its_statistics() {
        let raw = Ticker {
            last: Some(47000.5),
            open: Some(46500.0),
            high: Some(47200.0),
            low: Some(46100.0),
            percentage: Some(1.08),
            quote_volume: Some(500000.0),
            timestamp: Some(1_796_739_000_000),
            ..Default::default()
        };
        let tick = ticker("binance", "BTC/USDT", &raw).expect("ticker maps");
        assert_eq!(tick.price, 47_000.5);
        assert_eq!(tick.change_24h_percent, Some(1.08));
        assert_eq!(tick.quote_volume_24h, Some(500_000.0));
        assert_eq!(tick.timestamp_ms, 1_796_739_000_000);

        // No last price is not a ticker.
        assert!(ticker("kraken", "XBT/USD", &Ticker::default()).is_none());
        let close_only = Ticker {
            close: Some(1.5),
            percentage: Some(f64::NAN),
            ..Default::default()
        };
        let tick = ticker("kraken", "XBT/USD", &close_only).expect("close is a price");
        assert_eq!(tick.price, 1.5);
        assert_eq!(tick.change_24h_percent, None, "NaN percent is dropped");
    }

    #[test]
    fn a_typed_trade_maps_id_and_side() {
        let raw = Trade {
            id: Some("884422".to_string()),
            symbol: "BTC/USDT".to_string(),
            timestamp: Some(1_700_000_000_000),
            side: Some("sell".to_string()),
            price: Some(50_100.0),
            amount: Some(0.25),
            ..Default::default()
        };
        let tick = trade("bybit", "BTC/USDT", &raw).expect("trade maps");
        assert_eq!(tick.trade_id.as_deref(), Some("884422"));
        assert_eq!(tick.side, TradeSide::Sell);
        assert_eq!(tick.price, 50_100.0);
        assert_eq!(tick.amount, 0.25);
        assert_eq!(tick.timestamp_ms, 1_700_000_000_000);

        // A row without a price is not a fill.
        let empty = Trade {
            price: Some(0.0),
            amount: Some(1.0),
            ..Default::default()
        };
        assert!(trade("bybit", "BTC/USDT", &empty).is_none());
    }
}
