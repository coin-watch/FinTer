//! The pane settings popup's `Type` section.
//!
//! The popup used to show only `Exchange` and `Symbol`; the product family was
//! inferred by the pane resolver and never visible or choosable. This module
//! turns the product matrix ([`crate::data::products`]) and the desk selection
//! ([`crate::data::trade_store::DeskMarket`]) into the menu's rows, so the
//! popup never carries a product list of its own.
//!
//! Two rules decide what a pane is offered:
//!
//! - **Never offer what the module cannot serve.** Rows come from the venue's
//!   advertised products filtered by [`products::ModuleSupport`]; a module with
//!   no usable product (positions on a spot-only venue, replay where nothing is
//!   advertised) gets no section at all instead of a fake entry.
//! - **Label with the contract, not with strings.** Entry text is built from
//!   [`products::ExchangeProduct::label`], the venue's own name for the product
//!   (`Spot`, `USD-M Futures`, `COIN-M Futures`, `Perpetual`, …). When several
//!   advertised rows collapse into one persisted `market_type` selection
//!   (exchange × product is many-to-one for `futures`), the row shows every
//!   collapsed label plus the selection, so the user can tell them apart.
//!
//! `LiveOnly` rows stay selectable but are marked `(live only)` in the item text,
//! and a family the catalog marks as non-crypto is prefixed with its asset class
//! (`Equity · Perpetual`) so a TradFi product is distinguishable from a crypto
//! one. Asset class always comes from `ExchangeProduct::asset_class` — never from
//! the ticker, whose `AAPLB`/`XAAPL`/`RAAPL`/`TSLAX` conventions are venue
//! branding that changes.

use crate::data::products::{
    self, AssetClass, ExchangeProduct, MarketType, ModuleKind, ModuleSupport,
};
use crate::data::trade_store::DeskMarket;

/// One selectable row of the popup's `Type` section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductEntry {
    /// Desk selection written into the pane's `market_type` config.
    pub market: DeskMarket,
    /// Menu text, built from the catalog's own product labels.
    pub label: String,
}

/// Desk selections `module` can serve on `exchange`, in catalog order.
///
/// Empty when the venue advertises nothing the module can use, or when the
/// module has no product dependency at all. The caller then renders no `Type`
/// section rather than inventing a product.
pub fn product_entries(exchange: &str, module: ModuleKind) -> Vec<ProductEntry> {
    if !module.needs_product_selection() {
        return Vec::new();
    }
    // The capability filter is the taxonomy's, not this module's: one call
    // decides which products the pane can actually use.
    let usable: Vec<MarketType> = products::supported_products(exchange, module);
    if usable.is_empty() {
        return Vec::new();
    }

    let spot_usable = usable.contains(&MarketType::Spot);
    let rows_for = |product: MarketType| -> Vec<ExchangeProduct> {
        products::product_for(exchange, product)
            .into_iter()
            .collect()
    };
    let mut entries = Vec::new();
    for market in DeskMarket::desk_markets_for(exchange) {
        let rows: Vec<ExchangeProduct> = if market == DeskMarket::Margin {
            // A margin selection is the spot product traded on a margin
            // account; `EXCHANGE_MARKETS` advertises no margin product, so it
            // is offered exactly when the spot row is usable.
            if !spot_usable {
                continue;
            }
            rows_for(MarketType::Spot)
        } else {
            usable
                .iter()
                .filter(|product| DeskMarket::from_product(**product) == market)
                .flat_map(|product| rows_for(*product))
                .collect()
        };
        if rows.is_empty() {
            continue;
        }
        entries.push(ProductEntry {
            market,
            label: entry_label(market, &rows, module),
        });
    }
    entries
}

/// Menu text for one desk selection and the advertised rows it covers.
///
/// `USD-M Futures + COIN-M Futures (futures)` says both which products the
/// selection reaches and what gets persisted. Rows the replay path cannot serve
/// keep their place and gain a `(live only)` suffix. A non-crypto asset class is
/// prefixed once when the whole selection shares it, and per row when it does
/// not, so the class is never ambiguous.
fn entry_label(market: DeskMarket, rows: &[ExchangeProduct], module: ModuleKind) -> String {
    let uniform_class = rows
        .first()
        .is_some_and(|first| rows.iter().all(|row| row.asset_class == first.asset_class));
    let mut label = String::new();
    if uniform_class {
        push_asset_class(&mut label, rows[0].asset_class);
    }
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            label.push_str(" + ");
        }
        if !uniform_class {
            push_asset_class(&mut label, row.asset_class);
        }
        label.push_str(row.label);
        if row.supports(module) == ModuleSupport::LiveOnly {
            label.push_str(" (live only)");
        }
    }
    // Show the selection when the product labels alone cannot name it: several
    // rows collapsed into one selection, or a selection that is not the plain
    // product family (`margin` is the spot product on a margin account).
    let ambiguous = rows.len() > 1
        || rows
            .first()
            .is_some_and(|row| DeskMarket::from_product(row.product) != market);
    if ambiguous {
        label.push_str(" (");
        label.push_str(market.as_str());
        label.push(')');
    }
    label
}

