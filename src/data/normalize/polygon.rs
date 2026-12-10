//! Polygon's REST and WebSocket shapes.
//!
//! Polygon ships two vocabularies for the same data, and this module speaks both:
//!
//! - **REST**: aggregates (`v2/aggs/ticker/{sym}/range/...` → `results[]` of
//!   `{t,o,h,l,c,v}`) and the single-symbol snapshot, which wraps everything in
//!   `ticker` and carries `lastTrade`, `lastQuote`, `day`, `min`, `prevDay` and
//!   `todaysChangePerc`.
//! - **WebSocket**: every message is a JSON *array* of events — `{"ev":"XT"}` crypto
//!   trades, `{"ev":"A"}`/`{"ev":"AM"}` aggregates, `{"ev":"T"}` stock trades,
//!   `{"ev":"Q"}` quotes and `{"ev":"status"}` control frames. `A` is the same
//!   aggregate shape as REST, so one decoder serves candles on both transports.
//!
//! Timestamps are milliseconds (`t`, `s`, `e`), which [`super::units`] verifies
//! rather than assumes. Ticker symbols are Polygon's `X:BTC-USD` form; the market
//! source resolves that from the feed's `symbol` template, and
//! [`default_vendor_symbol`] is the `X:` prefix the format implies. That prefix is
//! also what selects the crypto channel namespace on subscribe (see [`event_class`]).
//!
//! Auth is the `apikey` header: [`subscription_frames`] turns it into Polygon's
//! `{"action":"auth"}` handshake and a REST template can interpolate `{apikey}`. The
//! key is never logged — [`super::DecodeCtx`] redacts it in `Debug`.

use serde_json::{Value, json};

use crate::data::feed_sources::FeedChannel;
use crate::data::models::OhlcvCandle;
use crate::data::orderbook::PriceLevel;
use crate::data::tick::{TradeSide, UnifiedTick};

use super::sanitize::{self, MAX_CANDLES_PER_FRAME, MAX_TICKS_PER_FRAME, capped};
use super::units;
use super::{DecodeCtx, DecodeError, MarketEvent};

/// Polygon's ticker prefix for crypto pairs.
///
/// `X:` marks the crypto namespace (`X:BTC-USD`); stocks use the bare ticker. A feed
/// that needs anything else sets its own `symbol` template.
pub fn default_vendor_symbol(symbol: &str) -> String {
    format!("X:{}", symbol.trim().replace('/', "-"))
}

/// Decode one REST body for `channel`.
pub(crate) fn decode_rest(
    channel: FeedChannel,
    body: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let events = match channel {
        FeedChannel::Ohlcv => {
            let candles = aggregates(body);
            if candles.is_empty() {
                Vec::new()
            } else {
                vec![MarketEvent::Candles(candles)]
            }
        }
        FeedChannel::Ticker => snapshot_tick(body, ctx)
            .map(|tick| vec![MarketEvent::Ticker(tick)])
            .unwrap_or_default(),
        FeedChannel::Trades => snapshot_trade(body, ctx)
            .map(|tick| vec![MarketEvent::Trade(tick)])
            .unwrap_or_default(),
        FeedChannel::Orderbook => snapshot_book(body, ctx)
            .map(|book| vec![MarketEvent::Book(book)])
            .unwrap_or_default(),
    };
    if events.is_empty() {
        return Err(DecodeError::NoUsableData {
            format: "polygon",
            channel: channel.as_str(),
        });
    }
    Ok(events)
}

