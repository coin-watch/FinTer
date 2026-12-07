//! Validation and construction helpers for Agent-driven dashboards.
//!
//! The model is good at choosing modules but unreliable at producing a correct
//! binary pane tree. This module is the safety layer between the two: it
//! normalises module aliases and market config, clamps unsafe split ratios,
//! and builds known-good presets.

use serde_json::{Map, Value, json};

use crate::data::pane_tree::{Axis, ModuleData, PaneNode};

/// Supported module types, in the order the selector shows them.
///
/// Derived from [`crate::data::products::PANE_MODULES`] so the popup and this
/// inventory cannot disagree; `empty` is the placeholder a pane starts with, not
/// a module.
pub fn module_types() -> Vec<&'static str> {
    crate::data::products::PANE_MODULES
        .iter()
        .map(|module| module.id())
        .chain(["empty"])
        .collect()
}

/// Presets that are safe to hand to a user without further editing.
pub const PRESETS: &[&str] = &["trading", "analysis", "monitoring", "execution", "minimal"];

pub const MAX_PANES: usize = 12;
pub const MAX_DEPTH: usize = 8;
pub const MIN_RATIO: f32 = 0.1;
pub const MAX_RATIO: f32 = 0.9;

/// Canonical module id for a model-supplied name.
pub fn normalize_module_type(raw: &str) -> String {
    let value = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    match value.as_str() {
        "chart" | "kline" | "k_line" | "candles" | "candlestick" | "candle" => "chart",
        "ticker" | "price" | "priceticker" | "price_ticker" => "ticker",
        "orderbook" | "order_book" | "book" | "depth" => "orderbook",
        "trades" | "trade" | "tape" | "tape_panel" => "trades",
        "watchlist" | "watch_list" | "symbols" | "markets" => "watchlist",
        "positions" | "position" | "portfolio" => "positions",
        "execution" | "trade_desk" | "tradedesk" | "order_entry" => "execution",
        "marketcap" | "market_cap" | "marketcap_panel" | "market_cap_panel" => "marketcap",
        "newsfeed" | "news_feed" | "news" => "newsfeed",
        "time" | "clock" | "clocks" => "time",
        "feargreed" | "fear_greed" | "fear_and_greed" | "sentiment" => "feargreed",
        "empty" | "none" | "blank" | "placeholder" => "empty",
        _ => "empty",
    }
    .to_string()
}

pub fn is_market_module(module_type: &str) -> bool {
    matches!(
        module_type,
        "chart" | "ticker" | "orderbook" | "trades" | "watchlist" | "positions" | "execution"
    )
}

