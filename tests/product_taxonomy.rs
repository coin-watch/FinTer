//! Locks the product taxonomy at the seams the UI and the wire see.
//!
//! The per-venue matrix itself is pinned to the CoinWatch contract inside
//! `src/data/products.rs`. These tests cover the public boundaries: the
//! `/api/v1/exchanges` row shape (which must not change), the desk selections
//! derived from the matrix, and the module capability queries.

use finter::data::models::{ExchangeInfo, MarketInfo};
use finter::data::products::{self, AccountMode, MarketType, ModuleKind, ModuleSupport};
use finter::data::trade_store::DeskMarket;

#[test]
fn market_info_keeps_the_wire_shape() {
    let entry = products::product_for("binancecoinm", MarketType::Future).expect("COIN-M row");
    let info = MarketInfo::from_product(entry);

    // `type` stays a string on the wire; only the *value* is contract-typed.
    let value = serde_json::to_value(&info).expect("serialize");
    assert_eq!(value["type"], "future");
    assert_eq!(value["value"], "future");
    assert_eq!(value["label"], "COIN-M Dated Futures");
    assert_eq!(value["history"], false);

    // Round-trip through the catalog payload shape.
    let parsed: MarketInfo = serde_json::from_value(value).expect("deserialize");
    assert_eq!(parsed.product(), Some(MarketType::Future));
    assert!(!parsed.history);
    assert_eq!(parsed.market_type, "future");
}

#[test]
fn legacy_margin_rows_are_not_catalog_products() {
    let legacy = MarketInfo::new("margin", "Margin", "margin", true);
    assert_eq!(
        legacy.product(),
        None,
        "margin is an account mode, never a product"
    );
    let normalized = MarketInfo::new("", "", "spot", true).normalized();
    assert_eq!(normalized.product(), Some(MarketType::Spot));
}

#[test]
fn desk_selections_derive_from_the_product_matrix() {
    for entry in products::EXCHANGE_CATALOG {
        let exchange = entry.id;
        let desk = DeskMarket::desk_markets_for(exchange);
        assert!(
            !desk.is_empty(),
            "{exchange}: the desk always has a selection"
        );

        for market in &desk {
            let product = market.product(exchange, "BTC/USDT:USDT");
            assert!(
                products::advertises(exchange, product),
                "{exchange}: {market:?} resolves to an unadvertised product {product}"
            );
        }

        // Every advertised product is reachable from the desk, using a symbol
        // that names it (the desk keeps FUTURES on perpetuals unless the symbol
        // itself is dated).
        for row in entry.products {
            let symbol = match row.product {
                MarketType::Spot => "BTC/USDT",
                MarketType::Swap => "BTC/USDT:USDT",
                MarketType::Future => "BTC/USDT:USDT-261225",
            };
            let reachable = desk
                .iter()
                .any(|market| market.product(exchange, symbol) == row.product);
            assert!(
                reachable,
                "{exchange}: {} is unreachable from the desk",
                row.product
            );
        }

        // MARGIN is an account capability, not an invented product.
        let has_margin = desk.contains(&DeskMarket::Margin);
        let margin_account = products::account_modes_for(exchange).contains(&AccountMode::Margin);
        assert_eq!(
            has_margin, margin_account,
            "{exchange}: margin account mode"
        );
        for row in entry.products {
            if row.product.is_derivative() {
                assert!(
                    desk.contains(&DeskMarket::Futures),
                    "{exchange}: derivatives need a FUTURES selection"
                );
            }
        }
    }
}

/// The contract matrix this build ships: one catalog id is one venue, so
/// `binance` is spot-only and COIN-M is a catalog id of its own with exactly two
/// live-only rows.
#[test]
fn binance_is_spot_only_and_coinm_is_its_own_venue() {
    assert_eq!(
        products::products_for("binance"),
        &[products::ExchangeProduct::new(
            MarketType::Spot,
            "Spot",
            true
        )],
        "binance advertises spot only"
    );
    assert!(!products::advertises("binance", MarketType::Swap));
    assert!(!products::advertises("binance", MarketType::Future));

    let coinm = products::products_for("binancecoinm");
    assert_eq!(
        coinm,
        &[
            products::ExchangeProduct::new(MarketType::Swap, "COIN-M Perpetual", false),
            products::ExchangeProduct::new(MarketType::Future, "COIN-M Dated Futures", false),
        ],
        "binancecoinm advertises exactly the COIN-M rows"
    );
    assert!(
        coinm.iter().all(|row| !row.history),
        "COIN-M stays live-only: CHD publishes no COIN-M replay venue"
    );
    for row in coinm {
        assert_eq!(
            products::module_support("binancecoinm", row.product, ModuleKind::History),
            ModuleSupport::LiveOnly
        );
    }

    // The desk never offers a futures selection on the spot-only venue, and
    // offers exactly one on each derivative venue.
    assert_eq!(
        DeskMarket::desk_markets_for("binance"),
        vec![DeskMarket::Spot, DeskMarket::Margin]
    );
    for exchange in ["binanceusdm", "binancecoinm"] {
        assert_eq!(
            DeskMarket::desk_markets_for(exchange),
            vec![DeskMarket::Futures],
            "{exchange}"
        );
    }
}

#[test]
fn venues_outside_the_catalog_get_no_invented_selection() {
    // `kucoin` is a compiled-but-unadvertised venue in some builds.
    assert_eq!(
        DeskMarket::desk_markets_for("kucoin"),
        vec![DeskMarket::Spot]
    );
    assert!(
        products::products_for("kucoin").is_empty(),
        "a venue outside the contract advertises nothing"
    );
    assert_eq!(
        products::module_support("kucoin", MarketType::Spot, ModuleKind::Chart),
        ModuleSupport::Unsupported
    );
}

#[test]
fn capability_matrix_reports_live_only_products_honestly() {
    for entry in products::EXCHANGE_CATALOG {
        for row in entry.products {
            let expected = if row.history {
                ModuleSupport::Supported
            } else {
                ModuleSupport::LiveOnly
            };
            assert_eq!(
                products::module_support(entry.id, row.product, ModuleKind::History),
                expected,
                "{}/{}: replay capability",
                entry.id,
                row.product
            );
            // Live data works either way.
            assert_eq!(
                products::module_support(entry.id, row.product, ModuleKind::Chart),
                ModuleSupport::Supported,
                "{}/{}: chart",
                entry.id,
                row.product
            );
        }
    }
}

#[test]
fn exchange_infos_survive_the_catalog_payload() {
    // The `/api/v1/exchanges` payload keeps its `markets` array of typed rows.
    let body = serde_json::json!([
        {
            "id": "binance",
            "value": "binance",
            "label": "Binance",
            "markets": [
                { "type": "spot", "label": "Spot", "history": true },
                { "type": "swap", "label": "USD-M Futures", "history": true },
                { "type": "future", "label": "COIN-M Futures", "history": false }
            ]
        }
    ]);
    let parsed: Vec<ExchangeInfo> = serde_json::from_value(body).expect("deserialize catalog");
    let markets = &parsed[0].markets;
    assert_eq!(markets.len(), 3);
    assert_eq!(markets[0].product(), Some(MarketType::Spot));
    assert_eq!(markets[1].product(), Some(MarketType::Swap));
    assert_eq!(markets[2].product(), Some(MarketType::Future));
    assert!(!markets[2].history);
}