/// Prefix a non-crypto asset class; crypto stays unmarked because it is the
/// catalog's default.
fn push_asset_class(label: &mut String, asset_class: AssetClass) {
    if asset_class.is_crypto() {
        return;
    }
    label.push_str(asset_class_label(asset_class));
    label.push_str(" · ");
}

/// Menu text for an asset class: the contract's name, capitalised.
fn asset_class_label(asset_class: AssetClass) -> &'static str {
    match asset_class {
        AssetClass::Crypto => "Crypto",
        AssetClass::Equity => "Equity",
        AssetClass::Commodity => "Commodity",
        AssetClass::Fx => "FX",
        AssetClass::Index => "Index",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(exchange: &str, module: ModuleKind) -> Vec<String> {
        product_entries(exchange, module)
            .into_iter()
            .map(|entry| entry.label)
            .collect()
    }

    /// Requirement: a module must never offer a product the capability matrix
    /// calls `Unsupported` for that exchange.
    #[test]
    fn every_offered_product_is_usable_for_the_module() {
        for exchange in products::catalog_ids() {
            for module in ModuleKind::ALL {
                for entry in product_entries(exchange, module) {
                    assert!(
                        entry.market != DeskMarket::Margin
                            || products::module_support(exchange, MarketType::Spot, module)
                                .is_usable(),
                        "{exchange}/{module:?}: margin is the spot product on a margin account"
                    );
                    for product in MarketType::ALL {
                        if DeskMarket::from_product(product) != entry.market
                            || !products::advertises(exchange, product)
                        {
                            continue;
                        }
                        assert!(
                            products::module_support(exchange, product, module).is_usable(),
                            "{exchange}/{module:?} offers {} but reports it unsupported",
                            product.as_str()
                        );
                    }
                }
            }
        }
    }

    /// The inverse: everything usable is offered, so the section is complete.
    #[test]
    fn every_usable_product_is_offered() {
        for exchange in products::catalog_ids() {
            for module in ModuleKind::ALL {
                if !module.needs_product_selection() {
                    assert!(product_entries(exchange, module).is_empty());
                    continue;
                }
                let offered: Vec<DeskMarket> = product_entries(exchange, module)
                    .iter()
                    .map(|entry| entry.market)
                    .collect();
                for row in products::products_for(exchange) {
                    let expected = DeskMarket::from_product(row.product);
                    if row.supports(module).is_usable() {
                        assert!(
                            offered.contains(&expected),
                            "{exchange}/{module:?} misses {expected:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn products_that_are_not_advertised_are_never_offered() {
        // Bitget advertises spot + perpetual only: no dated or COIN-M product.
        assert_eq!(
            labels("bitget", ModuleKind::Chart),
            vec!["Spot", "Spot (margin)", "Perpetual"]
        );
        // An unknown venue advertises nothing; the section stays empty.
        assert!(product_entries("kucoin", ModuleKind::Chart).is_empty());
        assert!(product_entries("", ModuleKind::Chart).is_empty());
    }

    #[test]
    fn spot_only_venues_keep_one_selection() {
        assert_eq!(
            labels("kraken", ModuleKind::Chart),
            vec!["Spot", "Spot (margin)"]
        );
        assert_eq!(
            labels("binanceusdm", ModuleKind::Chart),
            vec!["USD-M Futures + USD-M Dated Futures (futures)"]
        );
    }

    #[test]
    fn collapsed_futures_rows_show_every_label_and_the_selection() {
        assert_eq!(
            labels("binancecoinm", ModuleKind::Chart),
            vec!["COIN-M Perpetual + COIN-M Dated Futures (futures)"]
        );
        assert_eq!(
            labels("okx", ModuleKind::Chart),
            vec!["Spot", "Spot (margin)", "Perpetual + Futures (futures)"]
        );
    }

    /// Requirement: `binance` is spot-only now, so its `Type` section offers
    /// exactly `Spot` and `Spot (margin)` in every product-aware module — and
    /// never a `futures` row. Positions stays empty because spot has none.
    #[test]
    fn binance_offers_spot_and_margin_only() {
        for module in ModuleKind::ALL
            .iter()
            .copied()
            .filter(|m| m.needs_product_selection())
        {
            let offered: Vec<DeskMarket> = product_entries("binance", module)
                .iter()
                .map(|entry| entry.market)
                .collect();
            assert!(
                !offered.contains(&DeskMarket::Futures),
                "binance/{} must not offer a futures selection",
                module.as_str()
            );
            if module == ModuleKind::Positions {
                assert!(
                    offered.is_empty(),
                    "spot has no positions, so binance gets no Type section"
                );
                continue;
            }
            assert_eq!(
                labels("binance", module),
                vec!["Spot", "Spot (margin)"],
                "binance/{}",
                module.as_str()
            );
        }
        // The derivative venues keep exactly one selection instead.
        for exchange in ["binanceusdm", "binancecoinm"] {
            for module in ModuleKind::ALL
                .iter()
                .copied()
                .filter(|m| m.needs_product_selection())
            {
                let entry = product_entries(exchange, module);
                assert_eq!(
                    entry.iter().map(|entry| entry.market).collect::<Vec<_>>(),
                    vec![DeskMarket::Futures],
                    "{exchange}/{}",
                    module.as_str()
                );
            }
        }
    }

    #[test]
    fn live_only_rows_are_marked() {
        // Binance COIN-M has no CHD replay venue, so it is live-only there.
        assert_eq!(
            labels("binancecoinm", ModuleKind::History),
            vec!["COIN-M Perpetual (live only) + COIN-M Dated Futures (live only) (futures)"]
        );
        // `binance` advertises no derivative, so its replay section has nothing
        // to mark.
        assert_eq!(
            labels("binance", ModuleKind::History),
            vec!["Spot", "Spot (margin)"]
        );
    }

    #[test]
    fn positions_are_not_offered_for_spot() {
        assert_eq!(
            labels("binancecoinm", ModuleKind::Positions),
            vec!["COIN-M Perpetual + COIN-M Dated Futures (futures)"]
        );
        // A spot-only venue has no positions to show at all.
        assert!(labels("kraken", ModuleKind::Positions).is_empty());
    }

    #[test]
    fn product_agnostic_modules_get_no_section() {
        for module in [ModuleKind::MarketCap, ModuleKind::Alerts] {
            assert!(product_entries("binance", module).is_empty());
        }
    }

    #[test]
    fn asset_class_is_prefixed_only_when_the_catalog_marks_it() {
        let crypto = ExchangeProduct::new(MarketType::Spot, "Spot", true);
        assert_eq!(
            entry_label(DeskMarket::Spot, &[crypto], ModuleKind::Chart),
            "Spot"
        );

        // A family the contract marks as one non-crypto class.
        let equity = crypto.with_asset_class(AssetClass::Equity);
        assert_eq!(
            entry_label(DeskMarket::Spot, &[equity], ModuleKind::Chart),
            "Equity · Spot"
        );

        // Two collapsed rows that share a class show it once.
        let swap = ExchangeProduct::new(MarketType::Swap, "Perpetual", true)
            .with_asset_class(AssetClass::Fx);
        let future = ExchangeProduct::new(MarketType::Future, "Futures", true)
            .with_asset_class(AssetClass::Fx);
        assert_eq!(
            entry_label(DeskMarket::Futures, &[swap, future], ModuleKind::Chart),
            "FX · Perpetual + Futures (futures)"
        );

        // Mixed classes never attribute one class to the whole selection.
        let mixed = ExchangeProduct::new(MarketType::Spot, "Spot", true)
            .with_asset_class(AssetClass::Equity);
        assert_eq!(
            entry_label(DeskMarket::Futures, &[swap, mixed], ModuleKind::Chart),
            "FX · Perpetual + Equity · Spot (futures)"
        );
        // Asset-class wording mirrors the contract's names, capitalised.
        assert_eq!(asset_class_label(AssetClass::Fx), "FX");
        assert_eq!(asset_class_label(AssetClass::Index), "Index");
    }

    /// The catalog must not invent a class: today the contract marks no family,
    /// so every offered row is crypto and the menu text is unchanged.
    #[test]
    fn every_catalog_row_is_crypto_until_the_contract_says_otherwise() {
        for exchange in products::catalog_ids() {
            for row in products::products_for(exchange) {
                assert_eq!(
                    row.asset_class,
                    AssetClass::Crypto,
                    "{exchange}/{}: EXCHANGE_MARKETS sets no assetClass",
                    row.product.as_str()
                );
            }
        }
    }

    #[test]
    fn entries_follow_catalog_order() {
        assert_eq!(
            product_entries("bybit", ModuleKind::Chart)
                .iter()
                .map(|entry| entry.market)
                .collect::<Vec<_>>(),
            vec![DeskMarket::Spot, DeskMarket::Margin, DeskMarket::Futures]
        );
        assert_eq!(
            product_entries("krakenfutures", ModuleKind::Chart)
                .iter()
                .map(|entry| entry.market)
                .collect::<Vec<_>>(),
            vec![DeskMarket::Futures]
        );
    }
}
