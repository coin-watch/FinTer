//! Databento's DBN-JSON records.
//!
//! Databento does not send "a ticker" or "a book": it sends *schema records*, one
//! row per message, with the schema fixed by the subscription. The three schemas
//! FinTer consumes are:
//!
//! - `ohlcv-1{m,s,h,d}` — `open`, `high`, `low`, `close`, `volume`, stamped with the
//!   **open** time of the bar (`ts_event`), which is the timestamp a chart needs;
//! - `trades` — `price`, `size`, `side` (`A`/`B`/`N`: the *book* side the aggressor
//!   took, so `A` means a buyer lifted the ask — see [`trade_side`] — and `action`
//!   `T`/`A`/`C` for trade/auction/cancel, of which a cancel is not a print;
//! - `mbp-10` — ten levels a side, `bid_px_00`/`bid_sz_00` … `ask_px_09`, best-first
//!   (`_00` is the touch), with unused levels sent as zero size and dropped here.
//!
//! Two details make this different from every other format: timestamps are
//! **nanoseconds** (`ts_event`, and `pretty_ts` when a consumer asked for strings),
//! and prices/sizes are **strings** (`px`, `qty`, `pretty_px`). Both are handled by
//! [`super::units`], which is why this module has no arithmetic of its own.
//!
//! One socket carries many instruments: every DBN-JSON record names its raw `symbol`,
//! and a record for another instrument is dropped rather than relabelled as this
//! pane's pair ([`for_this_pane`]).
//!
//! Authentication is not in the payload: the `Authorization` header the feed already
//! declares carries the API key, so nothing here touches a credential.

use serde_json::{Value, json};

use crate::data::feed_sources::FeedChannel;
use crate::data::models::OhlcvCandle;
use crate::data::tick::{TradeSide, UnifiedTick};

use super::sanitize::{self, MAX_CANDLES_PER_FRAME};
use super::units;
use super::{DecodeCtx, DecodeError, MarketEvent};

/// Levels a `mbp-10` record carries per side.
const MBP_LEVELS: usize = 10;

/// Decode one DBN-JSON record for `channel`.
///
/// The record itself says which schema it belongs to by its fields, so a socket that
/// interleaves several subscriptions decodes without a side channel. A record for
/// another instrument is dropped ([`for_this_pane`]) rather than relabelled as this
/// pane's pair, and the body is capped like every other format's.
///
/// `channel` only settles the one ambiguity the shape cannot: a `trades` record is a
/// fill for the tape, but the ticker channel subscribed to `trades` on purpose
/// (Databento has no ticker schema) and reads it as the last price.
pub(crate) fn decode(
    channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let records: Vec<&Value> = match body {
        Value::Array(items) => sanitize::capped(items, MAX_CANDLES_PER_FRAME)
            .iter()
            .collect(),
        other => vec![other],
    };
    let mut events = Vec::new();
    for record in records {
        if !record.is_object() || !for_this_pane(record, ctx) {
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
            events.push(match channel {
                // The ticker channel asks for `trades` and wants a price snapshot.
                FeedChannel::Ticker => MarketEvent::Ticker(tick),
                _ => MarketEvent::Trade(tick),
            });
        }
    }
    if events.is_empty() {
        return Err(DecodeError::NoUsableData {
            format: "databento",
            channel: channel.as_str(),
        });
    }
    Ok(events)
}

