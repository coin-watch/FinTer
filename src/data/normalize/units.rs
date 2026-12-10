//! Units: the one place a vendor's numbers become FinTer's.
//!
//! Vendors disagree about almost everything numeric. Polygon counts milliseconds,
//! Databento counts nanoseconds, ccxt copies whatever the venue said (seconds on
//! older adapters), and a JSON number may arrive as a string — Databento's
//! `pretty_px`/`pretty_ts` fields do exactly that. FinTer stores milliseconds and
//! `f64`, so every decoder funnels its values through these functions instead of
//! rolling its own `as_i64`/`as_f64`.
//!
//! Two rules hold everywhere:
//!
//! - **A missing or absurd value is `None`, never a default.** Guessing a price
//!   puts a wrong number on a chart; refusing it leaves a gap.
//! - **Nothing here panics or allocates per value.** These run once per level, per
//!   trade and per candle on live streams.

use serde_json::Value;

use crate::data::tick::TradeSide;

/// Current wall clock in milliseconds.
///
/// `0` when the clock is before the epoch, which every caller treats as "no
/// stamp": a timestamp of zero is rejected downstream rather than trusted.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Epoch milliseconds from an integer epoch in ns, µs, ms or s.
///
/// The thresholds are the magnitude of the number, not a guess about the vendor:
/// this decade every unit lands in a disjoint range (seconds ≈ 1.7e9, ms ≈ 1.7e12,
/// µs ≈ 1.7e15, ns ≈ 1.7e18). The seconds/milliseconds boundary stays at 1e10,
/// which is what the pre-normalization code used, so an existing feed keeps
/// decoding exactly as it did. Non-positive values are returned untouched: they are
/// not a time, and [`sane_timestamp`] is what turns them into "now".
pub fn to_millis(raw: i64) -> i64 {
    let magnitude = raw.unsigned_abs();
    if magnitude >= 100_000_000_000_000_000 {
        raw / 1_000_000
    } else if magnitude >= 100_000_000_000_000 {
        raw / 1_000
    } else if magnitude >= 10_000_000_000 {
        raw
    } else if raw > 0 {
        raw.saturating_mul(1_000)
    } else {
        raw
    }
}

/// Clamp a millisecond timestamp into "plausible", falling back to `now`.
///
/// A feed that stamps every tick with `0` (or with the year 3000) would otherwise
/// break the tape's ordering, the 24-hour windows and the chart's last-bar clock.
pub fn sane_timestamp(raw_ms: i64, now_ms: i64) -> i64 {
    if raw_ms <= 0 || (raw_ms as i128) > (now_ms as i128) + 86_400_000 {
        return now_ms;
    }
    raw_ms
}

/// Epoch milliseconds from any timestamp a vendor sends.
///
/// Accepts an epoch number in any unit ([`to_millis`]), a numeric *string*, and
/// ISO-8601 (`2026-12-08T13:30:00Z`, with or without fractional seconds and with
/// any RFC 3339 offset). Returns the raw scaled value — callers pass it through
/// [`sane_timestamp`] when they want a fallback.
pub fn timestamp_ms(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().map(to_millis).or_else(|| {
            number
                .as_f64()
                .filter(|float| float.is_finite())
                .map(|float| to_millis(float as i64))
        }),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            // A numeric string is a timestamp with a string dress (Databento's
            // `pretty_ts` and any big-integer ns value sent as text).
            if let Ok(epoch) = text.parse::<i64>() {
                return Some(to_millis(epoch));
            }
            parse_iso8601(text)
        }
        _ => None,
    }
}

/// [`timestamp_ms`] with a fallback: the vendor's stamp when it is usable, else `now`.
///
/// Also clamps absurd values (see [`sane_timestamp`]) so one bad record cannot
/// reorder a tape.
pub fn timestamp_or_now(value: Option<&Value>, now_ms: i64) -> i64 {
    let raw = value.and_then(timestamp_ms).unwrap_or(now_ms);
    sane_timestamp(raw, now_ms)
}

