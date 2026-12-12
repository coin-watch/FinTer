//! The declarative settings table behind the pane settings popup.
//!
//! What a pane can be configured with used to be decided by a `match` on the pane's
//! `module_type` string, in two places, with the section order and the module list copied
//! by hand into each arm. Adding a module meant editing the renderer; forgetting to meant
//! a module whose popup silently offered the wrong sections — `positions` and `watchlist`
//! were reduced to a product picker and never got a venue or a symbol picker at all.
//!
//! This module turns that decision into data. Every row names:
//!
//! - `id` — the canonical `module_type` the row configures;
//! - `required` — the [`ChannelSet`] the module consumes from the bridge. A source that
//!   does not declare those channels cannot serve the module, which is what the popup
//!   disables with a reason and what the pane renders as an empty state;
//! - `fields` — the sections the popup renders, in order.
//!
//! The popup iterates [`ModuleSettings::fields`]; it never matches on a module id. A row
//! is the only place a module's settings are described, and
//! [`settings_for`] resolves every spelling a saved layout may use (`tape`,
//! `tradedesk`, `Order Book`) through [`crate::data::pane_layout::normalize_module_type`].
//!
//! # Coverage is enforced, not documented
//!
//! Every module [`crate::data::products::PANE_MODULES`] lists *and*
//! [`crate::data::pane_layout::is_market_module`] classifies must have a row. The tests
//! below fail the build if one is missing, so a new market module cannot ship with a
//! popup that offers nothing.
//!
//! # Rows this table deliberately does not have
//!
//! `agent`, `time`, `newsfeed`, `feargreed`, `marketcap`, `alerts` and `history` are not
//! market-data modules: they read a conversation, a clock, the backend content feeds, a
//! coin-level cap or the position store, and none of them owns a
//! [`crate::data::bridge::BridgeConfig`]. The popup keeps their own single section
//! (conversations, timezone) next to this table rather than inventing market fields for
//! them, and no panel is added for `alerts`/`history` here.

use crate::data::source_catalog::ChannelSet;

/// One section the pane settings popup can render, in the order it declares.
///
/// The popup has exactly one builder per field, so a row cannot order two sections
/// inconsistently or render one twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingField {
    /// The pane's module, from [`crate::data::products::PANE_MODULES`].
    ModuleType,
    /// The market-data source: a venue or a declared feed
    /// ([`crate::data::source_catalog`]).
    Source,
    /// The venue the vendor vocabulary spells the symbol with. Stays visible under a
    /// feed, because a feed is a transport, not a venue.
    Exchange,
    /// The product family the module is classified on.
    Product,
    /// The instrument.
    Symbol,
    /// The interval. Only a candle module has one.
    Timeframe,
    /// The candle rendering. Only a chart has one.
    ChartType,
}

/// The popup's settings for one module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleSettings {
    /// Canonical `module_type`, as [`crate::data::pane_layout::normalize_module_type`]
    /// produces it.
    pub id: &'static str,
    /// Channels the module needs from its source.
    ///
    /// Empty for a module that owns no bridge: such a module is never gated on a source.
    pub required: ChannelSet,
    /// Sections to render, in order.
    pub fields: &'static [SettingField],
}

