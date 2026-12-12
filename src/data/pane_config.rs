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
//! - [`set_source`] / [`source_keys`] write `source` alone: the venue is the separate
//!   `exchange` key, and a feed still spells its symbols through it.
//! - [`reconcile_source`] is the reverse direction, and the reason a source change is not
//!   just one key: a feed publishes its own universe (venue, product, symbols, intervals),
//!   so moving a pane onto it has to carry `exchange`/`market_type`/`symbol`/`interval`
//!   with it — or the pane would ask for an instrument the source cannot serve. It is a
//!   pure function over a config, so the popup, the Agent and a test all see the same rule,
//!   and it returns the sentences describing what it changed instead of writing silently.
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

/// What changing a pane's source has to rewrite, and why.
///
/// Empty `config` means the pane already names a combination the new source serves, so a
/// source change is a one-key edit. Every key in `config` is one that genuinely differs —
/// the caller merges them into the pane's own config, which keeps everything else,
/// unknown keys included.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceChange {
    /// The keys to merge, and nothing else.
    pub config: Map<String, Value>,
    /// One short sentence per adjustment, in the order they were made, e.g.
    /// `venue → Databento GLBX`. The popup shows them; the Agent puts them in a receipt.
    pub notes: Vec<String>,
}

impl SourceChange {
    /// True when the pane's config already fits the source.
    pub fn is_unchanged(&self) -> bool {
        self.config.is_empty()
    }
}

