//! Databento's DBN-JSON records.
//!
//! Databento does not send "a ticker" or "a book": it sends *schema records*, one
//! row per message, with the schema fixed by the subscription. The three schemas
//! FinTer consumes are:
//!
//! - `ohlcv-1{m,s,h,d}` — `open`, `high`, `low`, `close`, `volume`;
//! - `trades` — `price`, `size`, `side` (`A` = the seller crossed, `B` = the buyer);
//! - `mbp-10` — ten levels a side, `bid_px_00`/`bid_sz_00` … `ask_px_09`.
//!
//! Two details make this different from every other format: timestamps are
//! **nanoseconds** (`ts_event`, and `pretty_ts` when a consumer asked for strings),
//! and prices/sizes are **strings** (`px`, `qty`, `pretty_px`). Both are handled by
//! [`super::units`], which is why this module has no arithmetic of its own.
//!
//! Authentication is not in the payload: the `Authorization` header the feed already
//! declares carries the API key, so nothing here touches a credential.

use serde_json::{Value, json};

use crate::data::feed_sources::FeedChannel;
use crate::data::models::OhlcvCandle;
use crate::data::tick::UnifiedTick;

use super::sanitize;
use super::units;
use super::{DecodeCtx, DecodeError, MarketEvent};

/// Levels a `mbp-10` record carries per side.
const MBP_LEVELS: usize = 10;