/// True when a record belongs to the instrument this pane reads.
///
/// A Databento socket multiplexes every subscription onto one connection, and each
/// DBN-JSON record names its raw `symbol`. Publishing another instrument's record
/// under this pane's pair would move its mark price and its book with data from a
/// different market. A record that carries no `symbol` is accepted, because the feed
/// spoke to this subscription.
///
/// The comparison accepts the pane's own symbol *and* the vendor spelling the
/// subscribe frame asked for (`BTC.FUT`, `X:BTC-USD`), because a Databento feed names
/// raw dataset symbols rather than FinTer's pairs.
fn for_this_pane(record: &Value, ctx: &DecodeCtx<'_>) -> bool {
    let Some(symbol) = units::text_at(record, "symbol") else {
        return true;
    };
    if super::matches_pane(ctx, "", symbol) {
        return true;
    }
    let vendor = ctx.vendor_symbol.trim();
    !vendor.is_empty()
        && crate::data::bridge::normalize_symbol_key(symbol)
            == crate::data::bridge::normalize_symbol_key(vendor)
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

/// A `trades` record as a tape tick, or `None` when it is not a print.
///
/// `px`/`qty` are the DBN field names and `price`/`size` are what the JSON encoder
/// emits; both are read, and both may be strings.
fn trade(record: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    if !is_print(record) {
        return None;
    }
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
        trade_side(record),
        timestamp_ms,
    );
    // A trade id is optional in DBN; the sequence number is the stable alternative.
    tick.trade_id = record
        .get("sequence")
        .and_then(Value::as_u64)
        .map(|sequence| sequence.to_string());
    sanitize::trade(tick)
}

/// A `trades` record's `side` as the *taker's* side, which is what
/// [`UnifiedTick::side`] means.
///
/// DBN's letters name a side of the book: `A` is the ask and `B` the bid, and a trade
/// that prints there is one where the aggressor took that side. So `A` — the buyer
/// lifted an ask — is a buy, `B` — the seller hit a bid — is a sell, and `N` is an
/// unknown aggressor (an auction, or a venue that publishes no side). Reading `A` as
/// a sell would colour every Databento tape backwards: the same letter would describe
/// the resting order while the tape describes the taker.
///
/// Every other spelling goes through [`units::side`], so a vendor that says
/// `buy`/`sell` in a DBN-shaped body still decodes.
fn trade_side(record: &Value) -> TradeSide {
    match units::text_at(record, "side") {
        Some("A" | "a") => TradeSide::Buy,
        Some("B" | "b") => TradeSide::Sell,
        other => units::side(other),
    }
}