/// The `exchange`/`market_type`/`symbol`/`interval` a pane must hold to work on `source`.
///
/// The rule, in order, and only for values the source *cannot* serve:
///
/// 1. **venue** — a feed that declares one fixes it; otherwise the pane's venue stays when
///    the source offers it, and falls back to the first one it does offer;
/// 2. **product** — a feed that declares one fixes it; otherwise the pane's family stays
///    when the source offers it for this module, and falls back to the first offered;
/// 3. **symbol** — a feed that declares symbols keeps the pane's when it is one of them and
///    falls back to the first otherwise; the provider keeps the pane's symbol unless its
///    catalogue has loaded and does not list it (an empty catalogue never rewrites one);
/// 4. **interval** — only a feed with a `timeframe` map can refuse one, and then the pane
///    takes the first key the feed declares.
///
/// A feed the file no longer declares reconciles as the provider, which is what the pane
/// will actually read ([`source_catalog::resolve`]).
pub fn reconcile_source(
    config: &Map<String, Value>,
    source: &MarketSourceId,
    module: crate::data::products::ModuleKind,
) -> SourceChange {
    let mut change = SourceChange::default();
    let current = |key: &str| -> String {
        config
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let source_id = Some(source);

    // 1. Venue.
    let offered_exchanges = source_catalog::exchanges_for(source_id);
    let current_exchange = current(source_catalog::LEGACY_EXCHANGE_KEY);
    let exchange = if offered_exchanges
        .iter()
        .any(|option| option.value.eq_ignore_ascii_case(&current_exchange))
    {
        current_exchange
    } else {
        offered_exchanges
            .first()
            .map(|option| option.value.clone())
            .unwrap_or(current_exchange)
    };
    if !exchange.is_empty() && exchange != current(source_catalog::LEGACY_EXCHANGE_KEY) {
        change.config.insert(
            source_catalog::LEGACY_EXCHANGE_KEY.to_string(),
            Value::String(exchange.clone()),
        );
        change.notes.push(format!("venue → {exchange}"));
    }

    // 2. Product.
    let offered_products = source_catalog::products_for(source_id, &exchange, module);
    let current_market = crate::data::trade_store::DeskMarket::from_str(&current("market_type"));
    let market = if offered_products
        .iter()
        .any(|option| option.value == current_market.as_str())
    {
        current_market
    } else {
        offered_products
            .first()
            .map(|option| crate::data::trade_store::DeskMarket::from_str(&option.value))
            .unwrap_or(current_market)
    };
    if market != current_market {
        change.config.insert(
            "market_type".to_string(),
            Value::String(market.as_str().to_string()),
        );
        change.notes.push(format!("product → {}", market.as_str()));
    }

    // 3. Symbol.
    let current_symbol = current("symbol");
    let offered_symbols =
        source_catalog::symbols_for(source_id, &exchange, market, &current_symbol);
    if !offered_symbols.is_empty()
        && !offered_symbols
            .iter()
            .any(|option| option.value.eq_ignore_ascii_case(&current_symbol))
    {
        let symbol = offered_symbols[0].value.clone();
        change
            .config
            .insert("symbol".to_string(), Value::String(symbol.clone()));
        change.notes.push(format!("symbol → {symbol}"));
    }

    // 4. Interval, only where the source declares a vocabulary.
    if let Some(declared) = source_catalog::declared_timeframes(source_id) {
        let current_interval = {
            let interval = current("interval");
            if interval.is_empty() {
                current("timeframe")
            } else {
                interval
            }
        };
        if !declared
            .iter()
            .any(|timeframe| *timeframe == current_interval)
            && let Some(first) = declared.first()
        {
            set_timeframe(&mut change.config, first);
            change.notes.push(format!("interval → {first}"));
        }
    }

    change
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

    /// A feed that publishes its whole universe: vendor venue, futures, two symbols, two
    /// intervals.
    fn universe_feed_file() -> &'static str {
        r#"{"feeds":[{"id":"vendor","label":"Vendor","kind":"ws","url":"wss://feed.example/s",
            "channels":["ticker","trades","orderbook"],"venue":"databento-glbx",
            "product":"future","symbols":["ES/USD","NQ/USD"],
            "timeframe":{"1m":"1","1h":"60"}}]}"#
    }

    #[test]
    fn a_source_change_keeps_what_the_source_can_serve() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            crate::data::feed_sources::reload();

            // Already on the feed's venue, family, first symbol and first interval: the
            // rule rewrites nothing at all.
            let config = map(json!({
                "exchange": "databento-glbx",
                "market_type": "futures",
                "symbol": "ES/USD",
                "interval": "1m",
                "timeframe": "1m",
                "note": "an unknown key FinTer must never drop",
            }));
            let change = reconcile_source(
                &config,
                &MarketSourceId::feed("vendor"),
                crate::data::products::ModuleKind::Chart,
            );
            assert!(change.is_unchanged(), "{change:?}");
            assert!(change.notes.is_empty());
        });
    }

    #[test]
    fn a_source_change_replaces_what_the_source_cannot_serve() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            crate::data::feed_sources::reload();

            // A binance spot pane moved onto a Databento futures feed: venue, family,
            // symbol and interval all have to follow, and each one is reported.
            let config = map(json!({
                "exchange": "binance",
                "market_type": "spot",
                "symbol": "BTC/USDT",
                "interval": "5m",
                "timeframe": "5m",
            }));
            let change = reconcile_source(
                &config,
                &MarketSourceId::feed("vendor"),
                crate::data::products::ModuleKind::Chart,
            );
            assert_eq!(change.config["exchange"], json!("databento-glbx"));
            assert_eq!(change.config["market_type"], json!("futures"));
            assert_eq!(change.config["symbol"], json!("ES/USD"));
            assert_eq!(change.config["interval"], json!("1m"));
            assert_eq!(change.config["timeframe"], json!("1m"));
            assert_eq!(
                change.notes,
                vec![
                    "venue → databento-glbx",
                    "product → futures",
                    "symbol → ES/USD",
                    "interval → 1m",
                ]
            );
        });
    }

    #[test]
    fn a_symbol_inside_the_feed_but_not_first_is_left_alone() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            crate::data::feed_sources::reload();

            // The second declared instrument is as valid as the first: only a symbol the
            // feed does not carry is replaced.
            let config = map(json!({
                "exchange": "databento-glbx",
                "market_type": "futures",
                "symbol": "NQ/USD",
                "interval": "1h",
            }));
            let change = reconcile_source(
                &config,
                &MarketSourceId::feed("vendor"),
                crate::data::products::ModuleKind::Chart,
            );
            assert!(change.is_unchanged(), "{change:?}");
        });
    }

    #[test]
    fn a_removed_feed_reconciles_as_the_provider() {
        with_test_feeds_file(|path| {
            std::fs::write(path, r#"{"feeds":[]}"#).expect("empty feed file");
            crate::data::feed_sources::reload();

            // The pane names a feed nothing declares, so it reads ccxt: a vendor venue it
            // cannot reach is replaced by a venue the provider does reach, and the pane
            // keeps its family and symbol.
            let config = map(json!({
                "exchange": "databento-glbx",
                "market_type": "spot",
                "symbol": "BTC/USDT",
            }));
            let change = reconcile_source(
                &config,
                &MarketSourceId::feed("gone"),
                crate::data::products::ModuleKind::Chart,
            );
            assert_ne!(change.config["exchange"], json!("databento-glbx"));
            assert!(
                change.notes.iter().any(|note| note.starts_with("venue → ")),
                "{change:?}"
            );
            assert_eq!(change.config.get("market_type"), None, "spot is offered");
            assert_eq!(change.config.get("symbol"), None, "the pane keeps its pair");
        });
    }

    #[test]
    fn switching_back_to_the_provider_keeps_a_reachable_market() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            crate::data::feed_sources::reload();

            // A feed pane returning to ccxt: the vendor venue is not one the provider
            // reaches, so it lands on a venue it does, and its family follows that venue.
            let config = map(json!({
                "exchange": "databento-glbx",
                "market_type": "futures",
                "symbol": "NQ/USD",
            }));
            let change = reconcile_source(
                &config,
                &MarketSourceId::Ccxt,
                crate::data::products::ModuleKind::Chart,
            );
            assert_ne!(change.config["exchange"], json!("databento-glbx"));
            assert_eq!(change.config["market_type"], json!("spot"));
            // The symbol is *not* rewritten here: no catalogue has loaded in a test
            // process, so the provider's list is the pane's own pair plus the bootstrap,
            // and guessing a pair from an offline venue is worse than keeping the user's.
            // A loaded catalogue is what makes a provider symbol invalid (the empty case
            // above covers the feed side).
            assert_eq!(change.config.get("symbol"), None, "{change:?}");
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