/// Every module the popup configures, in menu order.
///
/// The order follows [`crate::data::products::PANE_MODULES`] so the two lists read the
/// same.
pub const SETTINGS: &[ModuleSettings] = &[
    ModuleSettings {
        id: "chart",
        required: ChannelSet::OHLCV,
        fields: &[
            SettingField::ModuleType,
            SettingField::Source,
            SettingField::Exchange,
            SettingField::Product,
            SettingField::Symbol,
            SettingField::Timeframe,
            SettingField::ChartType,
        ],
    },
    ModuleSettings {
        id: "ticker",
        required: ChannelSet::TICKER,
        fields: &[
            SettingField::ModuleType,
            SettingField::Source,
            SettingField::Exchange,
            SettingField::Product,
            SettingField::Symbol,
        ],
    },
    ModuleSettings {
        id: "orderbook",
        required: ChannelSet::ORDERBOOK,
        fields: &[
            SettingField::ModuleType,
            SettingField::Source,
            SettingField::Exchange,
            SettingField::Product,
            SettingField::Symbol,
        ],
    },
    ModuleSettings {
        id: "trades",
        required: ChannelSet::TRADES,
        fields: &[
            SettingField::ModuleType,
            SettingField::Source,
            SettingField::Exchange,
            SettingField::Product,
            SettingField::Symbol,
        ],
    },
    ModuleSettings {
        // Positions read the position store: the pane owns no bridge, so there is no
        // source to choose — only the venue and product whose positions are shown.
        id: "positions",
        required: ChannelSet::EMPTY,
        fields: &[
            SettingField::ModuleType,
            SettingField::Exchange,
            SettingField::Product,
        ],
    },
    ModuleSettings {
        // The desk prices its orders from the ticker stream, so that is what it needs.
        id: "execution",
        required: ChannelSet::TICKER,
        fields: &[
            SettingField::ModuleType,
            SettingField::Source,
            SettingField::Exchange,
            SettingField::Product,
            SettingField::Symbol,
        ],
    },
    ModuleSettings {
        // The watchlist reads the symbol catalog rather than a bridge channel, so it
        // has nothing to require and is never gated; it still names the source it
        // prices from.
        id: "watchlist",
        required: ChannelSet::EMPTY,
        fields: &[
            SettingField::ModuleType,
            SettingField::Source,
            SettingField::Exchange,
            SettingField::Product,
        ],
    },
];

/// The row for a pane's `module_type`, in any spelling a layout may use.
pub fn settings_for(module_type: &str) -> Option<&'static ModuleSettings> {
    let id = crate::data::pane_layout::normalize_module_type(module_type);
    SETTINGS.iter().find(|settings| settings.id == id)
}

/// Channels a module needs from its source; empty for a module with no row and for a
/// module that owns no bridge.
pub fn required_channels(module_type: &str) -> ChannelSet {
    settings_for(module_type).map_or(ChannelSet::EMPTY, |settings| settings.required)
}