/// Decode one WebSocket message, dispatching on `ev`.
///
/// Polygon wraps **every** socket message in a JSON array — a batch of fills
/// (`[{"ev":"XT",…},{"ev":"XT",…}]`) or a single status event
/// (`[{"ev":"status","status":"auth_success"}]`) — so the batch is unwrapped first and
/// each event decoded on its own. A message that is a bare object is accepted too,
/// because a proxy in front of Polygon often unwraps it.
///
/// Errors follow the documented split: a control frame (`status`, `LULD`, `NOI`, `R`)
/// is silence, a *data* event that decodes to nothing is a feed problem, and a frame
/// with no `ev` at all is not a Polygon message.
pub(crate) fn decode_ws(
    frame: &Value,
    ctx: &DecodeCtx<'_>,
) -> Result<Vec<MarketEvent>, DecodeError> {
    let batch: &[Value] = match frame {
        Value::Array(items) => capped(items, MAX_TICKS_PER_FRAME),
        other => std::slice::from_ref(other),
    };
    let mut events = Vec::new();
    let mut empty_data = false;
    let mut shape_error = None;
    for message in batch {
        match decode_event(message, ctx) {
            Ok(decoded) if !decoded.is_empty() => events.extend(decoded),
            Ok(_) => {}
            Err(DecodeError::NoUsableData { .. }) => empty_data = true,
            Err(DecodeError::UnexpectedShape { format, detail }) => {
                shape_error = Some(DecodeError::UnexpectedShape { format, detail });
            }
            Err(other) => return Err(other),
        }
    }
    if !events.is_empty() {
        return Ok(events);
    }
    if empty_data {
        return Err(DecodeError::NoUsableData {
            format: "polygon",
            channel: "ws",
        });
    }
    match shape_error {
        Some(error) => Err(error),
        None => Ok(Vec::new()),
    }
}

/// Decode one Polygon event object.
fn decode_event(frame: &Value, ctx: &DecodeCtx<'_>) -> Result<Vec<MarketEvent>, DecodeError> {
    let event = units::text_at(frame, "ev").map(str::to_ascii_uppercase);
    // `status`/`message` frames are Polygon's control channel: `auth_success`,
    // `success`, `error`. They carry no market data, and a `connected` frame is not
    // an error either.
    if event.is_none() {
        let status = units::text_at(frame, "status").unwrap_or_default();
        if matches!(status, "connected" | "auth_success" | "success") {
            return Ok(Vec::new());
        }
        return Err(DecodeError::UnexpectedShape {
            format: "polygon",
            detail: "frame has no `ev`".to_string(),
        });
    }

    let events = match event.as_deref() {
        // Crypto trade.
        Some("XT") => trade_tick(frame, ctx)
            .map(|tick| vec![MarketEvent::Trade(tick)])
            .unwrap_or_default(),
        // Stock trade.
        Some("T") => trade_tick(frame, ctx)
            .map(|tick| vec![MarketEvent::Trade(tick)])
            .unwrap_or_default(),
        // Aggregate: one candle per bar (second or minute), same shape as REST.
        Some("A") | Some("AM") => {
            let candles = aggregates(&Value::Array(vec![frame.clone()]));
            if candles.is_empty() {
                Vec::new()
            } else {
                vec![MarketEvent::Candles(candles)]
            }
        }
        // Quote: two levels, and a tick from the mid so the price pane moves too.
        Some("Q") => {
            let mut events = Vec::new();
            if let Some(book) = quote_book(frame, ctx) {
                events.push(MarketEvent::Book(book));
            }
            if let Some(tick) = quote_tick(frame, ctx) {
                events.push(MarketEvent::Ticker(tick));
            }
            events
        }
        // `LULD`, `NOI`, `R` and friends are status/rule messages: no data, no error.
        Some(_) => Vec::new(),
        None => Vec::new(),
    };
    // Only a *data* event that decoded to nothing is worth reporting; a status or
    // rule message (`LULD`, `NOI`, `R`) is silence by design.
    let data_event = matches!(event.as_deref(), Some("XT" | "T" | "A" | "AM" | "Q"));
    if events.is_empty() && data_event {
        return Err(DecodeError::NoUsableData {
            format: "polygon",
            channel: "ws",
        });
    }
    Ok(events)
}

