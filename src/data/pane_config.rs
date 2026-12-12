//! Typed write path for a pane's market-data config.
//!
//! A pane's config is a `serde_json::Map` the user owns: FinTer reads it, merges single
//! keys into it, and never rewrites it wholesale (unknown keys survive every edit). Two
//! writers touch it — the pane settings popup and the Agent's `ui` actions — and they
//! used to merge raw keys independently, which is how a config could end up with a
//! `source` nothing could resolve.
//!
//! This module is the one place a market-data key is written:
//!
//! - [`validate_source`] answers whether a config's `source` names a source this build
//!   can actually serve, and says why when it does not. Both writers call it *before*
//!   writing, so an unknown feed id is reported to the caller instead of being saved and
//!   silently leaving a pane with no data.
//! - [`retain_valid_source`] is the lenient form for a whole layout that arrived from
//!   disk or from the model: it drops a `source` that no longer resolves and returns the
//!   reason, so the layout still installs and the pane falls back to its `exchange`.
//! - [`set_source`] / [`source_keys`] write `source` and, for a venue, keep the legacy
//!   `exchange` key in sync — that key is still what a feed needs to spell its symbol.
//!
//! Nothing here drops a key it did not set, and nothing here touches a credential: a
//! feed's key lives in the credential store ([`crate::data::feed_keys`]), never in a
//! layout.

use serde_json::{Map, Value};

use crate::data::source_catalog::{self, MarketSourceId};

/// Why `config`'s `source` cannot be used, or the source it names.
///
/// `Ok(None)` means the config names no source at all (a legacy layout, or a module that
/// owns no bridge), which is valid: the pane reads its `exchange` as the venue.
pub fn validate_source(config: &Map<String, Value>) -> Result<Option<MarketSourceId>, String> {
    let Some(value) = config.get(source_catalog::SOURCE_KEY) else {
        return Ok(None);
    };
    let Some(raw) = value.as_str() else {
        return Err(format!(
            "`{}` must be a string like `ccxt` or `feed:my-feed`.",
            source_catalog::SOURCE_KEY
        ));
    };
    let Some(source) = MarketSourceId::parse(raw) else {
        return Err(format!(
            "`{raw}` is not a source id; use `ccxt` or `feed:<feed_id>`."
        ));
    };
    if let MarketSourceId::Feed(id) = &source
        && !declared(id)
    {
        return Err(format!(
            "Feed `{id}` is not declared in feeds.json (declared: {}); \
             the pane keeps its previous source.",
            declared_feeds()
        ));
    }
    Ok(Some(source))
}

/// Drop a `source` that does not resolve, returning why.
///
/// Used where the config is not the caller's to reject: a saved layout or a model-built
/// tree still installs, and the pane falls back to the `exchange` it names — the same
/// degradation a saved `market_type` the venue dropped already gets.
pub fn retain_valid_source(config: &mut Map<String, Value>) -> Option<String> {
    match validate_source(config) {
        Ok(_) => None,
        Err(reason) => {
            config.remove(source_catalog::SOURCE_KEY);
            Some(reason)
        }
    }
}

/// Whether a feed id is declared right now.
///
/// Read through [`source_catalog`]'s registry, so a feed added or removed on the settings
/// page is seen without a restart ([`crate::data::feed_sources::reload`] publishes it).
pub fn declared(feed_id: &str) -> bool {
    crate::data::feed_sources::registry().get(feed_id).is_some()
}

/// The declared feed ids, for an error message: "`desk`, `desk-2`", or `none`.
fn declared_feeds() -> String {
    let ids: Vec<String> = crate::data::feed_sources::registry()
        .feeds()
        .iter()
        .map(|spec| format!("`{}`", spec.id))
        .collect();
    if ids.is_empty() {
        "none".to_string()
    } else {
        ids.join(", ")
    }
}

/// The keys that select `source` for a pane, ready to merge into its config.
///
/// One key, on purpose: the source is the provider (`ccxt`) or a declared feed, and the
/// venue is the separate `exchange` key that names the market. Choosing a source never
/// touches `exchange`, and choosing a venue never touches `source` — a feed still spells
/// its symbols through the venue.
pub fn source_keys(source: &MarketSourceId) -> Map<String, Value> {
    let mut config = Map::new();
    config.insert(
        source_catalog::SOURCE_KEY.to_string(),
        Value::String(source.as_str()),
    );
    config
}

/// Write `source` into `config`.
///
/// This is also what rewrites the legacy `venue:<adapter>` spelling: reading it yields
/// [`MarketSourceId::Ccxt`] ([`MarketSourceId::parse`]) and writing it stores `ccxt`.
pub fn set_source(config: &mut Map<String, Value>, source: &MarketSourceId) {
    config.extend(source_keys(source));
}