/// Decode one DBN-JSON record for `channel`.
///
/// The record itself says which schema it belongs to by its fields, so a socket that
/// interleaves several subscriptions decodes without a side channel. A record whose
/// shape does not match the channel that was polled is an error, not silence.
pub(crate) fn decode(
    _channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let records: Vec<&Value> = match body {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut events = Vec::new();
    for record in records {
        if !record.is_object() {
            continue;
        }
        if let Some(book) = book(record, ctx) {
            events.push(MarketEvent::Book(book));
            continue;
        }
        if let Some(candle) = candle(record) {
            events.push(MarketEvent::Candles(vec![candle]));
            continue;
        }
        if let Some(tick) = trade(record, ctx) {
            events.push(MarketEvent::Trade(tick));
        }
    }
    if events.is_empty() {
        return Err(DecodeError::NoUsableData {
            format: "databento",
            channel: _channel.as_str(),
        });
    }
    Ok(events)
}

/// Decode one live record, reading the schema out of its shape.
///
/// A Databento socket interleaves whatever was subscribed, and the DBN-JSON record
/// says which schema it is by its fields: `bid_px_00` is `mbp-*`, `open`/`close` is
/// an OHLCV bar, and a price with a size is a trade.
pub(crate) fn decode_frame(
    frame: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let channel = if frame.get("bid_px_00").is_some() || frame.get("ask_px_00").is_some() {
        FeedChannel::Orderbook
    } else if frame.get("open").is_some() && frame.get("close").is_some() {
        FeedChannel::Ohlcv
    } else if frame.get("price").is_some() || frame.get("px").is_some() {
        FeedChannel::Trades
    } else {
        return Err(DecodeError::UnexpectedShape {
            format: "databento",
            detail: "record shape names no schema".to_string(),
        });
    };
    decode(channel, frame, ctx)
}

/// Frames a WebSocket session must send for `channel`.
///
/// One subscribe message per channel names the schema, the symbol and the dataset.
/// Databento authenticates with the HTTP header the feed declares, so there is no
/// in-band handshake to send first.
pub(crate) fn subscription_frames(channel: FeedChannel, ctx: &DecodeCtx<'_>) -> Vec<Value> {
    let mut frame = json!({
        "type": "subscribe",
        "schema": schema_for(channel, ctx.timeframe),
        "stype_in": "raw_symbol",
        "symbols": [ctx.vendor_symbol],
    });
    if let Some(dataset) = ctx.dataset.filter(|dataset| !dataset.trim().is_empty())
        && let Some(object) = frame.as_object_mut()
    {
        object.insert("dataset".to_string(), Value::String(dataset.to_string()));
    }
    vec![frame]
}

/// The Databento schema that answers one channel.
///
/// Ticks and trades share `trades`: Databento has no "ticker" schema, and the last
/// trade is the price a pane shows. Depth is always `mbp-10`, the widest book the
/// format offers at ten levels a side.
pub(crate) fn schema_for(channel: FeedChannel, timeframe: &str) -> String {
    match channel {
        FeedChannel::Ticker | FeedChannel::Trades => "trades".to_string(),
        FeedChannel::Orderbook => "mbp-10".to_string(),
        FeedChannel::Ohlcv => ohlcv_schema(timeframe),
    }
}

/// `1m` → `ohlcv-1m`, `5m` → `ohlcv-5m`, `1h` → `ohlcv-1h`, `1d` → `ohlcv-1d`.
///
/// Databento publishes one, five and thirty minute bars plus hours and days; a
/// timeframe it cannot carry falls back to the minute bar rather than failing the
/// subscription, because a chart at the wrong resolution is better than no chart.
fn ohlcv_schema(timeframe: &str) -> String {
    let parsed = parse_timeframe(timeframe);
    match parsed {
        Some((count @ (1 | 5 | 30), "m")) => format!("ohlcv-{count}m"),
        Some((1, "h")) => "ohlcv-1h".to_string(),
        Some((1, "d")) => "ohlcv-1d".to_string(),
        _ => "ohlcv-1m".to_string(),
    }
}

/// Split `5m` into `(5, "m")`.
fn parse_timeframe(timeframe: &str) -> Option<(u32, &str)> {
    let split = timeframe.find(|c: char| c.is_alphabetic())?;
    let (count, unit) = timeframe.split_at(split);
    Some((count.parse().ok()?, unit))
}

/// A `mbp-10` record as ten levels a side.
fn book(record: &Value, ctx: &DecodeCtx<'_>) -> Option<crate::data::orderbook::OrderBook> {
    if record.get("bid_px_00").is_none() && record.get("ask_px_00").is_none() {
        return None;
    }
    let mut bids = Vec::with_capacity(MBP_LEVELS);
    let mut asks = Vec::with_capacity(MBP_LEVELS);
    for index in 0..MBP_LEVELS {
        let bid_price = units::number_at(record, &format!("bid_px_{index:02}"));
        let bid_size = units::number_at(record, &format!("bid_sz_{index:02}"));
        if let (Some(price), Some(size)) = (bid_price, bid_size)
            && let Some(level) = sanitize::level(price, size, false)
        {
            bids.push(level);
        }
        let ask_price = units::number_at(record, &format!("ask_px_{index:02}"));
        let ask_size = units::number_at(record, &format!("ask_sz_{index:02}"));
        if let (Some(price), Some(size)) = (ask_price, ask_size)
            && let Some(level) = sanitize::level(price, size, false)
        {
            asks.push(level);
        }
    }
    let timestamp_ms = record
        .get("ts_event")
        .or_else(|| record.get("pretty_ts"))
        .and_then(units::timestamp_ms)
        .unwrap_or(ctx.now_ms);
    let nonce = record.get("sequence").and_then(Value::as_u64);
    sanitize::book(ctx.exchange, ctx.symbol, bids, asks, timestamp_ms, nonce)
}

/// An `ohlcv-*` record as one candle.
fn candle(record: &Value) -> Option<OhlcvCandle> {
    let open = units::number_at(record, "open")?;
    let high = units::number_at(record, "high")?;
    let low = units::number_at(record, "low")?;
    let close = units::number_at(record, "close")?;
    let volume = units::number_at(record, "volume").unwrap_or(0.0);
    let timestamp = record
        .get("ts_event")
        .or_else(|| record.get("pretty_ts"))
        .and_then(units::timestamp_ms)?;
    sanitize::candle(OhlcvCandle {
        timestamp,
        open,
        high,
        low,
        close,
        volume,
    })
}

/// A `trades` record as a tape tick.
///
/// `px`/`qty` are the DBN field names and `price`/`size` are what the JSON encoder
/// emits; both are read, and both may be strings.
fn trade(record: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    let price = units::number_at(record, "price").or_else(|| units::number_at(record, "px"))?;
    let amount = units::number_at(record, "size").or_else(|| units::number_at(record, "qty"))?;
    let timestamp_ms = record
        .get("ts_event")
        .or_else(|| record.get("pretty_ts"))
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    let mut tick = UnifiedTick::new(
        ctx.exchange,
        ctx.symbol,
        price,
        amount,
        units::side(units::text_at(record, "side")),
        timestamp_ms,
    );
    // A trade id is optional in DBN; the sequence number is the stable alternative.
    tick.trade_id = record
        .get("sequence")
        .and_then(Value::as_u64)
        .map(|sequence| sequence.to_string());
    sanitize::trade(tick)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::products::MarketType;
    use crate::data::tick::TradeSide;

    fn ctx() -> DecodeCtx<'static> {
        DecodeCtx {
            exchange: "databento",
            symbol: "BTC/USDT",
            product: MarketType::Spot,
            timeframe: "1m",
            now_ms: 1_796_739_000_000,
            mapping: None,
            vendor_symbol: "BTC.FUT",
            apikey: None,
            dataset: Some("GLBX.MDP3"),
            limit: 0,
        }
    }

    #[test]
    fn nanosecond_timestamps_become_milliseconds() {
        let record = serde_json::json!({
            "ts_event": "1796739000000000000",
            "open": "47000.0", "high": "47100.0", "low": "46900.0", "close": "47050.0",
            "volume": "12.5"
        });
        let events = decode(FeedChannel::Ohlcv, &record, &ctx()).expect("candle");
        match events.as_slice() {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles[0].timestamp, 1_796_739_000_000);
                assert_eq!(candles[0].close, 47_050.0);
                assert_eq!(candles[0].volume, 12.5);
            }
            other => panic!("expected a candle, got {other:?}"),
        }
    }

    #[test]
    fn trades_carry_the_aggressor_side() {
        let buy = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "47000.5", "qty": "0.25",
            "side": "B", "sequence": 42
        });
        match decode(FeedChannel::Trades, &buy, &ctx())
            .expect("trade")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => {
                assert_eq!(tick.side, TradeSide::Buy);
                assert_eq!(tick.price, 47_000.5);
                assert_eq!(tick.amount, 0.25);
                assert_eq!(tick.trade_id.as_deref(), Some("42"));
            }
            other => panic!("expected a trade, got {other:?}"),
        }
        // `A` is the *ask* side: the seller crossed.
        let sell = serde_json::json!({
            "ts_event": "1796739000000000000", "price": "47000.0", "size": "1.0", "side": "A"
        });
        match decode(FeedChannel::Trades, &sell, &ctx())
            .expect("trade")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => assert_eq!(tick.side, TradeSide::Sell),
            other => panic!("expected a trade, got {other:?}"),
        }
    }

    #[test]
    fn mbp_10_records_become_a_ten_level_book() {
        let mut record = serde_json::json!({
            "ts_event": "1796739000000000000", "sequence": 7
        });
        for index in 0..MBP_LEVELS {
            record[format!("bid_px_{index:02}")] = json!(format!("{}", 47_000 - index as i64));
            record[format!("bid_sz_{index:02}")] = json!("1.0");
            record[format!("ask_px_{index:02}")] = json!(format!("{}", 47_001 + index as i64));
            record[format!("ask_sz_{index:02}")] = json!("2.0");
        }
        match decode(FeedChannel::Orderbook, &record, &ctx())
            .expect("book")
            .as_slice()
        {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.bids.len(), MBP_LEVELS);
                assert_eq!(book.asks.len(), MBP_LEVELS);
                assert_eq!(book.best_bid(), Some(47_000.0));
                assert_eq!(book.best_ask(), Some(47_001.0));
                assert_eq!(book.nonce, Some(7));
                assert_eq!(book.timestamp_ms, 1_796_739_000_000);
            }
            other => panic!("expected a book, got {other:?}"),
        }
    }

    #[test]
    fn subscription_frames_name_schema_symbol_and_dataset() {
        let frames = subscription_frames(FeedChannel::Orderbook, &ctx());
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "subscribe");
        assert_eq!(frames[0]["schema"], "mbp-10");
        assert_eq!(frames[0]["stype_in"], "raw_symbol");
        assert_eq!(frames[0]["symbols"][0], "BTC.FUT");
        assert_eq!(frames[0]["dataset"], "GLBX.MDP3");

        // No dataset declared: the frame is still valid, just without the key.
        let mut without = ctx();
        without.dataset = None;
        let frames = subscription_frames(FeedChannel::Trades, &without);
        assert!(frames[0].get("dataset").is_none());
        assert_eq!(frames[0]["schema"], "trades");
    }

    #[test]
    fn schemas_follow_the_timeframe() {
        assert_eq!(schema_for(FeedChannel::Ohlcv, "1m"), "ohlcv-1m");
        assert_eq!(schema_for(FeedChannel::Ohlcv, "5m"), "ohlcv-5m");
        assert_eq!(schema_for(FeedChannel::Ohlcv, "1h"), "ohlcv-1h");
        assert_eq!(schema_for(FeedChannel::Ohlcv, "1d"), "ohlcv-1d");
        // Something Databento cannot express falls back to the minute bar.
        assert_eq!(schema_for(FeedChannel::Ohlcv, "3m"), "ohlcv-1m");
        assert_eq!(schema_for(FeedChannel::Ohlcv, ""), "ohlcv-1m");
        assert_eq!(schema_for(FeedChannel::Ticker, "1m"), "trades");
    }

    #[test]
    fn a_live_record_finds_its_schema() {
        let trade = serde_json::json!({"price": "47000.0", "size": "1.0", "ts_event": "1796739000000000000"});
        assert_eq!(
            decode_frame(&trade, &ctx()).expect("trade")[0].channel(),
            FeedChannel::Trades
        );
        let bar = serde_json::json!({"open": "1", "high": "2", "low": "0.5", "close": "1.5",
            "volume": "1", "ts_event": "1796739000000000000"});
        assert_eq!(
            decode_frame(&bar, &ctx()).expect("bar")[0].channel(),
            FeedChannel::Ohlcv
        );
        let book = serde_json::json!({"bid_px_00": "1", "bid_sz_00": "1",
            "ask_px_00": "2", "ask_sz_00": "1", "ts_event": "1796739000000000000"});
        assert_eq!(
            decode_frame(&book, &ctx()).expect("book")[0].channel(),
            FeedChannel::Orderbook
        );
        assert!(decode_frame(&serde_json::json!({"hd": {}}), &ctx()).is_err());
    }

    #[test]
    fn junk_records_are_dropped_not_panicked_on() {
        for record in [
            serde_json::json!({}),
            serde_json::json!({"px": "not a number", "qty": "1"}),
            serde_json::json!({"px": "NaN", "qty": "1"}),
            serde_json::json!({"px": "-1", "qty": "1"}),
            serde_json::json!({"open": "1", "high": "1"}),
            serde_json::json!({"bid_px_00": "0", "bid_sz_00": "1"}),
        ] {
            assert!(
                decode(FeedChannel::Trades, &record, &ctx()).is_err(),
                "junk must not decode: {record}"
            );
        }
    }
}