/// Frames a WebSocket session must send for `channel`.
///
/// Polygon authenticates in-band: the key travels in an `auth` frame, then a
/// wildcard `subscribe` names the event class. A feed with no `apikey` header simply
/// sends the subscribe frame, which is what Polygon's unauthenticated tier wants.
pub(crate) fn subscription_frames(channel: FeedChannel, ctx: &DecodeCtx<'_>) -> Vec<Value> {
    let mut frames = Vec::with_capacity(2);
    if let Some(apikey) = ctx.apikey.filter(|key| !key.trim().is_empty()) {
        frames.push(json!({"action": "auth", "params": apikey}));
    }
    frames.push(json!({
        "action": "subscribe",
        "params": event_class(channel, ctx),
    }));
    frames
}

/// The wildcard event class one channel subscribes to, in this feed's namespace.
///
/// Polygon names its crypto channels with an `X` prefix — `XT` trades, `XQ` quotes,
/// `XA` second aggregates — while the stock (and the shared minute-aggregate) classes
/// are the bare `T`, `Q`, `A`, `AM`. Subscribing `Q.*` on `wss://socket.polygon.io/crypto`
/// is rejected outright, so the namespace has to come from the pane's vendor symbol:
/// Polygon's own crypto spelling is `X:BTC-USD`, and [`default_vendor_symbol`] is what
/// a feed that did not set a `symbol` template gets.
fn event_class(channel: FeedChannel, ctx: &DecodeCtx<'_>) -> &'static str {
    let crypto = is_crypto_symbol(ctx.vendor_symbol);
    match (channel, crypto) {
        (FeedChannel::Ticker | FeedChannel::Trades, false) => "T.*",
        (FeedChannel::Ticker | FeedChannel::Trades, true) => "XT.*",
        (FeedChannel::Orderbook, false) => "Q.*",
        (FeedChannel::Orderbook, true) => "XQ.*",
        (FeedChannel::Ohlcv, false) => "A.*",
        (FeedChannel::Ohlcv, true) => "XA.*",
    }
}

/// True when a symbol is in Polygon's crypto namespace (`X:BTC-USD`).
fn is_crypto_symbol(symbol: &str) -> bool {
    symbol
        .trim_start()
        .get(..2)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("X:"))
}

// ---------------------------------------------------------------------------
// Shared shapes
// ---------------------------------------------------------------------------

/// `results[]` aggregates, or a single aggregate object.
fn aggregates(body: &Value) -> Vec<OhlcvCandle> {
    let rows: Vec<&Value> = match body.get("results").and_then(Value::as_array) {
        Some(results) => capped(results, MAX_CANDLES_PER_FRAME).iter().collect(),
        None => match body {
            Value::Array(items) => capped(items, MAX_CANDLES_PER_FRAME).iter().collect(),
            other => vec![other],
        },
    };
    let mut candles: Vec<OhlcvCandle> = rows.iter().filter_map(|row| aggregate(row)).collect();
    candles.sort_by_key(|candle| candle.timestamp);
    candles
}

/// One aggregate: `{t, o, h, l, c, v}` with `t` in milliseconds.
fn aggregate(row: &Value) -> Option<OhlcvCandle> {
    let timestamp = row
        .get("t")
        .or_else(|| row.get("s"))
        .and_then(units::timestamp_ms)?;
    sanitize::candle(OhlcvCandle {
        timestamp,
        open: units::number_at(row, "o")?,
        high: units::number_at(row, "h")?,
        low: units::number_at(row, "l")?,
        close: units::number_at(row, "c")?,
        volume: units::number_at(row, "v")?,
    })
}

