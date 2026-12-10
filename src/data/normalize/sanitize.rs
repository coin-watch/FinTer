//! The validation every format shares.
//!
//! A feed is *trusted configuration* and *untrusted data*. Whatever a vendor says,
//! the numbers that reach a pane must be finite, a price must be positive, a size
//! must not be negative, and a frame must not be able to make FinTer allocate. Those
//! rules used to live beside the `native` decoder; they live here so a ccxt body, a
//! Polygon aggregate and a mapped row are held to exactly the same ones — the pane
//! cannot tell which vendor answered because the checks are literally the same code.
//!
//! The caps keep their original values (they are what the README documents):
//! [`MAX_LEVELS_PER_SIDE`] levels per book side, [`MAX_TICKS_PER_FRAME`] items per
//! tick frame, [`MAX_CANDLES_PER_FRAME`] candles per frame.

use crate::data::models::OhlcvCandle;
use crate::data::orderbook::{OrderBook, PriceLevel};
use crate::data::tick::UnifiedTick;

use super::units;

/// Levels kept per book side.
pub(crate) const MAX_LEVELS_PER_SIDE: usize = 1_000;

/// Items accepted from one frame, per tick channel.
pub(crate) const MAX_TICKS_PER_FRAME: usize = 500;

/// Candles accepted from one frame.
pub(crate) const MAX_CANDLES_PER_FRAME: usize = 5_000;