fn string_field(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Best available market context from the current dashboard.
pub fn infer_base_config(tree: &PaneNode) -> Value {
    let mut fallback = json!({
        "exchange": "binance",
        "symbol": "BTC/USDT",
        "timeframe": "1h",
        "interval": "1h"
    });

    let mut chart_config: Option<Value> = None;
    let mut market_config: Option<Value> = None;
    collect_market_configs(tree, &mut chart_config, &mut market_config);

    let source = chart_config.or(market_config);
    if let Some(source) = source {
        if let Some(object) = fallback.as_object_mut() {
            for key in ["exchange", "symbol", "timeframe", "interval", "type"] {
                if let Some(value) = source.get(key) {
                    object.insert(key.to_string(), value.clone());
                }
            }
        }
    }

    let exchange = string_field(&fallback, "exchange").unwrap_or_else(|| "binance".into());
    let symbol = string_field(&fallback, "symbol").unwrap_or_else(|| "BTC/USDT".into());
    let timeframe = string_field(&fallback, "timeframe")
        .or_else(|| string_field(&fallback, "interval"))
        .unwrap_or_else(|| "1h".into());
    json!({
        "exchange": exchange,
        "symbol": symbol,
        "timeframe": timeframe,
        "interval": timeframe,
    })
}

fn collect_market_configs(node: &PaneNode, chart: &mut Option<Value>, market: &mut Option<Value>) {
    match node {
        PaneNode::Pane { data, .. } => {
            let kind = data
                .module_type
                .as_deref()
                .map(normalize_module_type)
                .unwrap_or_else(|| "empty".into());
            if !data.config.is_object() {
                return;
            }
            if kind == "chart" && chart.is_none() {
                *chart = Some(data.config.clone());
            } else if is_market_module(&kind) && market.is_none() {
                *market = Some(data.config.clone());
            }
        }
        PaneNode::Split { a, b, .. } => {
            collect_market_configs(a, chart, market);
            collect_market_configs(b, chart, market);
        }
    }
}

/// Market config for a module: base context, then explicit overrides.
pub fn config_for(module_type: &str, base: &Value, overrides: &Value) -> Value {
    if matches!(
        module_type,
        "empty" | "time" | "feargreed" | "marketcap" | "newsfeed"
    ) {
        return if overrides.is_object() {
            overrides.clone()
        } else {
            json!({})
        };
    }

    let mut out = Map::new();
    for key in ["exchange", "symbol", "timeframe", "interval", "type"] {
        if let Some(value) = base.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    if let Some(object) = overrides.as_object() {
        for (key, value) in object {
            out.insert(key.clone(), value.clone());
        }
    }

    if !out.contains_key("exchange") {
        out.insert("exchange".into(), json!("binance"));
    }
    if !out.contains_key("symbol") {
        out.insert("symbol".into(), json!("BTC/USDT"));
    }

    if module_type == "chart" {
        let timeframe = out
            .get("timeframe")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                out.get("interval")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "1h".into());
        out.insert("timeframe".into(), json!(timeframe));
        out.insert("interval".into(), json!(timeframe));
    }

    Value::Object(out)
}

fn normalize_pane_data(data: &mut ModuleData, base: &Value) {
    let kind = normalize_module_type(data.module_type.as_deref().unwrap_or("empty"));
    if !data.config.is_object() {
        data.config = json!({});
    }
    data.config = config_for(&kind, base, &data.config);
    data.module_type = Some(kind);
}

fn dedupe_ids(node: &mut PaneNode, seen: &mut std::collections::HashSet<String>) {
    match node {
        PaneNode::Pane { id, .. } => {
            if id.trim().is_empty() || !seen.insert(id.clone()) {
                *id = PaneNode::generate_id();
                seen.insert(id.clone());
            }
        }
        PaneNode::Split { id, a, b, .. } => {
            if id.trim().is_empty() || !seen.insert(id.clone()) {
                *id = PaneNode::generate_id();
                seen.insert(id.clone());
            }
            dedupe_ids(a, seen);
            dedupe_ids(b, seen);
        }
    }
}

fn clamp_ratios(node: &mut PaneNode) {
    if let PaneNode::Split { ratio, a, b, .. } = node {
        *ratio = if ratio.is_finite() {
            ratio.clamp(MIN_RATIO, MAX_RATIO)
        } else {
            0.5
        };
        clamp_ratios(a);
        clamp_ratios(b);
    }
}

fn normalize_panes(node: &mut PaneNode, base: &Value) {
    match node {
        PaneNode::Pane { data, .. } => normalize_pane_data(data, base),
        PaneNode::Split { a, b, .. } => {
            normalize_panes(a, base);
            normalize_panes(b, base);
        }
    }
}

fn tree_stats(node: &PaneNode, depth: usize, panes: &mut usize, max_depth: &mut usize) {
    match node {
        PaneNode::Pane { .. } => {
            *panes += 1;
            *max_depth = (*max_depth).max(depth);
        }
        PaneNode::Split { a, b, .. } => {
            *max_depth = (*max_depth).max(depth);
            tree_stats(a, depth + 1, panes, max_depth);
            tree_stats(b, depth + 1, panes, max_depth);
        }
    }
}

/// Validate and normalise a model-built tree before it is installed.
pub fn normalize_layout(tree: &mut PaneNode, base: &Value) -> Result<(), String> {
    let mut panes = 0;
    let mut depth = 0;
    tree_stats(tree, 0, &mut panes, &mut depth);

    if panes == 0 {
        return Err("Layout has no panes.".into());
    }
    if panes > MAX_PANES {
        return Err(format!(
            "Layout has {panes} panes; the maximum is {MAX_PANES}. Use a preset or fewer splits."
        ));
    }
    if depth > MAX_DEPTH {
        return Err(format!(
            "Layout is nested {depth} levels deep; the maximum is {MAX_DEPTH}. Use a preset or a flatter tree."
        ));
    }

    let mut seen = std::collections::HashSet::new();
    dedupe_ids(tree, &mut seen);
    clamp_ratios(tree);
    normalize_panes(tree, base);
    Ok(())
}

fn pane_entries<'a>(node: &'a PaneNode, out: &mut Vec<(&'a String, &'a ModuleData)>) {
    match node {
        PaneNode::Pane { id, data } => out.push((id, data)),
        PaneNode::Split { a, b, .. } => {
            pane_entries(a, out);
            pane_entries(b, out);
        }
    }
}

pub fn find_pane(tree: &PaneNode, id: &str) -> Option<ModuleData> {
    let mut entries = Vec::new();
    pane_entries(tree, &mut entries);
    entries
        .into_iter()
        .find(|(pane_id, _)| pane_id.as_str() == id)
        .map(|(_, data)| data.clone())
}

fn pane(kind: &str, base: &Value, overrides: &Value) -> PaneNode {
    PaneNode::Pane {
        id: PaneNode::generate_id(),
        data: ModuleData {
            module_type: Some(kind.to_string()),
            config: config_for(kind, base, overrides),
        },
    }
}

fn split(axis: Axis, ratio: f32, a: PaneNode, b: PaneNode) -> PaneNode {
    PaneNode::Split {
        id: PaneNode::generate_id(),
        axis,
        ratio,
        a: Box::new(a),
        b: Box::new(b),
    }
}

fn h(ratio: f32, a: PaneNode, b: PaneNode) -> PaneNode {
    split(Axis::Horizontal, ratio, a, b)
}

fn v(ratio: f32, a: PaneNode, b: PaneNode) -> PaneNode {
    split(Axis::Vertical, ratio, a, b)
}