/// A trade record: `{p, s|q, t, x}` (WS) — Polygon has no taker side on trades, so
/// the side comes from an explicit `side` when a proxy adds one.
fn trade_tick(frame: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    let price = units::number_at(frame, "p")?;
    let amount = units::number_at(frame, "s")
        .or_else(|| units::number_at(frame, "q"))
        .or_else(|| units::number_at(frame, "size"))?;
    let timestamp_ms = frame
        .get("t")
        .or_else(|| frame.get("sip_timestamp"))
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    let mut tick = UnifiedTick::new(
        ctx.exchange,
        ctx.symbol,
        price,
        amount,
        units::side(frame.get("side").and_then(Value::as_str)),
        timestamp_ms,
    );
    // Polygon's trade ids live under `i` (WS) or `id`; keep them for the tape.
    tick.trade_id = frame
        .get("i")
        .or_else(|| frame.get("id"))
        .and_then(|value| match value {
            Value::String(id) => Some(id.trim().to_string()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .filter(|id| !id.is_empty());
    sanitize::trade(tick)
}

/// A quote record as a two-level book.
///
/// The WebSocket `Q` message spells the sides `bp`/`bs` and `ap`/`as`; a proxy may
/// shorten them to `b`/`s` and `a`/`S`. Both are read, and the size is paired with
/// its own side so a bid size is never shown on the ask.
fn quote_book(frame: &Value, ctx: &DecodeCtx<'_>) -> Option<crate::data::orderbook::OrderBook> {
    let bid = (
        units::number_at(frame, "bp").or_else(|| units::number_at(frame, "b")),
        units::number_at(frame, "bs").or_else(|| units::number_at(frame, "s")),
    );
    let ask = (
        units::number_at(frame, "ap").or_else(|| units::number_at(frame, "a")),
        units::number_at(frame, "as").or_else(|| units::number_at(frame, "S")),
    );
    let bids: Vec<PriceLevel> = pair_level(bid).into_iter().collect();
    let asks: Vec<PriceLevel> = pair_level(ask).into_iter().collect();
    let timestamp_ms = frame
        .get("t")
        .and_then(units::timestamp_ms)
        .unwrap_or(ctx.now_ms);
    sanitize::book(ctx.exchange, ctx.symbol, bids, asks, timestamp_ms, None)
}

/// One level from a (price, size) pair, dropping the pair when either half is junk.
fn pair_level((price, quantity): (Option<f64>, Option<f64>)) -> Option<PriceLevel> {
    let (price, quantity) = (price?, quantity?);
    sanitize::level(price, quantity, false)
}

/// The mid of a quote as a tick, so a price pane moves on quotes alone.
fn quote_tick(frame: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    let bid = units::number_at(frame, "bp").or_else(|| units::number_at(frame, "b"));
    let ask = units::number_at(frame, "ap").or_else(|| units::number_at(frame, "a"));
    let price = match (bid, ask) {
        (Some(bid), Some(ask)) => (bid + ask) / 2.0,
        (Some(bid), None) => bid,
        (None, Some(ask)) => ask,
        (None, None) => return None,
    };
    let timestamp_ms = frame
        .get("t")
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    sanitize::tick(UnifiedTick::new(
        ctx.exchange,
        ctx.symbol,
        price,
        0.0,
        TradeSide::Unknown,
        timestamp_ms,
    ))
}

// ---------------------------------------------------------------------------
// REST snapshots
// ---------------------------------------------------------------------------

/// The `ticker` object of a single-symbol snapshot.
fn snapshot_object(body: &Value) -> &Value {
    body.get("ticker")
        .filter(|value| value.is_object())
        .unwrap_or(body)
}

/// The snapshot's price as a tick.
///
/// Polygon wraps a single-symbol snapshot in `ticker` and carries the price in
/// `lastTrade.p` — `lastPrice` is a proxy's convenience field, kept as the second
/// choice, and a snapshot of a market that has not traded yet still has a quote, so
/// its mid is the third. `day` supplies the session's o/h/l/c and `todaysChangePerc`
/// is the documented percentage; it is derived from `day.o`/`day.c` only when the
/// vendor omitted it.
fn snapshot_tick(body: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    let ticker = snapshot_object(body);
    let last_trade = ticker.get("lastTrade");
    let price = last_trade
        .and_then(|trade| units::number_at(trade, "p"))
        .or_else(|| units::number_at(ticker, "lastPrice"))
        .or_else(|| {
            // No print yet: the quote's mid is the only price the snapshot has.
            let bid = ticker
                .get("lastQuote")
                .and_then(|quote| units::number_at(quote, "p"));
            let ask = ticker
                .get("lastQuote")
                .and_then(|quote| units::number_at(quote, "P"));
            match (bid, ask) {
                (Some(bid), Some(ask)) => Some((bid + ask) / 2.0),
                (Some(bid), None) => Some(bid),
                (None, Some(ask)) => Some(ask),
                (None, None) => None,
            }
        })
        .filter(|price| *price > 0.0)?;
    let timestamp_ms = last_trade
        .and_then(|trade| trade.get("t"))
        .or_else(|| ticker.get("updated"))
        .or_else(|| ticker.get("lastUpdated"))
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    // `day` carries the session's o/h/l/c/v; the percentage is derived from `c`/`o`.
    let day = ticker.get("day").filter(|value| value.is_object());
    let open = day.and_then(|day| units::number_at(day, "o"));
    let mut tick = UnifiedTick::new(
        ctx.exchange,
        ctx.symbol,
        price,
        0.0,
        TradeSide::Unknown,
        timestamp_ms,
    );
    tick.open_24h = open.filter(|value| *value > 0.0);
    tick.high_24h = day.and_then(|day| units::number_at(day, "h"));
    tick.low_24h = day.and_then(|day| units::number_at(day, "l"));
    tick.change_24h_percent = units::number_at(ticker, "todaysChangePerc").or_else(|| {
        match (open, day.and_then(|day| units::number_at(day, "c"))) {
            (Some(open), Some(close)) if open > 0.0 => Some(((close - open) / open) * 100.0),
            _ => None,
        }
    });
    sanitize::tick(tick)
}

/// `lastTrade` as a tape tick.
fn snapshot_trade(body: &Value, ctx: &DecodeCtx<'_>) -> Option<UnifiedTick> {
    let trade = snapshot_object(body).get("lastTrade")?.clone();
    let price = units::number_at(&trade, "p")?;
    let amount = units::number_at(&trade, "s")?;
    let timestamp_ms = trade
        .get("t")
        .and_then(units::timestamp_ms)
        .map(|raw| units::sane_timestamp(raw, ctx.now_ms))
        .unwrap_or(ctx.now_ms);
    let mut tick = UnifiedTick::new(
        ctx.exchange,
        ctx.symbol,
        price,
        amount,
        units::side(None),
        timestamp_ms,
    );
    tick.trade_id = trade
        .get("i")
        .or_else(|| trade.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    sanitize::trade(tick)
}

/// `lastQuote` as a two-level book.
///
/// The snapshot's quote spells the bid `p`/`s` and the ask `P`/`S` — two cases of the
/// same letter, which is exactly the kind of detail a viewer must not have to know.
fn snapshot_book(body: &Value, ctx: &DecodeCtx<'_>) -> Option<crate::data::orderbook::OrderBook> {
    let quote = snapshot_object(body).get("lastQuote")?;
    let bids: Vec<PriceLevel> =
        pair_level((units::number_at(quote, "p"), units::number_at(quote, "s")))
            .into_iter()
            .collect();
    let asks: Vec<PriceLevel> =
        pair_level((units::number_at(quote, "P"), units::number_at(quote, "S")))
            .into_iter()
            .collect();
    if bids.is_empty() && asks.is_empty() {
        return None;
    }
    let timestamp_ms = quote
        .get("t")
        .and_then(units::timestamp_ms)
        .unwrap_or(ctx.now_ms);
    sanitize::book(ctx.exchange, ctx.symbol, bids, asks, timestamp_ms, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::products::MarketType;

    fn ctx() -> DecodeCtx<'static> {
        DecodeCtx {
            exchange: "polygon",
            symbol: "BTC/USDT",
            product: MarketType::Spot,
            timeframe: "1m",
            now_ms: 1_796_739_000_000,
            mapping: None,
            vendor_symbol: "X:BTC-USD",
            apikey: None,
            dataset: None,
            limit: 0,
        }
    }

    #[test]
    fn rest_aggregates_become_candles() {
        let body = serde_json::json!({
            "ticker": "X:BTC-USD",
            "status": "OK",
            "resultsCount": 3,
            "results": [
                {"v": 12.5, "vw": 47020.1, "o": 47000.0, "c": 47050.0, "h": 47100.0,
                 "l": 46900.0, "t": 1_796_739_000_000i64, "n": 42},
                {"v": 3.0, "o": 46900.0, "c": 46950.0, "h": 47000.0, "l": 46800.0,
                 "t": 1_796_738_940_000i64, "n": 7},
                {"v": 1.0, "o": 0.0, "c": 1.0, "h": 1.0, "l": 1.0, "t": 1_796_739_060_000i64}
            ]
        });
        let events = decode_rest(FeedChannel::Ohlcv, &body, &ctx()).expect("candles");
        match events.as_slice() {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles.len(), 2, "a zeroed aggregate is dropped");
                assert_eq!(candles[0].timestamp, 1_796_738_940_000);
                assert_eq!(candles[1].close, 47_050.0);
                assert_eq!(candles[1].volume, 12.5);
            }
            other => panic!("expected candles, got {other:?}"),
        }
    }

    #[test]
    fn rest_snapshots_feed_all_three_panes() {
        let body = serde_json::json!({
            "status": "OK",
            "ticker": {
                "ticker": "X:BTC-USD",
                "lastQuote": {"P": 47010.0, "S": 2.0, "p": 47000.0, "s": 2.0, "t": 1_796_739_000_000i64},
                "lastTrade": {"p": 47005.0, "s": 0.5, "t": 1_796_738_999_000i64, "i": "trade-1"},
                "lastPrice": 47005.0,
                "day": {"o": 46500.0, "h": 47200.0, "l": 46100.0, "c": 47005.0, "v": 1200.0},
                "updated": 1_796_739_000_000i64
            }
        });
        match decode_rest(FeedChannel::Ticker, &body, &ctx())
            .expect("tick")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_005.0);
                assert_eq!(tick.open_24h, Some(46_500.0));
                assert!(tick.change_24h_percent.expect("percent") > 0.0);
            }
            other => panic!("expected a tick, got {other:?}"),
        }
        match decode_rest(FeedChannel::Trades, &body, &ctx())
            .expect("trade")
            .as_slice()
        {
            [MarketEvent::Trade(tick)] => {
                assert_eq!(tick.price, 47_005.0);
                assert_eq!(tick.amount, 0.5);
                assert_eq!(tick.trade_id.as_deref(), Some("trade-1"));
            }
            other => panic!("expected a trade, got {other:?}"),
        }
        match decode_rest(FeedChannel::Orderbook, &body, &ctx())
            .expect("book")
            .as_slice()
        {
            [MarketEvent::Book(book)] => {
                assert_eq!(book.best_bid(), Some(47_000.0));
                assert_eq!(book.best_ask(), Some(47_010.0));
            }
            other => panic!("expected a book, got {other:?}"),
        }
    }

    #[test]
    fn ws_trades_aggregates_and_quotes_decode() {
        // Crypto trade.
        let trade = serde_json::json!({
            "ev": "XT", "pair": "BTC-USD", "p": 47000.0, "q": 0.25,
            "t": 1_796_739_000_000i64, "x": "CBSE"
        });
        match decode_ws(&trade, &ctx()).expect("trade").as_slice() {
            [MarketEvent::Trade(tick)] => {
                assert_eq!(tick.price, 47_000.0);
                assert_eq!(tick.amount, 0.25);
                assert_eq!(tick.side, TradeSide::Unknown);
            }
            other => panic!("expected a trade, got {other:?}"),
        }

        // Second aggregate.
        let aggregate = serde_json::json!({
            "ev": "A", "sym": "AAPL", "o": 100.0, "c": 101.5, "h": 102.0, "l": 99.5,
            "v": 1000.0, "s": 1_796_739_000_000i64, "e": 1_796_739_001_000i64
        });
        match decode_ws(&aggregate, &ctx()).expect("candle").as_slice() {
            [MarketEvent::Candles(candles)] => {
                assert_eq!(candles.len(), 1);
                assert_eq!(candles[0].close, 101.5);
                assert_eq!(candles[0].timestamp, 1_796_739_000_000);
            }
            other => panic!("expected candles, got {other:?}"),
        }

        // Quote: a book and the mid as a tick.
        let quote = serde_json::json!({
            "ev": "Q", "sym": "AAPL", "bp": 100.0, "bs": 3.0, "ap": 100.5, "as": 2.0,
            "t": 1_796_739_000_000i64
        });
        let events = decode_ws(&quote, &ctx()).expect("quote");
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0], MarketEvent::Book(_)));
        match &events[1] {
            MarketEvent::Ticker(tick) => assert!((tick.price - 100.25).abs() < f64::EPSILON),
            other => panic!("expected a mid-price tick, got {other:?}"),
        }
    }

    #[test]
    fn control_and_unknown_frames_are_not_data_errors() {
        assert!(
            decode_ws(&serde_json::json!({"status": "auth_success"}), &ctx())
                .expect("a control frame is silent")
                .is_empty()
        );
        assert!(
            decode_ws(&serde_json::json!({"ev": "LULD"}), &ctx())
                .expect("a status event is silent")
                .is_empty()
        );
        assert!(matches!(
            decode_ws(&serde_json::json!({"unrelated": true}), &ctx()),
            Err(DecodeError::UnexpectedShape {
                format: "polygon",
                ..
            })
        ));
    }

    #[test]
    fn subscription_frames_authenticate_then_subscribe() {
        let mut with_key = ctx();
        with_key.apikey = Some("secret-key");
        let frames = subscription_frames(FeedChannel::Trades, &with_key);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["action"], "auth");
        assert_eq!(frames[0]["params"], "secret-key");
        assert_eq!(frames[1]["action"], "subscribe");
        assert_eq!(frames[1]["params"], "XT.*");

        // No key: subscribe only, and never an empty auth frame.
        let frames = subscription_frames(FeedChannel::Ohlcv, &ctx());
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["params"], "XA.*", "crypto aggregates are `XA`");

        let book = subscription_frames(FeedChannel::Orderbook, &ctx());
        assert_eq!(book[0]["params"], "XQ.*", "crypto quotes are `XQ`");

        // A stock ticker (`O:AAPL` in the pane's own spelling) is the bare namespace,
        // which is what Polygon documents for equities.
        let mut stock = ctx();
        stock.vendor_symbol = "AAPL";
        assert_eq!(
            subscription_frames(FeedChannel::Trades, &stock)[0]["params"],
            "T.*"
        );
        assert_eq!(
            subscription_frames(FeedChannel::Ticker, &stock)[0]["params"],
            "T.*",
            "a stock ticker follows its trades, not the crypto `XT` class"
        );
        assert_eq!(
            subscription_frames(FeedChannel::Orderbook, &stock)[0]["params"],
            "Q.*"
        );
        assert_eq!(
            subscription_frames(FeedChannel::Ohlcv, &stock)[0]["params"],
            "A.*"
        );
    }

    #[test]
    fn a_socket_message_is_a_batch_of_events() {
        // Polygon sends every message as a JSON array, so a batch of fills has to
        // decode into a batch — one trade per element, in order.
        let batch = serde_json::json!([
            {"ev": "XT", "pair": "BTC-USD", "p": 47000.0, "q": 0.25, "t": 1_796_739_000_000i64},
            {"ev": "XT", "pair": "BTC-USD", "p": 47001.0, "q": 0.5, "t": 1_796_739_001_000i64}
        ]);
        let events = decode_ws(&batch, &ctx()).expect("trades");
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0], MarketEvent::Trade(_)));
        assert!(matches!(events[1], MarketEvent::Trade(_)));

        // A status event is still silence, and a batch of control frames is not an
        // error.
        assert!(
            decode_ws(
                &serde_json::json!([{"ev": "status", "status": "auth_success",
                    "message": "authenticated"}]
                ),
                &ctx()
            )
            .expect("a control frame is silent")
            .is_empty()
        );
        // A batch that mixes a control frame into data keeps the data.
        let mixed = serde_json::json!([
            {"ev": "status", "status": "success", "message": "subscribed to XT.*"},
            {"ev": "XT", "pair": "BTC-USD", "p": 47000.0, "q": 1.0, "t": 1_796_739_000_000i64}
        ]);
        assert_eq!(decode_ws(&mixed, &ctx()).expect("trade").len(), 1);
        // A data batch whose every element is junk is a feed problem, not silence.
        let junk = serde_json::json!([{"ev": "XT", "p": 0.0, "q": 0.0}]);
        assert!(matches!(
            decode_ws(&junk, &ctx()),
            Err(DecodeError::NoUsableData {
                format: "polygon",
                ..
            })
        ));
    }

    #[test]
    fn a_snapshot_prices_from_the_last_trade_then_the_quote() {
        // The documented shape: `ticker` wraps lastTrade/lastQuote/day/prevDay and
        // `todaysChangePerc` is the vendor's own percentage.
        let body = serde_json::json!({
            "status": "OK",
            "ticker": {
                "ticker": "X:BTC-USD",
                "lastTrade": {"p": 47005.0, "s": 0.5, "t": 1_796_738_999_000i64, "i": "trade-1"},
                "lastPrice": 1.0,
                "lastQuote": {"P": 47010.0, "S": 2.0, "p": 47000.0, "s": 2.0,
                              "t": 1_796_739_000_000i64},
                "day": {"o": 46500.0, "h": 47200.0, "l": 46100.0, "c": 47005.0, "v": 1200.0},
                "min": {"o": 47000.0, "h": 47050.0, "l": 46990.0, "c": 47005.0, "v": 12.0},
                "prevDay": {"o": 46000.0, "h": 46500.0, "l": 45800.0, "c": 46500.0},
                "todaysChangePerc": -0.127,
                "updated": 1_796_739_000_000i64
            }
        });
        match decode_rest(FeedChannel::Ticker, &body, &ctx())
            .expect("tick")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_005.0, "lastTrade.p is the documented price");
                assert_eq!(
                    tick.change_24h_percent,
                    Some(-0.127),
                    "the vendor's percentage wins over one derived from `day`"
                );
                assert_eq!(tick.open_24h, Some(46_500.0));
                assert_eq!(tick.high_24h, Some(47_200.0));
                assert_eq!(tick.low_24h, Some(46_100.0));
                assert_eq!(tick.timestamp_ms, 1_796_738_999_000);
            }
            other => panic!("expected a tick, got {other:?}"),
        }

        // A market that has not traded yet still has a quote: the mid is the only
        // price the snapshot carries, and dropping it would blank the pane.
        let untraded = serde_json::json!({
            "ticker": {
                "ticker": "X:NEW-USD",
                "lastQuote": {"P": 47010.0, "S": 2.0, "p": 47000.0, "s": 2.0,
                              "t": 1_796_739_000_000i64},
                "updated": 1_796_739_000_000i64
            }
        });
        match decode_rest(FeedChannel::Ticker, &untraded, &ctx())
            .expect("tick")
            .as_slice()
        {
            [MarketEvent::Ticker(tick)] => {
                assert_eq!(tick.price, 47_005.0, "the quote's mid");
                assert_eq!(tick.change_24h_percent, None, "no day, no percentage");
            }
            other => panic!("expected a tick, got {other:?}"),
        }
    }

    #[test]
    fn the_default_vendor_symbol_uses_polygon_spelling() {
        assert_eq!(default_vendor_symbol("BTC/USDT"), "X:BTC-USDT");
        assert_eq!(default_vendor_symbol(" aapl "), "X:aapl");
    }
}