/// Write an interval under both spellings a chart pane reads.
///
/// Older FinTer layouts used `timeframe`, web layouts use `interval`, and the chart reads
/// `interval` first — so writing one alone leaves the file saying two different things.
/// This is the pane popup's Timeframe section and the Agent's `update_config` sharing one
/// rule.
pub fn set_timeframe(config: &mut Map<String, Value>, timeframe: &str) {
    let timeframe = timeframe.trim();
    if timeframe.is_empty() {
        return;
    }
    config.insert("interval".to_string(), Value::String(timeframe.to_string()));
    config.insert(
        "timeframe".to_string(),
        Value::String(timeframe.to_string()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::feed_sources::with_test_feeds_file;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("an object")
    }

    fn feed_file() -> &'static str {
        r#"{"feeds":[{"id":"desk","label":"Desk Feed","kind":"ws","url":"wss://feed.example/stream","channels":["ticker","ohlcv"]}]}"#
    }

    #[test]
    fn a_config_without_a_source_is_valid_and_names_nothing() {
        assert_eq!(
            validate_source(&map(json!({"exchange": "binance"}))),
            Ok(None)
        );
    }

    #[test]
    fn a_declared_feed_and_any_venue_validate() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file()).expect("feed file");
            crate::data::feed_sources::reload();

            assert_eq!(
                validate_source(&map(json!({"source": "feed:desk"}))),
                Ok(Some(MarketSourceId::feed("desk")))
            );
            assert_eq!(
                validate_source(&map(json!({"source": "ccxt"}))),
                Ok(Some(MarketSourceId::Ccxt))
            );
        });
    }

    #[test]
    fn an_unknown_feed_is_reported_rather_than_written() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file()).expect("feed file");
            crate::data::feed_sources::reload();

            let error = validate_source(&map(json!({"source": "feed:gone"})))
                .expect_err("an undeclared feed must be refused");
            assert!(error.contains("gone"), "{error}");
            assert!(
                error.contains("`desk`"),
                "the message lists what is declared: {error}"
            );
            // Nothing to list reads as `none`, not as an empty sentence.
            std::fs::write(path, r#"{"feeds":[]}"#).expect("empty feed file");
            crate::data::feed_sources::reload();
            let error = validate_source(&map(json!({"source": "feed:gone"})))
                .expect_err("an undeclared feed must be refused");
            assert!(error.contains("none"), "{error}");
        });
    }

    #[test]
    fn a_source_that_is_not_an_id_says_what_an_id_looks_like() {
        for config in [
            map(json!({"source": "binance"})),
            map(json!({"source": ""})),
            map(json!({"source": 7})),
        ] {
            let error = validate_source(&config).expect_err("an unparseable source is refused");
            assert!(error.contains("ccxt") || error.contains("feed:"), "{error}");
        }
    }

    #[test]
    fn an_unresolvable_source_is_dropped_and_explained() {
        with_test_feeds_file(|path| {
            std::fs::write(path, r#"{"feeds":[]}"#).expect("empty feed file");
            crate::data::feed_sources::reload();

            let mut config = map(json!({"source": "feed:gone", "symbol": "BTC/USDT"}));
            let reason = retain_valid_source(&mut config).expect("a reason");
            assert!(reason.contains("gone"), "{reason}");
            assert!(config.get(source_catalog::SOURCE_KEY).is_none());
            // Everything else in the layout is untouched.
            assert_eq!(config["symbol"], json!("BTC/USDT"));

            // A valid source is left exactly as it was.
            let mut valid = map(json!({"source": "ccxt"}));
            assert_eq!(retain_valid_source(&mut valid), None);
            assert_eq!(valid["source"], json!("ccxt"));
        });
    }

    #[test]
    fn selecting_the_provider_leaves_the_market_untouched() {
        let mut config = map(json!({"exchange": "binance", "symbol": "BTC/USDT"}));
        set_source(&mut config, &MarketSourceId::ccxt());
        assert_eq!(config["source"], json!("ccxt"));
        assert_eq!(
            config["exchange"],
            json!("binance"),
            "the venue is the market's identity, not part of the source"
        );
        assert_eq!(config["symbol"], json!("BTC/USDT"));
    }

    #[test]
    fn selecting_a_feed_keeps_the_venue_it_spells_its_symbols_with() {
        let mut config = map(json!({"exchange": "binanceusdm", "market_type": "swap"}));
        set_source(&mut config, &MarketSourceId::feed("desk"));
        assert_eq!(config["source"], json!("feed:desk"));
        assert_eq!(
            config["exchange"],
            json!("binanceusdm"),
            "a feed is a transport, so the vendor vocabulary keeps its venue"
        );
        assert_eq!(config["market_type"], json!("swap"));
    }

    /// A layout written by the build that modelled one source per venue is valid as it
    /// stands, and the next write stores the provider's own spelling.
    #[test]
    fn a_legacy_venue_source_is_kept_until_it_is_rewritten() {
        with_test_feeds_file(|path| {
            std::fs::write(path, r#"{"feeds":[]}"#).expect("empty feed file");
            crate::data::feed_sources::reload();

            let mut config = map(json!({"source": "venue:bybit", "exchange": "bybit"}));
            // Readable: it means the provider, so it is not dropped as unresolvable.
            assert_eq!(validate_source(&config), Ok(Some(MarketSourceId::Ccxt)));
            assert_eq!(retain_valid_source(&mut config), None);
            assert_eq!(config["source"], json!("venue:bybit"), "kept verbatim");

            // Written: the persisted vocabulary is the provider's own.
            set_source(&mut config, &MarketSourceId::ccxt());
            assert_eq!(config["source"], json!("ccxt"));
        });
    }

    #[test]
    fn an_interval_is_written_under_both_spellings() {
        let mut config = map(json!({}));
        set_timeframe(&mut config, "15m");
        assert_eq!(config["interval"], json!("15m"));
        assert_eq!(config["timeframe"], json!("15m"));

        // An empty interval is not a selection: nothing is written.
        let mut untouched = map(json!({"interval": "1h"}));
        set_timeframe(&mut untouched, "  ");
        assert_eq!(untouched["interval"], json!("1h"));
        assert!(untouched.get("timeframe").is_none());
    }
}