/// True when a `trades` record is a print the tape should show.
///
/// DBN's `action` is `T` for a trade, `A` for an auction print and `C` for a
/// cancellation ("trade break"). A break is the *opposite* of a fill and the tape
/// cannot retract one, so publishing it would print volume that never happened; a
/// record with no `action` at all is published, because the venue's silence is not a
/// cancellation.
fn is_print(record: &Value) -> bool {
    !matches!(units::text_at(record, "action"), Some("C" | "c"))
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
    fn trades_carry_the_takers_side() {
        // `A` is the ask side: the aggressor lifted it, so the taker bought.
        let buy = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "47000.5", "qty": "0.25",
            "side": "A", "sequence": 42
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
        // `B` is the bid side: the aggressor hit it, so the taker sold.
        let sell = serde_json::json!({
            "ts_event": "1796739000000000000", "price": "47000.0", "size": "1.0", "side": "B"
        });
        match decode(FeedChannel::Trades, &sell, &ctx())
            .expect("trade")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => assert_eq!(tick.side, TradeSide::Sell),
            other => panic!("expected a trade, got {other:?}"),
        }
        // `N` is an auction or an aggressor the venue did not publish: unknown, not a
        // guess at a colour.
        let unknown = serde_json::json!({
            "ts_event": "1796739000000000000", "price": "47000.0", "size": "1.0", "side": "N"
        });
        match decode(FeedChannel::Trades, &unknown, &ctx())
            .expect("trade")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => assert_eq!(tick.side, TradeSide::Unknown),
            other => panic!("expected a trade, got {other:?}"),
        }
        // A venue that spells the side out is still read.
        for (word, side) in [("buy", TradeSide::Buy), ("sell", TradeSide::Sell)] {
            let spelled = serde_json::json!({
                "ts_event": "1796739000000000000", "price": "47000.0", "size": "1.0",
                "side": word
            });
            match decode(FeedChannel::Trades, &spelled, &ctx())
                .expect("trade")
                .as_slice()
            {
                [MarketEvent::Trade(tick)] => assert_eq!(tick.side, side, "{word}"),
                other => panic!("expected a trade, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_cancelled_trade_is_not_a_print() {
        // `action` `C` is a trade break: the tape cannot retract, so a break must
        // never be printed as volume that never happened.
        let broken = serde_json::json!({
            "ts_event": "1796739000000000000", "price": "47000.0", "size": "1.0",
            "side": "B", "action": "C"
        });
        assert!(matches!(
            decode(FeedChannel::Trades, &broken, &ctx()),
            Err(DecodeError::NoUsableData {
                format: "databento",
                ..
            })
        ));
        // An auction print and an unqualified fill are real prints.
        for action in ["T", "A"] {
            let trade = serde_json::json!({
                "ts_event": "1796739000000000000", "price": "47000.0", "size": "1.0",
                "side": "B", "action": action
            });
            assert!(
                matches!(
                    decode(FeedChannel::Trades, &trade, &ctx())
                        .expect(action)
                        .as_slice(),
                    [MarketEvent::Trade(_)]
                ),
                "{action} is a fill"
            );
        }
    }

    #[test]
    fn a_record_for_another_instrument_is_not_this_pane() {
        let other = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "2100.5", "qty": "3.0", "side": "A",
            "symbol": "ETH.FUT"
        });
        assert!(
            decode(FeedChannel::Trades, &other, &ctx()).is_err(),
            "another instrument's trade must not become this pane's BTC/USDT print"
        );
        // A book for another instrument must not move this pane's book either.
        let other_book = serde_json::json!({
            "ts_event": "1796739000000000000", "symbol": "ETH.FUT",
            "bid_px_00": "2100.0", "bid_sz_00": "1.0",
            "ask_px_00": "2101.0", "ask_sz_00": "1.0"
        });
        assert!(decode(FeedChannel::Orderbook, &other_book, &ctx()).is_err());
        // The pane's own instrument arrives under the raw dataset symbol the
        // subscribe frame asked for (`BTC.FUT`), so that spelling must still decode.
        let ours = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "47000.5", "qty": "1.0", "side": "A",
            "symbol": "BTC.FUT"
        });
        assert!(decode(FeedChannel::Trades, &ours, &ctx()).is_ok());
        // As must the pane's own pair, for a feed that quotes symbols in FinTer's form.
        let pane_pair = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "47000.5", "qty": "1.0", "side": "A",
            "symbol": "btc/usdt"
        });
        assert!(decode(FeedChannel::Trades, &pane_pair, &ctx()).is_ok());
        // A multiplexed array keeps only the pane's own records.
        let mixed = serde_json::json!([ours, other]);
        match decode(FeedChannel::Trades, &mixed, &ctx())
            .expect("the pane's own record survives")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => assert_eq!((tick.price, tick.amount), (47_000.5, 1.0)),
            other => panic!("expected exactly one trade, got {other:?}"),
        }
    }

    #[test]
    fn a_bar_is_stamped_with_its_open_time() {
        // `ts_event` is the bar's open; `ts_recv` is when the socket got it. A chart
        // keyed on `ts_recv` would put every bar at the wrong candle.
        let record = serde_json::json!({
            "ts_event": "1796738940000000000", "ts_recv": "1796739000123456789",
            "open": "47000.0", "high": "47100.0", "low": "46900.0", "close": "47050.0",
            "volume": "12.5"
        });
        match decode(FeedChannel::Ohlcv, &record, &ctx())
            .expect("candle")
            .as_slice()
        {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles[0].timestamp, 1_796_738_940_000, "the bar's open");
            }
            other => panic!("expected a candle, got {other:?}"),
        }
        // `pretty_ts` is the same instant in ISO-8601 and is read when the integer
        // stamp is absent.
        let pretty = serde_json::json!({
            "pretty_ts": "2026-12-08T13:27:00Z",
            "open": "47000.0", "high": "47100.0", "low": "46900.0", "close": "47050.0",
            "volume": "12.5"
        });
        match decode(FeedChannel::Ohlcv, &pretty, &ctx())
            .expect("candle")
            .as_slice()
        {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles[0].timestamp, 1_796_736_420_000);
            }
            other => panic!("expected a candle, got {other:?}"),
        }
    }

    #[test]
    fn a_ticker_channel_reads_trades_as_the_last_price() {
        // Databento has no ticker schema: the ticker channel subscribes to `trades`
        // and must publish a tick, or a Databento feed paints no price at all.
        let trade = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "47000.5", "qty": "0.25", "side": "A"
        });
        match decode(FeedChannel::Ticker, &trade, &ctx())
            .expect("ticker")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_000.5);
                assert_eq!(tick.timestamp_ms, 1_796_739_000_000);
            }
            other => panic!("expected a ticker, got {other:?}"),
        }
        // The tape channel still gets a fill.
        match decode(FeedChannel::Trades, &trade, &ctx())
            .expect("trade")
            .as_slice()
        {
            [MarketEvent::Trade(_)] => {}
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
                // `_00` is the touch and `_09` the tenth level: best-first on both
                // sides, deepest last, exactly as the record orders them.
                assert_eq!(book.bids[1].price, 46_999.0);
                assert_eq!(book.bids[MBP_LEVELS - 1].price, 46_991.0);
                assert_eq!(book.bids[MBP_LEVELS - 1].quantity, 1.0);
                assert_eq!(book.asks[1].price, 47_002.0);
                assert_eq!(book.asks[MBP_LEVELS - 1].price, 47_010.0);
            }
            other => panic!("expected a book, got {other:?}"),
        }

        // A thin book: DBN still sends ten slots, but the ones past the last real
        // level carry size `0`. Those are not levels, and the record's real depth is
        // what the pane must draw.
        let mut thin = serde_json::json!({"ts_event": "1796739000000000000"});
        for index in 0..MBP_LEVELS {
            let (bid_px, bid_sz) = if index < 3 {
                (format!("{}", 47_000 - index as i64), "1.0")
            } else {
                ("0".to_string(), "0")
            };
            let (ask_px, ask_sz) = if index < 2 {
                (format!("{}", 47_001 + index as i64), "2.0")
            } else {
                ("0".to_string(), "0")
            };
            thin[format!("bid_px_{index:02}")] = json!(bid_px);
            thin[format!("bid_sz_{index:02}")] = json!(bid_sz);
            thin[format!("ask_px_{index:02}")] = json!(ask_px);
            thin[format!("ask_sz_{index:02}")] = json!(ask_sz);
        }
        match decode(FeedChannel::Orderbook, &thin, &ctx())
            .expect("book")
            .as_slice()
        {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.bids.len(), 3, "zero-size padding is not depth");
                assert_eq!(book.asks.len(), 2);
                assert_eq!(book.best_bid(), Some(47_000.0));
                assert_eq!(book.best_ask(), Some(47_001.0));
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
    fn a_body_is_capped_like_every_other_format() {
        // A REST page or a burst frame is untrusted: the contract caps a frame at
        // `MAX_CANDLES_PER_FRAME` items, so one body cannot flood every pane.
        let record = serde_json::json!({
            "ts_event": "1796739000000000000", "px": "47000.5", "qty": "1.0", "side": "A"
        });
        let body = Value::Array(vec![record; MAX_CANDLES_PER_FRAME + 1]);
        let events = decode(FeedChannel::Trades, &body, &ctx()).expect("trades");
        assert_eq!(events.len(), MAX_CANDLES_PER_FRAME);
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