/// Parse the three ISO-8601 shapes vendors actually emit.
fn parse_iso8601(text: &str) -> Option<i64> {
    use chrono::{DateTime, NaiveDate, NaiveDateTime};

    if let Ok(parsed) = DateTime::parse_from_rfc3339(text) {
        return Some(parsed.timestamp_millis());
    }
    // No offset, i.e. UTC by contract (`2026-12-08T13:30:00.000`).
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(text, format) {
            return Some(parsed.and_utc().timestamp_millis());
        }
    }
    // A bare date is midnight UTC.
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|stamp| stamp.and_utc().timestamp_millis())
}

/// A finite `f64` from a JSON number *or* a numeric string.
///
/// Strings are how Databento sends `px`/`qty` in its DBN-JSON records; `NaN`,
/// `inf` and `1e999` all parse to something non-finite and are refused here, so no
/// caller has to remember the check.
pub fn number(value: &Value) -> Option<f64> {
    let parsed = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    parsed.is_finite().then_some(parsed)
}

/// [`number`] for one key of an object.
pub fn number_at(object: &Value, key: &str) -> Option<f64> {
    object.get(key).and_then(number)
}

/// The trade side from every spelling this build accepts.
///
/// - words: `buy`, `sell`, `bid`, `ask` (ccxt, mapped feeds), `unknown`
/// - letters: `B`/`b` = buy, `S`/`s` = sell, `A`/`a` = sell, `N`/`n` = unknown
///   (Polygon, mapped)
///
/// A letter names a *book* side here: `B` is the bid and `A` the ask, and an ask is a
/// resting sell order. That is the orientation a vendor's order-level or
/// side-of-the-order field has. Databento's `trades` letters mean the opposite — the
/// side the aggressor *took* — so [`super::databento`] decodes its own letters rather
/// than borrowing this vocabulary.
///
/// Anything else — including an absent side — is [`TradeSide::Unknown`], because a
/// wrong side colours the tape the wrong way.
pub fn side(raw: Option<&str>) -> TradeSide {
    let raw = raw.map(str::trim).unwrap_or_default();
    match raw {
        "" => TradeSide::Unknown,
        // Single letters are case-significant: `B`/`A`/`N` is Databento's aggressor
        // vocabulary, `b`/`s`/`n` is Polygon's, and ccxt spells the words out.
        "B" | "b" => TradeSide::Buy,
        "S" | "s" | "A" | "a" => TradeSide::Sell,
        "N" | "n" => TradeSide::Unknown,
        other => match other.to_ascii_lowercase().as_str() {
            "buy" | "bid" => TradeSide::Buy,
            "sell" | "ask" => TradeSide::Sell,
            _ => TradeSide::Unknown,
        },
    }
}