/// Whether a module's popup renders `field`.
pub fn has_field(module_type: &str, field: SettingField) -> bool {
    settings_for(module_type).is_some_and(|settings| settings.fields.contains(&field))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::feed_sources::FeedChannel;
    use crate::data::pane_layout::{is_market_module, normalize_module_type};
    use crate::data::products::PANE_MODULES;

    /// The table the tech lead specified, pinned row by row.
    ///
    /// A row is a product decision, not an implementation detail: this test is what makes
    /// an accidental field addition or reordering visible.
    #[test]
    fn the_table_matches_the_agreed_rows() {
        use SettingField::*;

        let expected: &[(&str, ChannelSet, &[SettingField])] = &[
            (
                "chart",
                ChannelSet::OHLCV,
                &[
                    ModuleType, Source, Exchange, Product, Symbol, Timeframe, ChartType,
                ],
            ),
            (
                "ticker",
                ChannelSet::TICKER,
                &[ModuleType, Source, Exchange, Product, Symbol],
            ),
            (
                "orderbook",
                ChannelSet::ORDERBOOK,
                &[ModuleType, Source, Exchange, Product, Symbol],
            ),
            (
                "trades",
                ChannelSet::TRADES,
                &[ModuleType, Source, Exchange, Product, Symbol],
            ),
            (
                "execution",
                ChannelSet::TICKER,
                &[ModuleType, Source, Exchange, Product, Symbol],
            ),
            (
                "watchlist",
                ChannelSet::EMPTY,
                &[ModuleType, Source, Exchange, Product],
            ),
            (
                "positions",
                ChannelSet::EMPTY,
                &[ModuleType, Exchange, Product],
            ),
        ];

        assert_eq!(SETTINGS.len(), expected.len(), "one row per market module");
        for (id, required, fields) in expected {
            let row = settings_for(id).unwrap_or_else(|| panic!("{id} has a row"));
            assert_eq!(row.required, *required, "{id} channels");
            assert_eq!(row.fields, *fields, "{id} sections");
        }
    }

    /// Requirement: no market module can ship without a row.
    ///
    /// Both inventories have to agree — [`PANE_MODULES`] is what the popup offers and
    /// [`is_market_module`] is what the data layer treats as a market pane — and every id
    /// they call a market module must resolve to a row here.
    #[test]
    fn every_market_module_has_a_row() {
        for module in PANE_MODULES {
            let id = module.id();
            if !is_market_module(&normalize_module_type(id)) {
                continue;
            }
            assert!(
                settings_for(id).is_some(),
                "{id} is a market module with no settings row"
            );
        }
        // And the reverse: a row that names a module the product list does not offer
        // would be a section nothing can reach.
        for row in SETTINGS {
            assert!(
                PANE_MODULES.iter().any(|module| module.id() == row.id),
                "{} has a settings row but is not in PANE_MODULES",
                row.id
            );
            assert!(
                is_market_module(row.id),
                "{} has a settings row but is not a market module",
                row.id
            );
        }
    }

    /// A market module is exactly what `is_market_module` says, so the two lists cannot
    /// drift into disagreeing about which ids the popup configures.
    #[test]
    fn the_table_covers_every_id_the_data_layer_calls_a_market_module() {
        let market_ids: Vec<&str> = PANE_MODULES
            .iter()
            .map(|module| module.id())
            .filter(|id| is_market_module(id))
            .collect();
        let table_ids: Vec<&str> = SETTINGS.iter().map(|row| row.id).collect();
        assert_eq!(market_ids, table_ids);
    }

    #[test]
    fn every_saved_spelling_resolves_to_the_same_row() {
        for (saved, canonical) in [
            ("chart", "chart"),
            ("K-Line", "chart"),
            ("Order Book", "orderbook"),
            ("tape", "trades"),
            ("Trade Desk", "execution"),
            ("tradedesk", "execution"),
            ("Position", "positions"),
            ("symbols", "watchlist"),
        ] {
            assert_eq!(
                settings_for(saved).map(|row| row.id),
                Some(canonical),
                "{saved} must configure {canonical}"
            );
        }
        // A module with no market data has no row, in any spelling.
        for agnostic in [
            "agent",
            "ai",
            "time",
            "newsfeed",
            "marketcap",
            "empty",
            "wat",
        ] {
            assert_eq!(settings_for(agnostic), None, "{agnostic}");
        }
    }

    #[test]
    fn only_the_chart_offers_a_timeframe_and_a_chart_type() {
        for row in SETTINGS {
            let timeframe = row.fields.contains(&SettingField::Timeframe);
            let chart_type = row.fields.contains(&SettingField::ChartType);
            assert_eq!(
                timeframe,
                row.id == "chart",
                "{} must not offer an interval",
                row.id
            );
            assert_eq!(chart_type, row.id == "chart", "{} chart type", row.id);
        }
    }

    #[test]
    fn positions_own_no_source_and_every_other_market_module_does() {
        for row in SETTINGS {
            assert_eq!(
                row.fields.contains(&SettingField::Source),
                row.id != "positions",
                "{} source section",
                row.id
            );
        }
    }

    /// A row's `required` has to be a channel a feed can declare, or the gate could never
    /// be satisfied.
    #[test]
    fn a_required_channel_set_only_names_real_channels() {
        for row in SETTINGS {
            for channel in row.required.names() {
                assert!(
                    FeedChannel::parse(channel).is_some(),
                    "{} requires `{channel}`, which is not a feed channel",
                    row.id
                );
            }
            // The accessor and the row agree.
            assert_eq!(required_channels(row.id), row.required);
            assert!(
                has_field(row.id, SettingField::ModuleType),
                "{} must offer its own module list",
                row.id
            );
        }
        assert_eq!(required_channels("agent"), ChannelSet::EMPTY);
        assert!(!has_field("agent", SettingField::ModuleType));
    }
}