/// Validate a decoded tick: finite positive price, finite non-negative size.
///
/// 24-hour statistics are optional and are dropped when they are not usable, so a
/// ticker with a `NaN` high still paints a price instead of disappearing.
pub(crate) fn tick(mut tick: UnifiedTick) -> Option<UnifiedTick> {
    if !tick.price.is_finite() || tick.price <= 0.0 {
        return None;
    }
    if !tick.amount.is_finite() || tick.amount < 0.0 {
        return None;
    }
    tick.timestamp_ms = units::sane_timestamp(tick.timestamp_ms, units::now_ms());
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

/// Validate one fill.
///
/// A trade is a tick that moved size, so a zero-size print is not a fill and never
/// reaches the tape. Tickers keep [`tick`]'s more permissive rule because a ticker
/// body has no amount of its own.
pub(crate) fn trade(fill: UnifiedTick) -> Option<UnifiedTick> {
    if fill.amount <= 0.0 {
        return None;
    }
    tick(fill)
}

/// Validate one candle: finite positive prices, non-negative volume, real stamp.
///
/// The timestamp is normalised to milliseconds on the way through, so a vendor that
/// counts seconds cannot shift the whole chart.
pub(crate) fn candle(mut candle: OhlcvCandle) -> Option<OhlcvCandle> {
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
    let timestamp = units::to_millis(candle.timestamp);
    if timestamp <= 0 {
        return None;
    }
    candle.timestamp = timestamp;
    Some(candle)
}

/// One level, or `None` when either side of it is unusable.
///
/// `allow_zero` keeps zero-quantity levels, which a delta uses to delete a price
/// level. A malformed level is dropped, never defaulted.
pub(crate) fn level(price: f64, quantity: f64, allow_zero: bool) -> Option<PriceLevel> {
    if !price.is_finite() || price <= 0.0 || !quantity.is_finite() {
        return None;
    }
    if quantity < 0.0 || (!allow_zero && quantity == 0.0) {
        return None;
    }
    Some(PriceLevel::new(price, quantity))
}

/// Sort a side best-first and cap it.
pub(crate) fn sort_side(side: &mut [PriceLevel], descending: bool) {
    side.sort_by(|a, b| {
        if descending {
            b.price.total_cmp(&a.price)
        } else {
            a.price.total_cmp(&b.price)
        }
    });
}

/// Sort a side best-first by price, then drop duplicate prices keeping the last.
///
/// Vendors repeat a level in one message often enough that a raw append would draw
/// the same row twice; dedupe happens here so no decoder has to remember it.
pub(crate) fn sort_and_dedupe(side: &mut Vec<PriceLevel>, descending: bool) {
    sort_side(side, descending);
    // Stable sort first, so the *last* update for a price is the one that survives.
    side.dedup_by(|later, earlier| {
        if later.price == earlier.price {
            earlier.quantity = later.quantity;
            true
        } else {
            false
        }
    });
    if side.len() > MAX_LEVELS_PER_SIDE {
        side.truncate(MAX_LEVELS_PER_SIDE);
    }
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

/// A complete book from two decoded sides, or `None` when both are empty.
///
/// The sides are sorted best-first and deduped, and the timestamp is clamped so a
/// vendor clock skew cannot pin a book to the year 3000.
pub(crate) fn book(
    exchange: &str,
    symbol: &str,
    mut bids: Vec<PriceLevel>,
    mut asks: Vec<PriceLevel>,
    timestamp_ms: i64,
    nonce: Option<u64>,
) -> Option<OrderBook> {
    sort_and_dedupe(&mut bids, true);
    sort_and_dedupe(&mut asks, false);
    if bids.is_empty() && asks.is_empty() {
        return None;
    }
    let mut book = OrderBook::new(
        exchange,
        symbol,
        bids,
        asks,
        units::sane_timestamp(timestamp_ms, units::now_ms()),
    );
    book.nonce = nonce;
    Some(book)
}

/// Cap a JSON array at `cap` items, borrowing rather than cloning.
pub(crate) fn capped(items: &[serde_json::Value], cap: usize) -> &[serde_json::Value] {
    let end = items.len().min(cap);
    &items[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::data::tick::TradeSide;

    fn level_at(price: f64, quantity: f64) -> PriceLevel {
        PriceLevel::new(price, quantity)
    }

    #[test]
    fn ticks_need_a_real_price_and_a_non_negative_size() {
        let base = || UnifiedTick::new("binance", "BTC/USDT", 1.0, 1.0, TradeSide::Unknown, 1);
        assert!(tick(base()).is_some());
        for broken in [
            UnifiedTick::new("binance", "BTC/USDT", 0.0, 1.0, TradeSide::Unknown, 1),
            UnifiedTick::new("binance", "BTC/USDT", -1.0, 1.0, TradeSide::Unknown, 1),
            UnifiedTick::new("binance", "BTC/USDT", f64::NAN, 1.0, TradeSide::Unknown, 1),
            // `-0.0` is not a price: a signed zero compares `<= 0.0` and must be
            // refused, or a vendor's `-0.00` would publish a zero price as a real one.
            UnifiedTick::new("binance", "BTC/USDT", -0.0, 1.0, TradeSide::Unknown, 1),
            UnifiedTick::new(
                "binance",
                "BTC/USDT",
                f64::INFINITY,
                1.0,
                TradeSide::Unknown,
                1,
            ),
            UnifiedTick::new("binance", "BTC/USDT", 1.0, -1.0, TradeSide::Unknown, 1),
            UnifiedTick::new("binance", "BTC/USDT", 1.0, f64::NAN, TradeSide::Unknown, 1),
            UnifiedTick::new(
                "binance",
                "BTC/USDT",
                1.0,
                f64::INFINITY,
                TradeSide::Unknown,
                1,
            ),
        ] {
            assert!(tick(broken).is_none(), "unusable numbers are refused");
        }
    }

    #[test]
    fn a_zero_size_print_is_not_a_fill() {
        let fill = |amount: f64| {
            UnifiedTick::new(
                "binance",
                "BTC/USDT",
                1.0,
                amount,
                TradeSide::Buy,
                1_796_739_000_000,
            )
        };
        assert!(trade(fill(1.0)).is_some());
        // No size moved, so nothing printed: a zero (or signed zero) size never reaches
        // the tape, while a ticker keeps the permissive rule because it has no size.
        for empty in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(trade(fill(empty)).is_none(), "{empty} is not a print");
        }
        assert!(tick(fill(0.0)).is_some(), "a ticker is not a fill");
    }

    #[test]
    fn candles_need_real_prices_and_a_stamp() {
        let good = OhlcvCandle {
            timestamp: 1_796_739_000,
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 1.0,
        };
        let normalised = candle(good.clone()).expect("candle");
        assert_eq!(normalised.timestamp, 1_796_739_000_000, "seconds scaled");
        for broken in [
            OhlcvCandle { open: 0.0, ..good },
            OhlcvCandle {
                high: f64::NAN,
                ..good
            },
            OhlcvCandle {
                volume: -1.0,
                ..good
            },
            OhlcvCandle {
                timestamp: 0,
                ..good
            },
            OhlcvCandle {
                close: -0.0,
                ..good
            },
            OhlcvCandle {
                volume: f64::NAN,
                ..good
            },
        ] {
            assert!(candle(broken).is_none());
        }
    }

    #[test]
    fn levels_reject_junk_and_keep_zero_only_for_deltas() {
        assert_eq!(level(100.0, 1.0, false), Some(level_at(100.0, 1.0)));
        assert_eq!(level(0.0, 1.0, false), None);
        assert_eq!(level(-1.0, 1.0, false), None);
        assert_eq!(level(100.0, -1.0, true), None);
        assert_eq!(level(100.0, f64::NAN, true), None);
        assert_eq!(level(100.0, 0.0, false), None);
        assert_eq!(level(100.0, 0.0, true), Some(level_at(100.0, 0.0)));
        // A signed zero is zero: refused as a price, and refused as a size that a
        // snapshot claims is a level.
        assert_eq!(level(-0.0, 1.0, false), None);
        assert_eq!(level(-0.0, 1.0, true), None);
        assert_eq!(level(100.0, -0.0, false), None);
        assert_eq!(level(f64::INFINITY, 1.0, false), None);
        assert_eq!(level(100.0, f64::INFINITY, false), None);
    }

    #[test]
    fn sides_are_sorted_deduped_and_capped() {
        let mut bids = vec![
            level_at(100.0, 1.0),
            level_at(102.0, 1.0),
            level_at(100.0, 5.0),
        ];
        sort_and_dedupe(&mut bids, true);
        assert_eq!(
            bids.iter()
                .map(|level| (level.price, level.quantity))
                .collect::<Vec<_>>(),
            vec![(102.0, 1.0), (100.0, 5.0)],
            "best first, and the later update for a price wins"
        );

        let mut deep: Vec<PriceLevel> = (1..=(MAX_LEVELS_PER_SIDE as i32 + 40))
            .map(|index| level_at(index as f64, 1.0))
            .collect();
        sort_and_dedupe(&mut deep, false);
        assert_eq!(deep.len(), MAX_LEVELS_PER_SIDE);
        assert_eq!(deep[0].price, 1.0, "best ask first after the cap");
    }

    #[test]
    fn a_book_needs_at_least_one_side() {
        assert!(book("binance", "BTC/USDT", Vec::new(), Vec::new(), 1, None).is_none());
        let book = book(
            "binance",
            "BTC/USDT",
            vec![level_at(100.0, 1.0)],
            vec![level_at(101.0, 1.0)],
            1_796_739_000_000,
            Some(7),
        )
        .expect("book");
        assert_eq!(book.best_bid(), Some(100.0));
        assert_eq!(book.best_ask(), Some(101.0));
        assert_eq!(book.nonce, Some(7));
    }
}