/// A trimmed, non-empty string field, or `None`.
pub fn text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// [`text`] for one key of an object.
pub fn text_at<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object.get(key).and_then(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_epoch_unit_lands_on_the_same_millisecond() {
        let millis = 1_796_739_000_000i64;
        assert_eq!(to_millis(millis), millis, "ms passes through");
        assert_eq!(to_millis(millis / 1_000), millis, "seconds scale up");
        assert_eq!(to_millis(millis * 1_000), millis, "microseconds scale down");
        assert_eq!(
            to_millis(millis * 1_000_000),
            millis,
            "nanoseconds scale down"
        );
        // Non-times are not reinterpreted; `sane_timestamp` is what replaces them.
        assert_eq!(to_millis(0), 0);
        assert_eq!(to_millis(-5), -5);
    }

    #[test]
    fn a_stamp_is_scaled_exactly_once_by_its_digit_count() {
        // One instant, four widths. Counting digits once is the whole job: a 13-digit
        // millisecond stamp must not be multiplied, and a 16-digit microsecond stamp
        // must be divided once, not twice.
        let millis: i64 = 1_796_739_000_000; // 13 digits
        assert_eq!(millis.to_string().len(), 13);
        assert_eq!(to_millis(1_796_739_000), millis, "10 digits are seconds");
        assert_eq!(to_millis(millis), millis, "13 digits are milliseconds");
        let micros = 1_796_739_000_000_000; // 16 digits
        assert_eq!(micros.to_string().len(), 16);
        assert_eq!(
            to_millis(micros),
            millis,
            "16 digits are microseconds, /1000"
        );
        let nanos = 1_796_739_000_000_000_000; // 19 digits
        assert_eq!(nanos.to_string().len(), 19);
        assert_eq!(to_millis(nanos), millis, "19 digits are nanoseconds, /1e6");
        // The same numbers arriving as JSON numbers and as strings agree.
        for value in [
            serde_json::json!(millis),
            serde_json::json!(millis.to_string()),
            serde_json::json!(micros),
            serde_json::json!(micros.to_string()),
            serde_json::json!(nanos),
            serde_json::json!(nanos.to_string()),
        ] {
            assert_eq!(timestamp_ms(&value), Some(millis), "{value} is one instant");
        }
        // And a float stamp is not re-scaled either.
        assert_eq!(timestamp_ms(&serde_json::json!(1.796739e12)), Some(millis));
    }

    #[test]
    fn iso8601_is_understood_with_and_without_an_offset() {
        let ms = timestamp_ms(&serde_json::json!("2026-12-08T13:30:00.000Z")).expect("rfc3339");
        assert_eq!(ms, 1_796_736_600_000);
        let offset = timestamp_ms(&serde_json::json!("2026-12-08T20:30:00+07:00")).expect("offset");
        assert_eq!(offset, ms, "an offset is honoured, not ignored");
        let naive = timestamp_ms(&serde_json::json!("2026-12-08T13:30:00")).expect("naive utc");
        assert_eq!(naive, ms);
        let date_only = timestamp_ms(&serde_json::json!("2026-12-08")).expect("date");
        assert_eq!(date_only, 1_796_688_000_000);
        assert_eq!(timestamp_ms(&serde_json::json!("not a time")), None);
        assert_eq!(timestamp_ms(&serde_json::json!("")), None);
        assert_eq!(timestamp_ms(&serde_json::json!(true)), None);
    }

    #[test]
    fn numeric_strings_are_numbers() {
        assert_eq!(number(&serde_json::json!("123.45")), Some(123.45));
        assert_eq!(number(&serde_json::json!(123.45)), Some(123.45));
        assert_eq!(number(&serde_json::json!(" 7 ")), Some(7.0));
        // Non-finite in any dress is refused.
        assert_eq!(number(&serde_json::json!("NaN")), None);
        assert_eq!(number(&serde_json::json!("inf")), None);
        assert_eq!(number(&serde_json::json!("1e999")), None);
        assert_eq!(number(&serde_json::json!(null)), None);
        assert_eq!(number(&serde_json::json!("")), None);
        assert_eq!(number(&serde_json::json!({"price": 1.0})), None);
    }

    #[test]
    fn every_side_spelling_maps() {
        use TradeSide::{Buy, Sell, Unknown};
        for buy in ["buy", "BUY", "B", "b", "bid", "Bid"] {
            assert_eq!(side(Some(buy)), Buy, "{buy} is a buy");
        }
        for sell in ["sell", "SELL", "S", "s", "A", "a", "ask", "Ask"] {
            assert_eq!(side(Some(sell)), Sell, "{sell} is a sell");
        }
        for unknown in ["unknown", "n", "N", "", "cross", "  "] {
            assert_eq!(side(Some(unknown)), Unknown, "{unknown:?} is unknown");
        }
        assert_eq!(side(None), Unknown);
    }

    #[test]
    fn sane_timestamps_fall_back_to_now() {
        let now = 1_796_739_000_000;
        assert_eq!(sane_timestamp(0, now), now);
        assert_eq!(sane_timestamp(-1, now), now);
        assert_eq!(sane_timestamp(1_796_739_000_000, now), 1_796_739_000_000);
        // More than a day in the future is not a market timestamp.
        assert_eq!(sane_timestamp(now + 86_400_001, now), now);
        assert_eq!(sane_timestamp(now + 86_400_000, now), now + 86_400_000);
        // A missing value becomes now.
        assert_eq!(timestamp_or_now(None, now), now);
        assert_eq!(
            timestamp_or_now(Some(&serde_json::json!(1_796_739_000)), now),
            1_796_739_000_000
        );
    }
}