/// Build a known-good layout.
pub fn build_preset(name: &str, base: &Value, overrides: &Value) -> Result<PaneNode, String> {
    let preset = name.trim().to_ascii_lowercase();
    let chart = || pane("chart", base, overrides);
    let ticker = || pane("ticker", base, overrides);
    let book = || pane("orderbook", base, overrides);
    let trades = || pane("trades", base, overrides);
    let watchlist = || pane("watchlist", base, overrides);
    let positions = || pane("positions", base, overrides);
    let execution = || pane("execution", base, overrides);
    let news = || pane("newsfeed", base, overrides);
    let feargreed = || pane("feargreed", base, overrides);

    let tree = match preset.as_str() {
        "trading" => v(
            0.72,
            h(0.68, chart(), h(0.5, book(), trades())),
            h(0.5, watchlist(), positions()),
        ),
        "analysis" => v(0.7, chart(), h(0.5, watchlist(), book())),
        "monitoring" => v(
            0.7,
            h(0.5, watchlist(), ticker()),
            h(0.55, chart(), h(0.5, news(), feargreed())),
        ),
        "execution" => v(
            0.7,
            h(0.62, chart(), v(0.5, book(), positions())),
            h(0.5, execution(), ticker()),
        ),
        "minimal" => v(0.75, chart(), ticker()),
        // A preset name supplied by the model but unknown here: build the
        // default trading terminal rather than returning an unusable layout.
        "default" | "" => v(
            0.72,
            h(0.68, chart(), h(0.5, book(), trades())),
            h(0.5, watchlist(), positions()),
        ),
        other => {
            return Err(format!(
                "Unknown preset '{other}'. Use one of: {}.",
                PRESETS.join(", ")
            ));
        }
    };
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Value {
        json!({"exchange": "binance", "symbol": "BTC/USDT", "timeframe": "1h", "interval": "1h"})
    }

    #[test]
    fn normalizes_common_module_aliases() {
        assert_eq!(normalize_module_type("K-Line"), "chart");
        assert_eq!(normalize_module_type("Order Book"), "orderbook");
        assert_eq!(normalize_module_type("market_cap"), "marketcap");
        assert_eq!(normalize_module_type("Trade Desk"), "execution");
        assert_eq!(normalize_module_type("agent"), "empty");
        assert_eq!(normalize_module_type("wat"), "empty");
    }

    #[test]
    fn normalizes_ratios_and_configs() {
        let mut tree: PaneNode = serde_json::from_value(json!({
            "kind": "split", "id": "s", "axis": "vertical", "ratio": 0.0,
            "a": {"kind": "pane", "id": "a", "data": {"type": "kline", "config": {"symbol": "ETH/USDT"}}},
            "b": {"kind": "pane", "id": "b", "data": {"type": "order book", "config": null}}
        }))
        .unwrap();
        normalize_layout(&mut tree, &base()).unwrap();
        match tree {
            PaneNode::Split { ratio, a, b, .. } => {
                assert_eq!(ratio, MIN_RATIO);
                let a = match *a {
                    PaneNode::Pane { data, .. } => data,
                    _ => panic!(),
                };
                assert_eq!(a.module_type.as_deref(), Some("chart"));
                assert_eq!(a.config["exchange"], "binance");
                assert_eq!(a.config["symbol"], "ETH/USDT");
                let b = match *b {
                    PaneNode::Pane { data, .. } => data,
                    _ => panic!(),
                };
                assert_eq!(b.module_type.as_deref(), Some("orderbook"));
                assert_eq!(b.config["symbol"], "BTC/USDT");
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn legacy_agent_panes_normalize_to_empty() {
        let mut tree: PaneNode = serde_json::from_value(json!({
            "kind": "pane", "id": "agent-pane",
            "data": {"type": "agent", "config": {"conversation_id": "c1"}}
        }))
        .unwrap();
        normalize_layout(&mut tree, &base()).unwrap();
        let data = find_pane(&tree, "agent-pane").expect("pane");
        assert_eq!(data.module_type.as_deref(), Some("empty"));
    }

    #[test]
    fn presets_have_no_agent_panes() {
        for preset in PRESETS {
            let mut tree = build_preset(preset, &base(), &json!({})).unwrap();
            normalize_layout(&mut tree, &base()).unwrap();
            let panes = tree.describe_panes();
            assert!(
                !panes.iter().any(|pane| pane.module_type == "agent"),
                "preset {preset}"
            );
            assert!(panes.len() <= MAX_PANES, "preset {preset}");
        }
    }

    #[test]
    fn preset_contains_expected_modules_and_is_under_the_limit() {
        let mut tree = build_preset("trading", &base(), &json!({"exchange": "bybit"})).unwrap();
        normalize_layout(&mut tree, &base()).unwrap();
        let panes = tree.describe_panes();
        let types: Vec<_> = panes.iter().map(|pane| pane.module_type.as_str()).collect();
        assert!(types.contains(&"chart"));
        assert!(types.contains(&"orderbook"));
        assert!(types.contains(&"trades"));
        assert!(types.contains(&"watchlist"));
        assert!(types.contains(&"positions"));
        assert!(panes.iter().all(|pane| pane.config["exchange"] == "bybit"));
    }
}
