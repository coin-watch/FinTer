use crate::data::pane_tree::{Axis, PaneNode};
use gpui::InteractiveElement;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{DropdownMenu, GroupListPopup, PopupMenu};
use gpui_component::popover::Popover;
use gpui_component::theme::ActiveTheme;
use gpui_component::{Selectable, Sizable};

use crate::components::ui::pane_grid::chart_config::{CANDLE_TYPES, candle_type_from_config};
use crate::components::ui::pane_grid::chart_menus::render_chart_controls;
use crate::components::ui::pane_grid::drag_view::{DragContent, DragView};
use crate::data::gateway_registry::GatewayRegistry;
use crate::data::models::{PrecisionInfo, SymbolInfo};
use crate::data::module_settings::SettingField;

pub struct ChartViewState {
    pub exchange: String,
    pub symbol: String,
    pub timeframe: String,
    pub chart_type: String,
    /// Resolved product selection; a change rebuilds the bridge.
    pub market_type: crate::data::trade_store::DeskMarket,
    /// Persisted source (`venue:<id>` / `feed:<id>`, empty for none); a change rebuilds
    /// the bridge, because a pane reads a different transport.
    pub source: String,
    pub entity: Entity<crate::components::ui::chart_panel::ChartPanel>,
    pub _bridge: std::sync::Arc<crate::data::bridge::Bridge>,
}

/// Exchange precision for a chart pane from the gateway symbol catalog.
///
/// The catalog may not be loaded yet; returning `None` keeps the chart's
/// existing formatting defaults until a pane is recreated.
fn chart_precision_for(exchange: &str, symbol: &str) -> Option<PrecisionInfo> {
    let infos = GatewayRegistry::global().symbol_infos(exchange);
    chart_precision_from_infos(&infos, symbol)
}

fn chart_precision_from_infos(infos: &[SymbolInfo], symbol: &str) -> Option<PrecisionInfo> {
    let info = infos
        .iter()
        .find(|info| info.symbol == symbol)
        .or_else(|| {
            infos
                .iter()
                .find(|info| info.symbol.eq_ignore_ascii_case(symbol))
        })?;
    // Prefer the nested precision payload but fill any gaps from the flat
    // catalog fields (some exchanges only send one shape).
    let precision = PrecisionInfo {
        price: info
            .precision
            .as_ref()
            .and_then(|precision| precision.price)
            .or(info.price_precision),
        amount: info
            .precision
            .as_ref()
            .and_then(|precision| precision.amount)
            .or(info.amount_precision),
        tick_size: info
            .precision
            .as_ref()
            .and_then(|precision| precision.tick_size)
            .or(info.tick_size),
    };
    (precision.price.is_some() || precision.amount.is_some() || precision.tick_size.is_some())
        .then_some(precision)
}

pub struct TickerViewState {
    pub exchange: String,
    pub symbol: String,
    pub market_type: crate::data::trade_store::DeskMarket,
    pub source: String,
    pub entity: Entity<crate::components::ui::ticker_panel::TickerPanel>,
}

pub struct OrderBookViewState {
    pub exchange: String,
    pub symbol: String,
    pub market_type: crate::data::trade_store::DeskMarket,
    pub source: String,
    pub limit: usize,
    pub entity: Entity<crate::components::ui::orderbook_panel::OrderBookPanel>,
    pub _bridge: std::sync::Arc<crate::data::bridge::Bridge>,
}

pub struct AgentViewState {
    pub entity: Entity<crate::components::ui::agent_panel::AgentPanel>,
}

pub struct TapeViewState {
    pub exchange: String,
    pub symbol: String,
    pub market_type: crate::data::trade_store::DeskMarket,
    pub source: String,
    pub entity: Entity<crate::components::ui::tape_panel::TapePanel>,
    pub _bridge: std::sync::Arc<crate::data::bridge::Bridge>,
}

pub struct ExecutionViewState {
    pub exchange: String,
    pub symbol: String,
    pub market_type: crate::data::trade_store::DeskMarket,
    pub source: String,
    pub entity: Entity<crate::components::ui::execution_panel::ExecutionPanel>,
    pub _bridge: std::sync::Arc<crate::data::bridge::Bridge>,
}

pub struct WatchlistViewState {
    pub entity: Entity<crate::components::ui::watchlist_panel::WatchlistPanel>,
}

pub struct MarketCapViewState {
    pub entity: Entity<crate::components::ui::market_cap_panel::MarketCapPanel>,
}

pub struct NewsfeedViewState {
    pub priority: String,
    pub filter: String,
    pub entity: Entity<crate::components::ui::newsfeed_panel::NewsfeedPanel>,
}

pub struct ClockViewState {
    pub timezone: String,
    pub entity: Entity<crate::components::ui::clock_panel::ClockPanel>,
}

pub struct PaneGridRenderer {
    pub tree: Option<PaneNode>,
    pub active_pane_id: Option<String>,
    pub resizing: Option<ResizingState>,
    pub dragged_pane: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    pub maximized_pane: Option<String>,
    pub matrix_hover:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, (usize, usize)>>>,
    pub chart_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, ChartViewState>>>,
    pub ticker_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, TickerViewState>>>,
    pub orderbook_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, OrderBookViewState>>>,
    pub agent_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, AgentViewState>>>,
    pub tape_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, TapeViewState>>>,
    pub execution_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, ExecutionViewState>>>,
    pub positions_views: std::rc::Rc<
        std::cell::RefCell<
            std::collections::HashMap<
                String,
                gpui::Entity<crate::components::ui::positions_panel::PositionsPanel>,
            >,
        >,
    >,
    pub watchlist_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, WatchlistViewState>>>,
    pub market_cap_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, MarketCapViewState>>>,
    pub newsfeed_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, NewsfeedViewState>>>,
    pub clock_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, ClockViewState>>>,
    pub fear_greed_views:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, FearGreedViewState>>>,
    /// Latest workspace snapshot, retained so Agent panes created after a
    /// refresh still receive it.
    agent_context: Option<serde_json::Value>,
    /// Id of the dashboard this grid renders, so Agent panes know their default
    /// target for `ui` directives.
    pub dashboard_id: Option<String>,
    pub timezone: String,
    /// Global setting; individual panels cannot bypass it.
    pub sound_alerts_enabled: bool,
}

pub struct FearGreedViewState {
    pub entity: gpui::Entity<crate::components::ui::fear_greed_panel::FearGreedPanel>,
}

#[derive(Clone, Debug)]
pub struct ResizingState {
    pub split_id: String,
    pub axis: Axis,
    pub initial_ratio: f32,
    pub initial_mouse_pos: gpui::Point<Pixels>,
    pub container_size: f32,
}

impl gpui::EventEmitter<PaneGridEvent> for gpui_component::popover::PopoverState {}

/// Cache only module contents, not the dashboard shell. GPUI invalidates this
/// cache on entity/descendant notifications, bounds changes and window refreshes.
/// A full-size layout keeps each module constrained to its allocated pane.
fn cached_panel<V: Render>(panel: Entity<V>) -> AnyElement {
    AnyView::from(panel)
        .cached(StyleRefinement::default().size_full())
        .into_any_element()
}

fn config_str(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
    key: &str,
    default: &str,
) -> String {
    config
        .and_then(|values| values.get(key))
        .and_then(|value| value.as_str())
        .unwrap_or(default)
        .to_string()
}

fn config_usize(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
    key: &str,
    default: usize,
) -> usize {
    config
        .and_then(|values| values.get(key))
        .and_then(|value| value.as_u64())
        .map(|value| value as usize)
        .unwrap_or(default)
}

fn config_bool(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
    key: &str,
    default: bool,
) -> bool {
    config
        .and_then(|values| values.get(key))
        .and_then(|value| value.as_bool())
        .unwrap_or(default)
}

/// Desk market for a pane: the saved selection when the venue advertises it,
/// otherwise the first selection the pane's module can serve.
///
/// Both the product matrix and the module capability matrix come from
/// [`crate::data::products`]; no panel keeps its own per-venue list. A missing
/// `market_type` (old layouts, new panes) is inferred from the symbol, and an
/// unrecognised one degrades to the same inference instead of erroring.
fn resolve_market_type(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
    exchange: &str,
    symbol: &str,
    module_type: &str,
) -> crate::data::trade_store::DeskMarket {
    resolve_market(config, exchange, symbol, module_type).0
}

/// [`resolve_market_type`] plus the reason, when a *saved* selection had to be
/// replaced.
///
/// The pane keeps its saved `market_type` on disk — FinTer never rewrites the
/// user's layout — so the caller shows the reason instead: `binance` + `futures`
/// was written when COIN-M reached the venue through the multiplexed adapter,
/// and COIN-M is the `binancecoinm` catalog id now. The pane falls back to the
/// venue's first advertised product (spot) and says so.
fn resolve_market(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
    exchange: &str,
    symbol: &str,
    module_type: &str,
) -> (
    crate::data::trade_store::DeskMarket,
    Option<crate::data::trade_store::MarketFallback>,
) {
    use crate::data::trade_store::{DeskMarket, MarketFallback};
    let saved = config_str(config, "market_type", "");
    let parsed_saved = DeskMarket::try_from_str(&saved);
    let requested = parsed_saved.unwrap_or_else(|| infer_market_type(exchange, symbol));
    let available = DeskMarket::desk_markets_for(exchange);
    if available.contains(&requested) {
        return (requested, None);
    }
    let module = crate::data::products::ModuleKind::from_pane_type(module_type);
    let resolved = available
        .iter()
        .copied()
        .find(|market| {
            module.is_some_and(|module| {
                crate::data::products::module_support(
                    exchange,
                    market.product(exchange, symbol),
                    module,
                )
                .is_usable()
            })
        })
        .unwrap_or(available[0]);
    // Only a *saved* selection the venue dropped is worth explaining; a pane
    // with no saved product simply inferred one.
    let fallback =
        parsed_saved.and_then(|saved| MarketFallback::detect(saved, resolved, &available));
    (resolved, fallback)
}

fn infer_market_type(exchange: &str, symbol: &str) -> crate::data::trade_store::DeskMarket {
    use crate::data::trade_store::{DeskMarket, symbol_matches};
    // Dedicated futures venues are unambiguous, even before the gateway has
    // loaded their symbol metadata.
    if DeskMarket::is_dedicated_futures_exchange(exchange) {
        return DeskMarket::Futures;
    }
    let exchange = api_exchange_id(exchange);
    let infos = crate::data::gateway_registry::GatewayRegistry::global().symbol_infos(&exchange);
    if let Some(info) = infos
        .iter()
        .find(|info| symbol_matches(&info.symbol, symbol))
    {
        return DeskMarket::from_symbol_type(&info.symbol_type);
    }
    // Before the symbol catalog loads, follow the same symbol-shape inference
    // the gateway uses instead of assuming the venue's default product.
    DeskMarket::from_product(crate::data::products::infer_product(
        &exchange, symbol, None,
    ))
}

pub(super) fn update_pane_config(
    pane_id: String,
    key: &'static str,
    value: serde_json::Value,
    window: &mut Window,
    cx: &mut App,
) {
    let mut config = serde_json::Map::new();
    config.insert(key.to_string(), value);
    update_pane_config_map(pane_id, config, window, cx);
}

/// Apply a whole key/value set to one pane's saved config.
///
/// The single seam every popup section writes through: the map is merged into the pane's
/// config, so keys this section does not mention — including the ones FinTer does not
/// know — survive the edit. Building the map through [`crate::data::pane_config`] is what
/// keeps `source` and the interval pair consistent between the popup and the Agent.
fn update_pane_config_map(
    pane_id: String,
    config: serde_json::Map<String, serde_json::Value>,
    window: &mut Window,
    cx: &mut App,
) {
    window.defer(cx, move |_window, cx| {
        cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
            let _ = global.view.update(cx, |view, cx| {
                view.handle_pane_event(
                    &PaneGridEvent::UpdateModuleConfig {
                        pane_id,
                        config: serde_json::Value::Object(config),
                    },
                    cx,
                )
            });
        });
    });
}

/// The market-data source a pane's config resolves to, for the popup.
///
/// Reads the `source` key and falls back to the legacy `exchange` key
/// ([`crate::data::source_catalog::MarketSourceId::from_pane_config`]), so a pane saved
/// before sources existed resolves to its venue and the popup can show it as the choice.
fn pane_source_of(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<crate::data::source_catalog::MarketSourceId> {
    config.and_then(crate::data::source_catalog::MarketSourceId::from_pane_config)
}

/// The source a pane's config states *explicitly*, for the bridge.
///
/// Deliberately narrower than [`pane_source_of`]: a layout with no `source` key keeps
/// following the process-wide preference (`FINTER_MARKET_SOURCE` / the stored
/// `marketSource`), which is exactly what it did before the key existed. Only a written
/// `source` pins a pane to that source, so an upgraded layout never starts ignoring a
/// configured feed.
fn pinned_source(
    config: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<crate::data::source_catalog::MarketSourceId> {
    config
        .and_then(|config| config.get(crate::data::source_catalog::SOURCE_KEY))
        .and_then(serde_json::Value::as_str)
        .and_then(crate::data::source_catalog::MarketSourceId::parse)
}

/// Product and symbol a pane lands on after switching venue.
///
/// The pane's current product is kept when the new venue trades it, so changing venue
/// does not silently move the pane to another product; only a venue that cannot serve it
/// falls back to the venue's own default, and the symbol always comes from the product
/// the pane ends up on. Shared by the `Exchange` and `Source` sections, so picking a
/// venue means the same thing whichever section it was picked from.
fn venue_market_selection(
    exchange: &str,
    current_market: crate::data::trade_store::DeskMarket,
    current_symbol: String,
) -> (crate::data::trade_store::DeskMarket, String) {
    use crate::data::trade_store::DeskMarket;
    let market_type = if DeskMarket::desk_markets_for(exchange).contains(&current_market) {
        current_market
    } else {
        DeskMarket::default_for_exchange(exchange)
    };
    // Never borrow another product's symbol: when this product has none the pane keeps
    // its symbol and the desk reports the empty state.
    let symbol = symbol_choices_for_market(exchange, market_type, &current_symbol)
        .into_iter()
        .next()
        .unwrap_or(current_symbol);
    (market_type, symbol)
}

/// Apply a venue change from the pane settings popup's `Exchange` section.
///
/// A pane that reads a venue keeps `source` in step with the venue it now names —
/// otherwise the saved `source` would still point at the old venue and win the next time
/// the pane is built. A pane that reads a declared feed keeps it: the feed is the
/// transport, and the exchange is only the vocabulary it spells symbols in. A layout with
/// no `source` key keeps having none, so a legacy file is not rewritten by an edit it did
/// not ask for.
fn update_exchange_config(
    pane_id: String,
    exchange: String,
    current_market: crate::data::trade_store::DeskMarket,
    current_symbol: String,
    current_source: Option<crate::data::source_catalog::MarketSourceId>,
    window: &mut Window,
    cx: &mut App,
) {
    use crate::data::source_catalog::MarketSourceId;
    let (market_type, symbol) = venue_market_selection(&exchange, current_market, current_symbol);
    let mut config = serde_json::Map::new();
    config.insert(
        "exchange".to_string(),
        serde_json::Value::String(exchange.clone()),
    );
    config.insert("symbol".to_string(), serde_json::Value::String(symbol));
    config.insert(
        "market_type".to_string(),
        serde_json::Value::String(market_type.as_str().to_string()),
    );
    if matches!(current_source, Some(MarketSourceId::Venue(_))) {
        crate::data::pane_config::set_source(&mut config, &MarketSourceId::venue(exchange));
    }
    update_pane_config_map(pane_id, config, window, cx);
}

/// Apply a source selection from the pane settings popup's `Source` section.
///
/// A venue names the venue (`source` plus the legacy `exchange`) and lands on a product
/// and symbol it actually trades. A feed is a transport: it writes `source` and keeps
/// `exchange`, `symbol` and `market_type`, because [`crate::data::feed_sources::FeedSpec`]
/// still spells the pair through the exchange and the product family still classifies the
/// pane.
fn update_source_config(
    pane_id: String,
    source: crate::data::source_catalog::MarketSourceId,
    current_market: crate::data::trade_store::DeskMarket,
    current_symbol: String,
    window: &mut Window,
    cx: &mut App,
) {
    use crate::data::source_catalog::MarketSourceId;
    let mut config = serde_json::Map::new();
    crate::data::pane_config::set_source(&mut config, &source);
    if let MarketSourceId::Venue(exchange) = &source {
        let (market_type, symbol) =
            venue_market_selection(exchange, current_market, current_symbol);
        config.insert("symbol".to_string(), serde_json::Value::String(symbol));
        config.insert(
            "market_type".to_string(),
            serde_json::Value::String(market_type.as_str().to_string()),
        );
    }
    update_pane_config_map(pane_id, config, window, cx);
}

fn timezone_choices() -> &'static [(&'static str, &'static str)] {
    &[
        // UTC
        ("UTC", "UTC"),
        ("GMT", "GMT"),
        // Americas
        ("America/New_York", "New York, United States"),
        ("America/Chicago", "Chicago, United States"),
        ("America/Denver", "Denver, United States"),
        ("America/Los_Angeles", "Los Angeles, United States"),
        ("America/Toronto", "Toronto, Canada"),
        ("America/Vancouver", "Vancouver, Canada"),
        ("America/Sao_Paulo", "São Paulo, Brazil"),
        ("America/Mexico_City", "Mexico City, Mexico"),
        ("America/Buenos_Aires", "Buenos Aires, Argentina"),
        // Europe
        ("Europe/London", "London, United Kingdom"),
        ("Europe/Paris", "Paris, France"),
        ("Europe/Berlin", "Berlin, Germany"),
        ("Europe/Rome", "Rome, Italy"),
        ("Europe/Madrid", "Madrid, Spain"),
        ("Europe/Amsterdam", "Amsterdam, Netherlands"),
        ("Europe/Zurich", "Zurich, Switzerland"),
        ("Europe/Vienna", "Vienna, Austria"),
        ("Europe/Stockholm", "Stockholm, Sweden"),
        ("Europe/Oslo", "Oslo, Norway"),
        ("Europe/Copenhagen", "Copenhagen, Denmark"),
        ("Europe/Helsinki", "Helsinki, Finland"),
        ("Europe/Warsaw", "Warsaw, Poland"),
        ("Europe/Prague", "Prague, Czech Republic"),
        ("Europe/Budapest", "Budapest, Hungary"),
        ("Europe/Athens", "Athens, Greece"),
        ("Europe/Istanbul", "Istanbul, Turkey"),
        ("Europe/Moscow", "Moscow, Russia"),
        // Asia
        ("Asia/Tokyo", "Tokyo, Japan"),
        ("Asia/Shanghai", "Shanghai, China"),
        ("Asia/Hong_Kong", "Hong Kong"),
        ("Asia/Singapore", "Singapore"),
        ("Asia/Seoul", "Seoul, South Korea"),
        ("Asia/Taipei", "Taipei, Taiwan"),
        ("Asia/Bangkok", "Bangkok, Thailand"),
        ("Asia/Jakarta", "Jakarta, Indonesia"),
        ("Asia/Kuala_Lumpur", "Kuala Lumpur, Malaysia"),
        ("Asia/Manila", "Manila, Philippines"),
        ("Asia/Ho_Chi_Minh", "Ho Chi Minh City, Vietnam"),
        ("Asia/Mumbai", "Mumbai, India"),
        ("Asia/Kolkata", "Kolkata, India"),
        ("Asia/Dubai", "Dubai, United Arab Emirates"),
        ("Asia/Tehran", "Tehran, Iran"),
        ("Asia/Karachi", "Karachi, Pakistan"),
        ("Asia/Dhaka", "Dhaka, Bangladesh"),
        // Australia & Pacific
        ("Australia/Sydney", "Sydney, Australia"),
        ("Australia/Melbourne", "Melbourne, Australia"),
        ("Australia/Perth", "Perth, Australia"),
        ("Australia/Brisbane", "Brisbane, Australia"),
        ("Australia/Adelaide", "Adelaide, Australia"),
        ("Pacific/Auckland", "Auckland, New Zealand"),
        ("Pacific/Fiji", "Fiji"),
        ("Pacific/Honolulu", "Honolulu, United States"),
        // Africa
        ("Africa/Cairo", "Cairo, Egypt"),
        ("Africa/Johannesburg", "Johannesburg, South Africa"),
        ("Africa/Lagos", "Lagos, Nigeria"),
        ("Africa/Nairobi", "Nairobi, Kenya"),
        ("Africa/Casablanca", "Casablanca, Morocco"),
        ("Africa/Tunis", "Tunis, Tunisia"),
        ("Africa/Algiers", "Algiers, Algeria"),
    ]
}

// ---------------------------------------------------------------------------
// Pane settings popup sections
//
// One builder per section keeps the popup's visual language in one place. *Which*
// sections a pane gets, and in which order, is data now:
// [`crate::data::module_settings::ModuleSettings::fields`]. The popup walks that
// list and calls one builder per [`SettingField`]; it never matches on a module
// id, so a module added to the table appears here without an edit.
//
// Every list a section renders comes from the shared taxonomy
// ([`crate::data::products`], [`crate::data::product_menu`],
// [`crate::data::source_catalog`]) — never from a local array.
// ---------------------------------------------------------------------------

/// `Module Type`: the pane's module, from the single module list.
fn menu_module_type_section(mut menu: PopupMenu, pane_id: &str, current_type: &str) -> PopupMenu {
    use crate::data::products::PANE_MODULES;
    menu = menu.label("Module Type");
    for module in PANE_MODULES {
        let pane_id = pane_id.to_string();
        let module_type = module.id().to_string();
        let selected = crate::data::pane_layout::module_entry_matches(*module, current_type);
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(module.label())
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    let pane_id = pane_id.clone();
                    let module_type = module_type.clone();
                    window.defer(cx, move |_window, cx| {
                        cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(
                            |global, cx| {
                                let _ = global.view.update(cx, |view, cx| {
                                    view.handle_pane_event(
                                        &PaneGridEvent::SetModuleType {
                                            pane_id,
                                            module_type,
                                        },
                                        cx,
                                    )
                                });
                            },
                        );
                    });
                }),
        );
    }
    menu
}

/// `Exchange`: the venue whose vocabulary the pane reads.
///
/// Rows come from [`crate::data::source_catalog::venues`] — the venue inventory this
/// build can open — and are labelled with the catalog's name for the venue (`Binance
/// USD-M Futures`), never with the raw adapter id (`BINANCEUSDM`), so the venue reads
/// the same here, in the pane title and in the trade desk.
///
/// This section stays visible under a declared feed, because a feed is a transport and
/// not a venue: the entry still needs the exchange to spell the pair
/// (`FeedSpec::vendor_symbol`) and the product family still classifies the pane.
fn menu_exchange_section(mut menu: PopupMenu, ctx: &PaneSettingsContext) -> PopupMenu {
    menu = menu.separator().label("Exchange");
    for entry in crate::data::source_catalog::venues() {
        let Some(venue) = entry.id.venue_id().map(str::to_string) else {
            continue;
        };
        let pane_id = ctx.pane_id.clone();
        let selected = ctx.exchange.eq_ignore_ascii_case(&venue);
        let current_symbol = ctx.symbol.clone();
        let current_market = ctx.market_type;
        let current_source = ctx.source.clone();
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(entry.label.clone())
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    update_exchange_config(
                        pane_id.clone(),
                        venue.clone(),
                        current_market,
                        current_symbol.clone(),
                        current_source.clone(),
                        window,
                        cx,
                    );
                }),
        );
    }
    menu
}

/// `Type`: the product family the pane is classified on.
///
/// Entries come from [`crate::data::product_menu`], which filters the venue's
/// advertised products through the module capability matrix: a `Type` the module
/// cannot serve is never listed, and a module with nothing to serve gets no
/// section. Selecting one writes the persisted `market_type` key.
fn menu_product_type_section(
    mut menu: PopupMenu,
    pane_id: &str,
    exchange: &str,
    module: crate::data::products::ModuleKind,
    current_market: crate::data::trade_store::DeskMarket,
) -> PopupMenu {
    let entries = crate::data::product_menu::product_entries(exchange, module);
    if entries.is_empty() {
        return menu;
    }
    menu = menu.separator().label("Type");
    for entry in entries {
        let pane_id = pane_id.to_string();
        let selected = entry.market == current_market;
        let value = entry.market.as_str().to_string();
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(entry.label)
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    update_pane_config(
                        pane_id.clone(),
                        "market_type",
                        serde_json::Value::String(value.clone()),
                        window,
                        cx,
                    );
                }),
        );
    }
    menu
}

/// `Symbol`: the instrument, already filtered by the caller's market selection.
///
/// An empty list is shown as an empty list: the venue has no symbol in the
/// pane's product, and offering another product's symbols would be a lie.
fn menu_symbol_section(
    mut menu: PopupMenu,
    pane_id: &str,
    current_symbol: &str,
    symbols: Vec<String>,
) -> PopupMenu {
    menu = menu.label("Symbol");
    if symbols.is_empty() {
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new("No symbol in this product").disabled(true),
        );
        return menu;
    }
    for symbol in symbols {
        let pane_id = pane_id.to_string();
        let selected = current_symbol == symbol;
        let value = symbol.clone();
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(symbol.clone())
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    update_pane_config(
                        pane_id.clone(),
                        "symbol",
                        serde_json::Value::String(value.clone()),
                        window,
                        cx,
                    );
                }),
        );
    }
    menu
}

/// `Chart Type`: the candle rendering, for chart panes only.
fn menu_candle_type_section(
    mut menu: PopupMenu,
    pane_id: &str,
    current_chart_type: &str,
) -> PopupMenu {
    menu = menu.label("Chart Type");
    for (value, label) in CANDLE_TYPES {
        let pane_id = pane_id.to_string();
        let selected = current_chart_type == value;
        let value = value.to_string();
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(label)
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    update_pane_config(
                        pane_id.clone(),
                        "type",
                        serde_json::Value::String(value.clone()),
                        window,
                        cx,
                    );
                }),
        );
    }
    menu
}

/// Everything one pane's settings popup reads.
///
/// Assembled by the renderer from the pane's saved config plus the resolved market and
/// source, so the popup is a pure function of the pane's state and the taxonomies: no
/// builder has to reach back into the pane tree, and the whole menu is testable.
struct PaneSettingsContext {
    pane_id: String,
    /// The pane's `module_type`, as saved.
    module_type: String,
    /// The market-data source the config names ([`crate::data::source_catalog`]).
    source: Option<crate::data::source_catalog::MarketSourceId>,
    /// The venue whose vocabulary the pane reads.
    exchange: String,
    /// The resolved product family.
    market_type: crate::data::trade_store::DeskMarket,
    symbol: String,
    timeframe: String,
    chart_type: String,
    timezone: String,
}

/// The pane settings popup: one section per field the module declares.
///
/// The section list and its order come from
/// [`crate::data::module_settings::settings_for`], never from a `match` on the pane's
/// `module_type`. A module with no row is not a market module — an agent pane keeps its
/// conversation section and a clock its timezone — so those two answer for themselves and
/// everything else gets no market section at all.
fn pane_settings_menu(
    menu: PopupMenu,
    ctx: &PaneSettingsContext,
    agent_view: Option<Entity<crate::components::ui::agent_panel::AgentPanel>>,
    cx: &App,
) -> PopupMenu {
    // The module list belongs to every pane, including the ones with no row here: a
    // clock, a newsfeed or a market-cap pane still has to be switchable to something
    // else. `settings_for` answers for the market modules below, and their rows carry
    // `SettingField::ModuleType` themselves.
    if crate::data::pane_layout::is_agent_type(&ctx.module_type) {
        let menu = menu_module_type_section(menu, &ctx.pane_id, &ctx.module_type);
        return menu_agent_conversations_section(menu, agent_view, cx);
    }
    if crate::data::pane_layout::normalize_module_type(&ctx.module_type) == "time" {
        let menu = menu_module_type_section(menu, &ctx.pane_id, &ctx.module_type);
        return menu_timezone_section(menu, &ctx.pane_id, &ctx.timezone);
    }

    let Some(settings) = crate::data::module_settings::settings_for(&ctx.module_type) else {
        // A module with no market data (market cap, newsfeed, sentiment, alerts,
        // history): the module list and nothing else, because a source, a product or a
        // symbol would be a lie for it.
        return menu_module_type_section(menu, &ctx.pane_id, &ctx.module_type);
    };

    let mut menu = menu;
    for field in settings.fields {
        menu = match *field {
            SettingField::ModuleType => {
                menu_module_type_section(menu, &ctx.pane_id, &ctx.module_type)
            }
            SettingField::Source => menu_source_section(menu, ctx, settings.required),
            SettingField::Exchange => menu_exchange_section(menu, ctx),
            SettingField::Product => {
                match crate::data::products::ModuleKind::from_pane_type(&ctx.module_type) {
                    Some(module) => menu_product_type_section(
                        menu,
                        &ctx.pane_id,
                        &ctx.exchange,
                        module,
                        ctx.market_type,
                    ),
                    None => menu,
                }
            }
            SettingField::Symbol => menu_symbol_section(
                menu,
                &ctx.pane_id,
                &ctx.symbol,
                symbol_choices_for_market(&ctx.exchange, ctx.market_type, &ctx.symbol),
            ),
            SettingField::Timeframe => menu_timeframe_section(menu, ctx),
            SettingField::ChartType => {
                menu_candle_type_section(menu, &ctx.pane_id, &ctx.chart_type)
            }
        };
    }
    menu
}

/// `Source`: the transport the pane's market data comes from.
///
/// Venues first — reading a venue through ccxt is the default, and it is what a layout
/// with no `source` key already does — then the declared feeds
/// ([`crate::data::source_catalog::sources`], read fresh so a feed added or removed on
/// the settings page shows up immediately).
///
/// A source that cannot serve `required` is *shown and disabled*, labelled with the
/// channels it does declare: hiding it would leave the operator wondering why their feed
/// is missing, and offering it would let them point a chart at a feed that has no candles.
fn menu_source_section(
    mut menu: PopupMenu,
    ctx: &PaneSettingsContext,
    required: crate::data::source_catalog::ChannelSet,
) -> PopupMenu {
    use crate::data::source_catalog::{self, MarketSourceId};

    menu = menu.separator().label("Source");
    for entry in source_catalog::venues() {
        let Some(venue) = entry.id.venue_id().map(str::to_string) else {
            continue;
        };
        let (label, unusable) = source_row(&entry, required);
        let item = gpui_component::menu::PopupMenuItem::new(label)
            .checked(ctx.source.as_ref() == Some(&entry.id))
            .disabled(unusable);
        menu = menu.item(if unusable {
            item
        } else {
            let pane_id = ctx.pane_id.clone();
            let current_symbol = ctx.symbol.clone();
            let current_market = ctx.market_type;
            item.on_click(move |_event, window, cx| {
                update_source_config(
                    pane_id.clone(),
                    MarketSourceId::Venue(venue.clone()),
                    current_market,
                    current_symbol.clone(),
                    window,
                    cx,
                );
            })
        });
    }

    let feeds = source_catalog::feeds();
    if feeds.is_empty() {
        menu =
            menu.item(gpui_component::menu::PopupMenuItem::new("No declared feed").disabled(true));
    } else {
        menu = menu.label("Feeds");
    }
    for entry in feeds {
        let (label, unusable) = source_row(&entry, required);
        let item = gpui_component::menu::PopupMenuItem::new(label)
            .checked(ctx.source.as_ref() == Some(&entry.id))
            .disabled(unusable);
        menu = menu.item(if unusable {
            item
        } else {
            let pane_id = ctx.pane_id.clone();
            let source = entry.id.clone();
            let current_symbol = ctx.symbol.clone();
            let current_market = ctx.market_type;
            item.on_click(move |_event, window, cx| {
                update_source_config(
                    pane_id.clone(),
                    source.clone(),
                    current_market,
                    current_symbol.clone(),
                    window,
                    cx,
                );
            })
        });
    }

    // A feed's cadence is a property of the declared entry, not a pane choice, so it is
    // read out rather than offered: "why is this slower than the venue" has to be
    // answerable from the pane.
    if let Some(source) = ctx.source.as_ref()
        && let Some(readout) = crate::data::source_catalog::cadence_readout(source, required)
    {
        menu = menu.item(gpui_component::menu::PopupMenuItem::new(readout).disabled(true));
    }
    menu
}

/// Label and disabled state of one source row.
///
/// A source that speaks every required channel is offered; one that does not is disabled
/// and says which channels it declares instead of the ones it is missing.
fn source_row(
    entry: &crate::data::source_catalog::SourceEntry,
    required: crate::data::source_catalog::ChannelSet,
) -> (String, bool) {
    if entry.capabilities.speaks(required) {
        (entry.label.clone(), false)
    } else {
        (
            format!(
                "{} · declares {}",
                entry.label,
                entry.capabilities.channels.describe()
            ),
            true,
        )
    }
}

/// `Timeframe`: the interval vocabulary of the chosen source.
///
/// A venue offers [`crate::data::source_catalog::TIMEFRAMES`] — the same list the chart
/// toolbar shows — and a feed offers the keys of its `timeframe` map, because those are
/// the words it can translate (`FeedSpec::vendor_timeframe`). Writing one sets both
/// `interval` and `timeframe` ([`crate::data::pane_config::set_timeframe`]), so the file
/// never says two different things.
fn menu_timeframe_section(mut menu: PopupMenu, ctx: &PaneSettingsContext) -> PopupMenu {
    let Some(timeframes) = crate::data::source_catalog::timeframes(ctx.source.as_ref()) else {
        // The source is not declared (a feed id that is gone): the pane already says so,
        // and there is no vocabulary to offer.
        return menu;
    };
    menu = menu.separator().label("Timeframe");
    for timeframe in timeframes {
        let pane_id = ctx.pane_id.clone();
        let selected = ctx.timeframe == timeframe;
        let value = timeframe.clone();
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(timeframe)
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    let mut config = serde_json::Map::new();
                    crate::data::pane_config::set_timeframe(&mut config, &value);
                    update_pane_config_map(pane_id.clone(), config, window, cx);
                }),
        );
    }
    menu
}

/// `Timezone`: the clock pane's zone.
fn menu_timezone_section(mut menu: PopupMenu, pane_id: &str, current_timezone: &str) -> PopupMenu {
    menu = menu.separator().label("Timezone");
    for (tz_val, tz_lbl) in timezone_choices() {
        let pane_id = pane_id.to_string();
        let selected = current_timezone == *tz_val;
        let value = tz_val.to_string();
        let item_label = if *tz_val == *tz_lbl {
            tz_val.to_string()
        } else {
            format!("{tz_val} ({tz_lbl})")
        };
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new(item_label)
                .checked(selected)
                .on_click(move |_event, window, cx| {
                    update_pane_config(
                        pane_id.clone(),
                        "timezone",
                        serde_json::Value::String(value.clone()),
                        window,
                        cx,
                    );
                }),
        );
    }
    menu
}

/// `Conversations`: the agent pane's saved conversations.
///
/// A dashboard can host several agent panes and each one keeps its own
/// conversation, so the section only ever touches `agent_view` — the panel that
/// owns this popup.
fn menu_agent_conversations_section(
    mut menu: PopupMenu,
    agent_view: Option<Entity<crate::components::ui::agent_panel::AgentPanel>>,
    cx: &App,
) -> PopupMenu {
    menu = menu.separator().label("Conversations");
    let current_conv_id = agent_view
        .as_ref()
        .and_then(|agent| agent.read(cx).current_conversation_id());
    let is_new = current_conv_id.is_none();

    {
        let agent_view = agent_view.clone();
        menu = menu.item(
            gpui_component::menu::PopupMenuItem::new("New conversation")
                .checked(is_new)
                .on_click(move |_event, _window, cx| {
                    if let Some(agent) = &agent_view {
                        agent.update(cx, |panel, cx| panel.start_new_conversation(cx));
                    }
                }),
        );
    }

    let saved = crate::data::agent::load_all_conversations();
    if saved.is_empty() {
        menu = menu
            .item(gpui_component::menu::PopupMenuItem::new("No past conversations").disabled(true));
    } else {
        for conversation in saved {
            let conversation_id = conversation.id.clone();
            let is_selected = current_conv_id.as_deref() == Some(&conversation_id);
            let label = if conversation.title.trim().is_empty() {
                format!("Chat ({})", conversation.updated_at)
            } else {
                format!("{} ({})", conversation.title, conversation.updated_at)
            };
            let agent_view = agent_view.clone();
            menu = menu.item(
                gpui_component::menu::PopupMenuItem::new(label)
                    .checked(is_selected)
                    .on_click(move |_event, _window, cx| {
                        if let Some(agent) = &agent_view {
                            agent.update(cx, |panel, cx| {
                                panel.load_conversation(&conversation_id, cx)
                            });
                        }
                    }),
            );
        }
    }
    menu
}

/// Normalize an exchange id to the spelling the `api-service` / CCXT
/// endpoints expect. Gate.io was renamed to Gate in CCXT, so the legacy
/// `gateio` id (still present in older saved layouts) must be sent as `gate`.
pub(crate) fn api_exchange_id(exchange: &str) -> String {
    let ex = exchange.trim().to_lowercase();
    match ex.as_str() {
        "gateio" => "gate".to_string(),
        _ => ex,
    }
}

/// Pairs a pane can pick before its venue's catalogue has loaded.
///
/// The symbol catalogue is process-cached and never persisted
/// ([`crate::data::gateway_registry::GatewayRegistry::symbols_loaded`]), so a cold start,
/// Guest Mode with no reachable catalogue, or an offline launch has none at all. Without
/// a fallback the `Symbol` section of the primary module would read "No symbol in this
/// product" on first launch and the user could not set a symbol. The list is spot-major
/// because most panes are spot; every entry is filtered through
/// [`crate::data::trade_store::symbol_fits_market`], so a futures pane is never offered a
/// pair its product does not trade. This is the only copy of the list.
const BOOTSTRAP_SYMBOLS: &[&str] = &[
    "BTC/USDT",
    "ETH/USDT",
    "SOL/USDT",
    "BNB/USDT",
    "XRP/USDT",
    "DOGE/USDT",
    "ADA/USDT",
];

/// Symbols of `exchange` that belong to `market_type`.
///
/// Two states, deliberately distinguished:
///
/// - **Catalogue not loaded yet** — a cold start, Guest Mode with no reachable catalogue,
///   or offline. The pane's current symbol comes first, then [`BOOTSTRAP_SYMBOLS`], both
///   filtered by product class, so the pane stays configurable.
/// - **Catalogue loaded** — the venue answered, and its list is the truth. An empty
///   result is then honest (the venue has no instrument in that product) and is never
///   padded with another product's symbols.
///
/// Filtering is [`crate::data::trade_store::symbols_for_market`] /
/// [`crate::data::trade_store::symbol_fits_market`], the rule the trade desk applies, so
/// the menu cannot offer a futures symbol to a spot pane.
fn symbol_choices_for_market(
    exchange: &str,
    market_type: crate::data::trade_store::DeskMarket,
    current_symbol: &str,
) -> Vec<String> {
    let exchange = api_exchange_id(exchange);
    let registry = crate::data::gateway_registry::GatewayRegistry::global();
    let loaded = registry.symbols_loaded(&exchange);
    let infos = registry.symbol_infos(&exchange);
    symbol_choices(&exchange, market_type, current_symbol, loaded, &infos)
}

/// [`symbol_choices_for_market`]'s rule, over an explicit catalogue state.
///
/// Split out so both branches are unit tests rather than claims: the registry is
/// process-wide and cannot be put into a "loaded but empty" state from a test.
fn symbol_choices(
    exchange: &str,
    market_type: crate::data::trade_store::DeskMarket,
    current_symbol: &str,
    loaded: bool,
    infos: &[SymbolInfo],
) -> Vec<String> {
    if loaded {
        return crate::data::trade_store::symbols_for_market(exchange, market_type, infos);
    }
    let mut choices: Vec<String> = Vec::new();
    let current = current_symbol.trim();
    if !current.is_empty()
        && crate::data::trade_store::symbol_fits_market(exchange, market_type, current)
    {
        choices.push(current.to_string());
    }
    for symbol in BOOTSTRAP_SYMBOLS {
        if choices.iter().any(|offered| offered == symbol) {
            continue;
        }
        if crate::data::trade_store::symbol_fits_market(exchange, market_type, symbol) {
            choices.push((*symbol).to_string());
        }
    }
    choices
}

/// Title-bar text for a pane module.
///
/// Market modules used to render exchange and asset icons; the title bar now
/// names the module in text. `timezone` is only consumed by the clock module.
pub(crate) fn module_title(module_type: &str, timezone: &str) -> String {
    match module_type.to_lowercase().as_str() {
        "" | "empty" => "Select Module".to_string(),
        "chart" => "Chart".to_string(),
        "ticker" => "Ticker".to_string(),
        "orderbook" => "Order Book".to_string(),
        "trades" | "tape" => "Trades".to_string(),
        "execution" | "tradedesk" => "Trade Desk".to_string(),
        "positions" => "Positions".to_string(),
        "watchlist" => "Watchlist".to_string(),
        "marketcap" => "Market Cap".to_string(),
        "newsfeed" => "Newsfeed".to_string(),
        "feargreed" => "Fear & Greed Index".to_string(),
        "agent" | "ai" | "assistant" => "AI Agent".to_string(),
        "time" | "clock" => timezone.replace('/', ", ").replace('_', " "),
        other => other.to_string(),
    }
}

use std::sync::mpsc::{Receiver, Sender};

pub struct PendingGridEvents {
    pub tx: Sender<PaneGridEvent>,
    pub rx: Receiver<PaneGridEvent>,
}
impl Default for PendingGridEvents {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx }
    }
}
impl gpui::Global for PendingGridEvents {}

#[derive(Clone)]
pub enum PaneGridEvent {
    UpdateModuleConfig {
        pane_id: String,
        config: serde_json::Value,
    },
    SetModuleType {
        pane_id: String,
        module_type: String,
    },
    ToggleMaximize {
        pane_id: String,
    },
    SplitPane {
        pane_id: String,
        axis: Axis,
    },
    SplitMatrix {
        pane_id: String,
        rows: usize,
        cols: usize,
    },
    ClosePane {
        pane_id: String,
    },
    SetActivePane {
        pane_id: String,
    },
    SwapPanes {
        id_a: String,
        id_b: String,
    },
    DropSplit {
        target_pane_id: String,
        dragged_pane_id: String,
        region: String,
    },
    ResizeSplit {
        split_id: String,
        ratio: f32,
    },
    EndResize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DragPane(pub String);

impl EventEmitter<PaneGridEvent> for PaneGridRenderer {}

impl PaneGridRenderer {
    pub fn new() -> Self {
        Self {
            tree: None,
            active_pane_id: None,
            resizing: None,
            dragged_pane: std::rc::Rc::new(std::cell::RefCell::new(None)),
            maximized_pane: None,
            matrix_hover: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            chart_views: std::rc::Rc::new(
                std::cell::RefCell::new(std::collections::HashMap::new()),
            ),
            ticker_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            orderbook_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            agent_views: std::rc::Rc::new(
                std::cell::RefCell::new(std::collections::HashMap::new()),
            ),
            tape_views: std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::new())),
            execution_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            positions_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            watchlist_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            market_cap_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            newsfeed_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            clock_views: std::rc::Rc::new(
                std::cell::RefCell::new(std::collections::HashMap::new()),
            ),
            fear_greed_views: std::rc::Rc::new(std::cell::RefCell::new(
                std::collections::HashMap::new(),
            )),
            agent_context: None,
            dashboard_id: None,
            timezone: "UTC".into(),
            sound_alerts_enabled: true,
        }
    }

    /// Bounded serializable market snapshots from every loaded module in this dashboard.
    pub fn agent_market_snapshot(&self, cx: &App) -> serde_json::Value {
        let tickers = self.ticker_views.borrow().iter().map(|(pane_id, state)| {
            serde_json::json!({"pane_id": pane_id, "type": "ticker", "data": state.entity.read(cx).agent_snapshot()})
        }).collect::<Vec<_>>();
        let charts = self.chart_views.borrow().iter().map(|(pane_id, state)| {
            serde_json::json!({"pane_id": pane_id, "type": "chart", "data": state.entity.read(cx).agent_snapshot()})
        }).collect::<Vec<_>>();
        let order_books = self.orderbook_views.borrow().iter().map(|(pane_id, state)| {
            serde_json::json!({"pane_id": pane_id, "type": "orderbook", "data": state.entity.read(cx).agent_snapshot()})
        }).collect::<Vec<_>>();
        let tapes = self.tape_views.borrow().iter().map(|(pane_id, state)| {
            serde_json::json!({"pane_id": pane_id, "type": "tape", "data": state.entity.read(cx).agent_snapshot()})
        }).collect::<Vec<_>>();
        let news = self.newsfeed_views.borrow().iter().map(|(pane_id, state)| {
            serde_json::json!({"pane_id": pane_id, "type": "newsfeed", "data": state.entity.read(cx).agent_snapshot()})
        }).collect::<Vec<_>>();
        let fear_greed = self.fear_greed_views.borrow().iter().map(|(pane_id, state)| {
            serde_json::json!({"pane_id": pane_id, "type": "fear_greed", "data": state.entity.read(cx).agent_snapshot()})
        }).collect::<Vec<_>>();
        serde_json::json!({"tickers": tickers, "charts": charts, "order_books": order_books, "tapes": tapes, "news": news, "fear_greed": fear_greed})
    }

    /// Clone the chart entity for a pane without holding a `chart_views` borrow
    /// while the caller mutates layout state.
    pub fn chart_for_pane(
        &self,
        pane_id: &str,
    ) -> Option<Entity<crate::components::ui::chart_panel::ChartPanel>> {
        self.chart_views
            .borrow()
            .get(pane_id)
            .map(|state| state.entity.clone())
    }

    /// Recursively look up the module type for a pane id in the current tree.
    pub fn pane_module_type(&self, pane_id: &str) -> Option<String> {
        fn find(node: &PaneNode, pane_id: &str) -> Option<String> {
            match node {
                PaneNode::Pane { id, data } if id == pane_id => {
                    Some(data.module_type.clone().unwrap_or_default())
                }
                PaneNode::Pane { .. } => None,
                PaneNode::Split { a, b, .. } => find(a, pane_id).or_else(|| find(b, pane_id)),
            }
        }
        self.tree.as_ref().and_then(|tree| find(tree, pane_id))
    }

    /// Publish the workspace snapshot to every Agent pane on this dashboard.
    ///
    /// The snapshot is retained so a pane created later renders with the same
    /// context instead of waiting for the next refresh tick.
    pub fn set_agent_context(&mut self, context: serde_json::Value, cx: &mut Context<Self>) {
        self.agent_context = Some(context);
        let snapshot = self
            .agent_context
            .clone()
            .unwrap_or(serde_json::Value::Null);
        // Collect first: updating a panel must not keep the map borrowed.
        let panels: Vec<Entity<crate::components::ui::agent_panel::AgentPanel>> = self
            .agent_views
            .borrow()
            .values()
            .map(|state| state.entity.clone())
            .collect();
        for panel in panels {
            panel.update(cx, |panel, _| panel.set_context(snapshot.clone()));
        }
    }

    pub fn set_tree(&mut self, tree: PaneNode, cx: &mut Context<Self>) {
        fn collect_modules(
            node: &PaneNode,
            modules: &mut std::collections::HashMap<String, String>,
        ) {
            match node {
                PaneNode::Pane { id, data } => {
                    modules.insert(
                        id.clone(),
                        data.module_type
                            .as_deref()
                            .unwrap_or("empty")
                            .to_lowercase(),
                    );
                }
                PaneNode::Split { a, b, .. } => {
                    collect_modules(a, modules);
                    collect_modules(b, modules);
                }
            }
        }

        let mut modules = std::collections::HashMap::new();
        collect_modules(&tree, &mut modules);

        // Releasing a cached state drops its panel and bridge. Bridge::drop cancels
        // the WebSocket supervisor, while MarketCapPanel::drop cancels its syncer.
        self.chart_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "chart"));
        self.ticker_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "ticker"));
        self.orderbook_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "orderbook"));
        self.agent_views.borrow_mut().retain(|id, _| {
            modules
                .get(id)
                .is_some_and(|m| crate::data::pane_layout::is_agent_type(m))
        });
        self.tape_views.borrow_mut().retain(|id, _| {
            modules
                .get(id)
                .is_some_and(|m| m == "trades" || m == "tape")
        });
        self.watchlist_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "watchlist"));
        self.market_cap_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "marketcap"));
        self.newsfeed_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "newsfeed"));
        self.clock_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "time" || m == "clock"));
        self.fear_greed_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "feargreed"));

        self.positions_views
            .borrow_mut()
            .retain(|id, _| modules.get(id).is_some_and(|m| m == "positions"));
        self.execution_views.borrow_mut().retain(|id, state| {
            fn matches_config(node: &PaneNode, id: &str, state: &ExecutionViewState) -> bool {
                match node {
                    PaneNode::Pane { id: pane_id, data } if pane_id == id => {
                        let config = data.config.as_object();
                        matches!(
                            data.module_type
                                .as_deref()
                                .unwrap_or("")
                                .to_lowercase()
                                .as_str(),
                            "execution" | "tradedesk"
                        ) && config_str(config, "exchange", "binance") == state.exchange
                            && config_str(config, "symbol", "BTC/USDT") == state.symbol
                    }
                    PaneNode::Split { a, b, .. } => {
                        matches_config(a, id, state) || matches_config(b, id, state)
                    }
                    _ => false,
                }
            }
            matches_config(&tree, id, state)
        });
        self.tree = Some(tree);
        cx.notify();
    }

    fn render_placeholder_selector(
        &self,
        pane_id: &str,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::data::products::PANE_MODULES;

        let theme = cx.theme().clone();
        let colors = &theme.colors;

        // The rows come from the single module list, so every module the pane
        // settings offer is selectable from an empty pane.
        //
        // Only show a grid when all of its rows fit inside the pane. Otherwise
        // use denser columns, or the dropdown for very small panes.
        let spacious_columns = if width >= 540.0 && height >= 340.0 {
            Some(3)
        } else if width >= 380.0 && height >= 500.0 {
            Some(2)
        } else {
            None
        };
        let compact_columns = if width >= 400.0 && height >= 200.0 {
            Some(3)
        } else if width >= 280.0 && height >= 290.0 {
            Some(2)
        } else if width >= 180.0 && height >= 550.0 {
            Some(1)
        } else {
            None
        };

        if let Some(columns) = spacious_columns {
            let rows = PANE_MODULES.chunks(columns);

            let mut grid_div = div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .w_full()
                .max_w(px(580.0));

            for row in rows {
                let mut row_div = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .w_full();
                for module in row {
                    let mod_id = module.id();
                    let label = module.label();
                    let desc = module.description();
                    let target_pane_id = pane_id.to_string();
                    let mod_id_str = mod_id.to_string();
                    let card = div()
                        .id(ElementId::Name(format!("placeholder-card-{pane_id}-{mod_id}").into()))
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .p(px(8.0))

                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.muted.opacity(0.2))
                        .cursor_pointer()
                        .hover(|s| s.border_color(colors.primary).bg(colors.muted.opacity(0.55)))
                        .on_mouse_down(MouseButton::Left, cx.listener({
                            let target_pane_id = target_pane_id.clone();
                            let mod_id_str = mod_id_str.clone();
                            move |_this, _event, window, cx| {
                                let target_pane_id = target_pane_id.clone();
                                let mod_id_str = mod_id_str.clone();
                                window.defer(cx, move |_win, cx| {
                                    cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                        let _ = global.view.update(cx, |view, cx| {
                                            view.handle_pane_event(
                                                &PaneGridEvent::SetModuleType {
                                                    pane_id: target_pane_id,
                                                    module_type: mod_id_str,
                                                },
                                                cx,
                                            );
                                        });
                                    });
                                });
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors.foreground)
                                        .child(label)
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(colors.muted_foreground)
                                        .truncate()
                                        .child(desc)
                                )
                        );
                    row_div = row_div.child(card);
                }
                grid_div = grid_div.child(row_div);
            }

            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .p(px(8.0))
                .bg(colors.background)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(2.0))
                        .mb(px(8.0))
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .bg(colors.primary.opacity(0.12))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(colors.primary)
                                .child("EMPTY WORKSPACE PANE"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.foreground)
                                .child("Select a module to display"),
                        ),
                )
                .child(grid_div)
                .into_any_element()
        } else if let Some(columns) = compact_columns {
            let rows = PANE_MODULES.chunks(columns);

            let mut list_div = div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .w_full()
                .max_w(px(580.0));

            for row in rows {
                let mut row_div = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .gap(px(3.0))
                    .w_full();
                for module in row {
                    let mod_id = module.id();
                    let label = module.label();
                    let target_pane_id = pane_id.to_string();
                    let mod_id_str = mod_id.to_string();
                    let item = div()
                        .id(ElementId::Name(format!("compact-pick-{pane_id}-{mod_id}").into()))
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .py(px(4.0))

                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.muted.opacity(0.2))
                        .cursor_pointer()
                        .hover(|s| s.border_color(colors.primary).bg(colors.muted.opacity(0.5)))
                        .on_mouse_down(MouseButton::Left, cx.listener({
                            let target_pane_id = target_pane_id.clone();
                            let mod_id_str = mod_id_str.clone();
                            move |_this, _event, window, cx| {
                                let target_pane_id = target_pane_id.clone();
                                let mod_id_str = mod_id_str.clone();
                                window.defer(cx, move |_win, cx| {
                                    cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                        let _ = global.view.update(cx, |view, cx| {
                                            view.handle_pane_event(
                                                &PaneGridEvent::SetModuleType {
                                                    pane_id: target_pane_id,
                                                    module_type: mod_id_str,
                                                },
                                                cx,
                                            );
                                        });
                                    });
                                });
                            }
                        }))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.foreground)
                                .truncate()
                                .child(label)
                        );
                    row_div = row_div.child(item);
                }
                list_div = list_div.child(row_div);
            }

            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .p(px(6.0))
                .bg(colors.background)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.muted_foreground)
                        .mb(px(4.0))
                        .child("Select Module"),
                )
                .child(list_div)
                .into_any_element()
        } else {
            let target_pane_id = pane_id.to_string();
            let btn = Button::new(ElementId::Name(format!("mini-pick-btn-{pane_id}").into()))
                .label("Select Module")
                .xsmall()
                .ghost()
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(Corner::BottomLeft, move |mut menu, _window, _cx| {
                    for module in PANE_MODULES {
                        let mod_id = module.id();
                        let label = module.label();
                        let target_pane_id = target_pane_id.clone();
                        let mod_id_str = mod_id.to_string();
                        menu = menu.item(
                            gpui_component::menu::PopupMenuItem::new(label)
                                .on_click(move |_event, window, cx| {
                                    let target_pane_id = target_pane_id.clone();
                                    let mod_id_str = mod_id_str.clone();
                                    window.defer(cx, move |_window, cx| {
                                        cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                            let _ = global.view.update(cx, |view, cx| {
                                                view.handle_pane_event(
                                                    &PaneGridEvent::SetModuleType {
                                                        pane_id: target_pane_id,
                                                        module_type: mod_id_str,
                                                    },
                                                    cx,
                                                );
                                            });
                                        });
                                    });
                                }),
                        );
                    }
                    menu
                });

            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(4.0))
                .bg(colors.background)
                .child(btn)
                .into_any_element()
        }
    }

    fn render_node(
        &self,
        node: &PaneNode,
        current_size: gpui::Size<f32>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match node {
            PaneNode::Pane { id, data } => {
                let theme = cx.theme().clone();
                let module_type = data.module_type.as_deref().unwrap_or("Empty");
                let content_w = (current_size.width - 6.0).max(10.0);
                let content_h = (current_size.height - 6.0 - 33.0).max(10.0);

                let is_empty = module_type.eq_ignore_ascii_case("empty") || module_type.is_empty();
                let pane_id = id.clone();
                let split_h_id = pane_id.clone();
                let split_v_id = pane_id.clone();
                let close_id = pane_id.clone();
                let click_id = pane_id.clone();
                let chart_timeframe = data
                    .config
                    .as_object()
                    .and_then(|config| config.get("interval"))
                    .and_then(|value| value.as_str())
                    .unwrap_or("1m")
                    .to_string();
                let config_map = data.config.as_object();
                let chart_type = config_str(config_map, "type", "candle_solid");
                let current_exchange = config_str(config_map, "exchange", "binance");
                let current_symbol = config_str(config_map, "symbol", "BTC/USDT");
                let current_market_type = resolve_market_type(
                    config_map,
                    &current_exchange,
                    &current_symbol,
                    module_type,
                );
                let current_timezone = config_str(config_map, "timezone", &self.timezone);

                let is_active = self.active_pane_id.as_ref() == Some(&pane_id);
                let grid_entity = cx.entity();
                let chart_entity = self.chart_for_pane(&pane_id);
                let matrix_hover = self.matrix_hover.clone();
                let is_dragged = *self.dragged_pane.borrow() == Some(pane_id.clone());
                let border_color = if is_active {
                    theme.colors.primary
                } else {
                    theme.colors.border
                };
                let title_bg = if is_active {
                    theme.colors.primary
                } else {
                    theme.colors.muted
                };
                let title_fg = if is_active {
                    theme.colors.primary_foreground
                } else {
                    theme.colors.muted_foreground
                };

                let is_market_module = matches!(
                    module_type.to_lowercase().as_str(),
                    "chart"
                        | "ticker"
                        | "orderbook"
                        | "trades"
                        | "tape"
                        | "execution"
                        | "tradedesk"
                );
                if is_market_module {
                    crate::data::gateway_registry::GatewayRegistry::global()
                        .prefetch_symbols(&current_exchange);
                }

                // A source that cannot speak this module's channels earns an honest empty
                // state instead of a bridge that could only ever be silent: a feed that
                // never declared `ohlcv` will never send a candle, so a spinner there
                // would be a lie about a source the operator chose on purpose. The gate
                // is the same one the popup disables rows with, so the two agree.
                let pane_source = pane_source_of(config_map);
                let unavailable: Option<gpui::AnyElement> = pane_source
                    .as_ref()
                    .and_then(|source| {
                        crate::data::source_catalog::unavailable_reason(
                            source,
                            crate::data::module_settings::required_channels(module_type),
                        )
                    })
                    .map(|reason| {
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .p(px(16.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(module_title(module_type, &current_timezone)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(reason),
                            )
                            .into_any_element()
                    });

                div()
                    .id(ElementId::Name(format!("pane-wrapper-{pane_id}").into()))
                    .size_full()
                    // Account for this wrapper's horizontal padding so a maximized pane
                    // remains inside the pane-grid bounds after response remeasurement.
                    .w(px(content_w))
                    .max_w_full()
                    .flex_none()
                    .p(px(3.0))
                    .when(is_dragged, |this| {
                        this.child(
                            div()
                                .size_full()
                                .border_2()
                                .border_dashed()
                                .border_color(theme.colors.border.opacity(0.5))
                                .bg(theme.colors.muted.opacity(0.2))
                                ,
                        )
                    })
                    .when(!is_dragged, |this| {
                        this.child(
                            div()
                                .id(ElementId::Name(format!("pane-container-{pane_id}").into()))
                            .w_full()
                            .min_w_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_this, _event, _win, cx| {
                                    cx.emit(PaneGridEvent::SetActivePane {
                                        pane_id: click_id.clone(),
                                    });
                                }),
                            )
                            .size_full()
                            // `pane-wrapper` has 3px padding on each side; use its inner width.
                            .w(px(content_w))
                            .max_w_full()
                            .flex_none()
                            .bg(theme.colors.background)
                            .border_2()
                            .border_color(border_color)

                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                // Unified Title Bar
                        div()
                            .id(ElementId::Name(format!("titlebar-{pane_id}").into()))
                            // Keep this row at the pane width even when response content
                            // causes a new intrinsic-size measurement.
                            .w_full()
                            .min_w_full()
                            .flex_none()
                            .flex_shrink_0()
                            .h(px(33.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .bg(title_bg)
                            .text_color(title_fg)
                            .border_b_1()
                            .border_color(theme.colors.border)
                            .drag_over::<DragPane>(|style, _drag, _win, _cx| style.bg(gpui::rgba(0x4ade8055)))
                            .on_drop({
                                let target_id = pane_id.clone();
                                cx.listener(move |_this, drag_pane: &DragPane, _window, cx| {
                                    if drag_pane.0 != target_id {
                                        cx.emit(PaneGridEvent::SwapPanes {
                                            id_a: drag_pane.0.clone(),
                                            id_b: target_id.clone(),
                                        });
                                    }
                                })
                            })
                            .on_drag(
                                DragPane(pane_id.clone()),
                                {
                                    let mod_type = if is_empty { "Select Module".to_string() } else { module_type.to_string() };
                                    let drag_content = match module_type.to_lowercase().as_str() {
                                        "chart" => self.chart_views.borrow().get(&pane_id).map(|s| DragContent::Chart(s.entity.clone())),
                                        "ticker" => self.ticker_views.borrow().get(&pane_id).map(|s| DragContent::Ticker(s.entity.clone())),
                                        "orderbook" => self.orderbook_views.borrow().get(&pane_id).map(|s| DragContent::Orderbook(s.entity.clone())),
                                        "agent" | "ai" | "assistant" => self.agent_views.borrow().get(&pane_id).map(|s| DragContent::Agent(s.entity.clone())),
                                        "trades" | "tape" => self.tape_views.borrow().get(&pane_id).map(|s| DragContent::Tape(s.entity.clone())),
                                        "execution" | "tradedesk" => self.execution_views.borrow().get(&pane_id).map(|s| DragContent::Execution(s.entity.clone())),
                                        "positions" => self.positions_views.borrow().get(&pane_id).map(|s| DragContent::Positions(s.clone())),
                                        "watchlist" => self.watchlist_views.borrow().get(&pane_id).map(|s| DragContent::Watchlist(s.entity.clone())),
                                        "marketcap" => self.market_cap_views.borrow().get(&pane_id).map(|s| DragContent::MarketCap(s.entity.clone())),
                                        "newsfeed" => self.newsfeed_views.borrow().get(&pane_id).map(|s| DragContent::Newsfeed(s.entity.clone())),
                                        "time" | "clock" => self.clock_views.borrow().get(&pane_id).map(|s| DragContent::Clock(s.entity.clone())),
                                        "feargreed" => self.fear_greed_views.borrow().get(&pane_id).map(|s| DragContent::FearGreed(s.entity.clone())),
                                        _ => None,
                                    }.unwrap_or_else(|| DragContent::Placeholder(mod_type.clone()));
                                    let w = current_size.width;
                                    let h = current_size.height;
                                    let dragged_pane_ref = self.dragged_pane.clone();
                                    let pane_id_clone = pane_id.clone();
                                    let tf_clone = chart_timeframe.clone();
                                    let tz_clone = current_timezone.clone();
                                    move |_drag_pane, _offset, window, app| {
                                        *dragged_pane_ref.borrow_mut() = Some(pane_id_clone.clone());
                                        window.refresh();

                                        let drop_ref = dragged_pane_ref.clone();
                                        let content_clone = drag_content.clone();
                                        app.new(|_cx| DragView {
                                            module_type: mod_type.clone(),
                                            timeframe: tf_clone.clone(),
                                            timezone: tz_clone.clone(),
                                            content: content_clone,
                                            width: w,
                                            height: h,
                                            on_drop: std::rc::Rc::new(move || {
                                                *drop_ref.borrow_mut() = None;
                                            }),
                                        })
                                    }
                                }
                            )
                            .child(
                                gpui_component::h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(6.0))
                                    .items_center()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(module_title(module_type, &current_timezone)),
                                    )
                                    .when(module_type.to_lowercase() == "chart", |this| {
                                        let this = this.child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(1.0))
                                                .h(px(14.0))
                                                .bg(theme.colors.border.opacity(0.6))
                                                .mx(px(2.0)),
                                        );
                                        let current_timeframe = chart_timeframe.clone();
                                        // One vocabulary, shared with the pane's Timeframe section.
                                        let all_timeframes = crate::data::source_catalog::TIMEFRAMES;

                                        if current_size.width < 520.0 {
                                            let pane_id = pane_id.clone();
                                            let current_tf = current_timeframe.clone();
                                            this.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(ElementId::Name(format!("timeframe-dropdown-{pane_id}").into()))
                                                            .label(current_timeframe)
                                                            .xsmall()
                                                            .ghost()
                                                            .selected(true)
                                                            .when(is_active, |button| {
                                                                button
                                                                    .bg(theme.colors.background)
                                                                    .text_color(theme.colors.primary)
                                                                    .font_weight(gpui::FontWeight::BOLD)
                                                            })
                                                            .when(!is_active, |button| {
                                                                button
                                                                    .bg(theme.colors.primary)
                                                                    .text_color(theme.colors.primary_foreground)
                                                                    .font_weight(gpui::FontWeight::BOLD)
                                                            })
                                                            .dropdown_caret(true)
                                                            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _window, _cx| {
                                                                for tf in all_timeframes.iter().copied() {
                                                                    let pane_id = pane_id.clone();
                                                                    let selected = current_tf == tf;
                                                                    menu = menu.item(
                                                                        gpui_component::menu::PopupMenuItem::new(tf)
                                                                            .checked(selected)
                                                                            .on_click(move |_event, window, cx| {
                                                                                let pane_id = pane_id.clone();
                                                                                let tf_str = tf.to_string();
                                                                                window.defer(cx, move |_window, cx| {
                                                                                    let mut config = serde_json::Map::new();
                                                                                    crate::data::pane_config::set_timeframe(&mut config, &tf_str);
                                                                                    cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                                                                        let _ = global.view.update(cx, |view, cx| {
                                                                                            view.handle_pane_event(
                                                                                                &PaneGridEvent::UpdateModuleConfig {
                                                                                                    pane_id,
                                                                                                    config: serde_json::Value::Object(config),
                                                                                                },
                                                                                                cx,
                                                                                            );
                                                                                        });
                                                                                    });
                                                                                });
                                                                            }),
                                                                    );
                                                                }
                                                                menu
                                                            }),
                                                    )
                                            )
                                        } else {
                                            let common_timeframes: &[&str] = if current_size.width < 500.0 {
                                                &["1m", "15m", "1h", "1d"]
                                            } else {
                                                &["1m", "5m", "15m", "1h", "4h", "1d"]
                                            };
                                            let extra_timeframes: Vec<&str> = all_timeframes
                                                .iter()
                                                .copied()
                                                .filter(|tf| !common_timeframes.contains(tf))
                                                .collect();

                                            let pane_id = pane_id.clone();
                                            let mut controls = gpui_component::h_flex()
                                                .flex_shrink_0()
                                                .gap(px(1.0))
                                                .items_center();

                                            for timeframe in common_timeframes {
                                                let pane_id = pane_id.clone();
                                                let selected = current_timeframe == *timeframe;
                                                controls = controls.child(
                                                    Button::new(ElementId::Name(
                                                        format!("timeframe-{pane_id}-{timeframe}").into(),
                                                    ))
                                                    .label(*timeframe)
                                                    .xsmall()
                                                    .ghost()
                                                    .selected(selected)
                                                    .when(selected, |button| {
                                                        if is_active {
                                                            button
                                                                .bg(theme.colors.background)
                                                                .text_color(theme.colors.primary)
                                                                .font_weight(gpui::FontWeight::BOLD)
                                                        } else {
                                                            button
                                                                .bg(theme.colors.primary)
                                                                .text_color(theme.colors.primary_foreground)
                                                                .font_weight(gpui::FontWeight::BOLD)
                                                        }
                                                    })
                                                    .when(!selected && is_active, |button| {
                                                        button.text_color(title_fg.opacity(0.8))
                                                    })
                                                    .on_click(move |_event, window, cx| {
                                                        let pane_id = pane_id.clone();
                                                        let timeframe = timeframe.to_string();
                                                        window.defer(cx, move |_window, cx| {
                                                            let mut config = serde_json::Map::new();
                                                            config.insert(
                                                                "interval".to_string(),
                                                                serde_json::Value::String(timeframe),
                                                            );
                                                            cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                                                let _ = global.view.update(cx, |view, cx| {
                                                                    view.handle_pane_event(
                                                                        &PaneGridEvent::UpdateModuleConfig {
                                                                            pane_id,
                                                                            config: serde_json::Value::Object(config),
                                                                        },
                                                                        cx,
                                                                    );
                                                                });
                                                            });
                                                        });
                                                    }),
                                                );
                                            }

                                            let pane_id = pane_id.clone();
                                            let is_extra_selected = extra_timeframes.contains(&current_timeframe.as_str());
                                            let more_label = if is_extra_selected {
                                                current_timeframe.clone()
                                            } else {
                                                "More".to_string()
                                            };
                                            let current_timeframe = current_timeframe.clone();
                                            this.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .child(controls.child(
                                                        Button::new(ElementId::Name(
                                                            format!("timeframe-more-{pane_id}").into(),
                                                        ))
                                                        .label(more_label)
                                                        .xsmall()
                                                        .ghost()
                                                        .selected(is_extra_selected)
                                                        .when(is_extra_selected, |button| {
                                                            if is_active {
                                                                button
                                                                    .bg(theme.colors.background)
                                                                    .text_color(theme.colors.primary)
                                                                    .font_weight(gpui::FontWeight::BOLD)
                                                            } else {
                                                                button
                                                                    .bg(theme.colors.primary)
                                                                    .text_color(theme.colors.primary_foreground)
                                                                    .font_weight(gpui::FontWeight::BOLD)
                                                            }
                                                        })
                                                        .when(!is_extra_selected && is_active, |button| {
                                                            button.text_color(title_fg.opacity(0.8))
                                                        })
                                                        .dropdown_caret(true)
                                                        .dropdown_menu_with_anchor(
                                                            Corner::TopRight,
                                                            move |mut menu, _window, _cx| {
                                                                for timeframe in &extra_timeframes {
                                                                    let pane_id = pane_id.clone();
                                                                    let selected = current_timeframe == *timeframe;
                                                                    let tf_str = timeframe.to_string();
                                                                    menu = menu.item(
                                                                        gpui_component::menu::PopupMenuItem::new(tf_str.clone())
                                                                            .checked(selected)
                                                                            .on_click(move |_event, window, cx| {
                                                                                let pane_id = pane_id.clone();
                                                                                let timeframe = tf_str.clone();
                                                                                window.defer(cx, move |_window, cx| {
                                                                                    let mut config = serde_json::Map::new();
                                                                                    crate::data::pane_config::set_timeframe(&mut config, &timeframe);
                                                                                    cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                                                                        let _ = global.view.update(cx, |view, cx| {
                                                                                            view.handle_pane_event(
                                                                                                &PaneGridEvent::UpdateModuleConfig {
                                                                                                    pane_id,
                                                                                                    config: serde_json::Value::Object(config),
                                                                                                },
                                                                                                cx,
                                                                                            );
                                                                                        });
                                                                                    });
                                                                                });
                                                                            }),
                                                                    );
                                                                }
                                                                menu
                                                            },
                                                        ),
                                                    ))
                                            )
                                        }
                                    })
                                    .when(module_type.to_lowercase() == "chart", |this| {
                                        this.child(render_chart_controls(
                                            &pane_id,
                                            &grid_entity,
                                            chart_entity.as_ref(),
                                            current_size.width,
                                            is_active,
                                            title_fg,
                                            &*cx,
                                        ))
                                    }),
                            )
                            // Toolbar
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap(px(2.0))
                                    // Only the account/content modules can run out of
                                    // credits: market panes are served by the venue through
                                    // ccxt and never touch the credit ledger.
                                    .when({
                                        let mod_name = match module_type.to_lowercase().as_str() {
                                            "agent" | "ai" | "assistant" => "AI Agent",
                                            "positions" => "Positions",
                                            "marketcap" => "MarketCap",
                                            "newsfeed" => "Newsfeed",
                                            "feargreed" => "FearGreed",
                                            _ => "",
                                        };
                                        !mod_name.is_empty() && crate::data::credits::CreditStore::module_error(mod_name).is_some()
                                    }, |toolbar| {
                                        toolbar.child(
                                            div()
                                                .id(ElementId::Name(format!("credit-warn-badge-{split_h_id}").into()))
                                                .px(px(4.0))
                                                .py(px(1.0))
                                                .rounded(px(3.0))
                                                .bg(theme.colors.danger.opacity(0.18))
                                                .border_1()
                                                .border_color(theme.colors.danger.opacity(0.45))
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.colors.danger)
                                                .cursor_pointer()
                                                .tooltip(move |win, cx| gpui_component::tooltip::Tooltip::new("Credit limit reached. Click to top up credits.").build(win, cx))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|_this, _ev, _win, _cx| {
                                                        crate::data::credits::CreditStore::open_billing_page(None);
                                                    }),
                                                )
                                                .child("NO CREDITS"),
                                        )
                                    })
                                    .child(
                                        Popover::new(ElementId::Name(format!("layout-pop-{split_h_id}").into())).anchor(gpui::Corner::TopRight)
                                            .trigger(
                                                Button::new(ElementId::Name(
                                                    format!("split-btn-{split_h_id}").into(),
                                                ))
                                                .icon(
                                                    gpui_component::Icon::default()
                                                        .path("icons/layout-dashboard.svg"),
                                                )
                                                .ghost()
                                                .xsmall()
                                                .text_color(if is_active { title_fg } else { theme.colors.foreground })
                                            )
                                            .content({
                                                let pane_id_h = split_h_id.clone();
                                                let global_hover = matrix_hover.clone();
                                                move |_state, _window, cx| {
                                                    let mut grid_rows = div().flex().flex_col();
                                                    for r in 1..=5 {
                                                        let mut grid_cols = div().flex().flex_row();
                                                        for c in 1..=5 {
                                                            let is_hovered = match global_hover.borrow().get(&pane_id_h) {
                                                                Some(&(hr, hc)) => r <= hr && c <= hc,
                                                                None => false,
                                                            };
                                                            let hover_bg = if is_hovered { cx.theme().colors.primary.opacity(0.6) } else { cx.theme().colors.background };

                                                            let hs = global_hover.clone();
                                                            let p_id_cell = pane_id_h.clone();

                                                            let cell = div()
                                                                .id(ElementId::Name(format!("matrix-cell-{r}-{c}").into()))
                                                                .w(px(50.0))
                                                                .h(px(50.0))
                                                                .border_1()
                                                                .border_color(cx.theme().colors.primary)
                                                                .bg(hover_bg)
                                                                .cursor_pointer()
                                                                .on_mouse_move(cx.listener({
                                                                    let hs = hs.clone();
                                                                    let p_id_cell = p_id_cell.clone();
                                                                    move |_this, _ev, _win, cx| {
                                                                        cx.stop_propagation();
                                                                        let mut map = hs.borrow_mut();
                                                                        if map.get(&p_id_cell) != Some(&(r, c)) {
                                                                            map.insert(p_id_cell.clone(), (r, c));
                                                                            cx.notify();
                                                                        }
                                                                    }
                                                                }))
                                                                .on_mouse_down(MouseButton::Left, cx.listener({
                                                                    let p_id_cell = p_id_cell.clone();
                                                                    move |state: &mut gpui_component::popover::PopoverState, _ev, win, cx| {
                                                                        state.dismiss(win, cx);
                                                                        cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|g, cx| {
                                                                            let _ = g.view.update(cx, |this, cx| this.handle_pane_event(&PaneGridEvent::SplitMatrix { pane_id: p_id_cell.clone(), rows: r, cols: c }, cx));
                                                                        });
                                                                    }
                                                                }));
                                                            grid_cols = grid_cols.child(cell);
                                                        }
                                                        grid_rows = grid_rows.child(grid_cols);
                                                    }

                                                    let matrix_ui = div()
                                                        .border_1()
                                                        .border_color(cx.theme().colors.primary)
                                                        .on_mouse_down_out(cx.listener({
                                                            let hs = global_hover.clone();
                                                            let p_id_h = pane_id_h.clone();
                                                            move |_this, _ev, _win, cx| {
                                                                hs.borrow_mut().remove(&p_id_h);
                                                                cx.notify();
                                                            }
                                                        }))
                                                        .child(grid_rows);

                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(4.0))
                                                        .p(px(8.0))
                                                        .on_mouse_move(cx.listener({
                                                            let hs = global_hover.clone();
                                                            let p_id_h = pane_id_h.clone();
                                                            move |_this, _ev, _win, cx| {
                                                                if hs.borrow().contains_key(&p_id_h) {
                                                                    hs.borrow_mut().remove(&p_id_h);
                                                                    cx.notify();
                                                                }
                                                            }
                                                        }))
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                                .child("Module Split")
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(cx.theme().colors.muted_foreground)
                                                                .child("Split module layout")
                                                        )
                                                        .child(
                                                            div().h(px(4.0)) // Spacer
                                                        )
                                                        .child(
                                                            div().flex().flex_1().justify_center()
                                                                .child(matrix_ui)
                                                        )
                                                        .into_any_element()
                                                }

                                            })
                                    )
                                    .child(
                                        Button::new(ElementId::Name(format!("edit-btn-{split_v_id}").into()))
                                            .icon(gpui_component::Icon::default().path("icons/settings.svg"))
                                            .ghost()
                                            .xsmall()
                                            .text_color(if is_active { title_fg } else { theme.colors.foreground })
                                            .group_list_popup_with_anchor(gpui::Corner::TopRight, {
                                                let settings = PaneSettingsContext {
                                                    pane_id: split_v_id.clone(),
                                                    module_type: module_type.to_lowercase(),
                                                    source: pane_source_of(config_map),
                                                    exchange: current_exchange.clone(),
                                                    market_type: current_market_type,
                                                    symbol: current_symbol.clone(),
                                                    timeframe: config_str(
                                                        config_map,
                                                        "interval",
                                                        &config_str(config_map, "timeframe", "1m"),
                                                    ),
                                                    chart_type: chart_type.clone(),
                                                    timezone: current_timezone.clone(),
                                                };
                                                let agent_views = self.agent_views.clone();
                                                move |menu, _window, cx| {
                                                    // Each agent pane owns one conversation, so the
                                                    // lookup happens when the menu opens: the panel
                                                    // only exists after the pane's first render.
                                                    let agent_view = agent_views
                                                        .borrow()
                                                        .get(&settings.pane_id)
                                                        .map(|state| state.entity.clone());
                                                    pane_settings_menu(menu, &settings, agent_view, cx)
                                                }
                                            }))
                                    .child(
                                        Button::new(ElementId::Name(
                                            format!("maximize-btn-{pane_id}").into(),
                                        ))
                                        .icon(
                                            if self.maximized_pane.as_ref() == Some(&pane_id) {
                                                gpui_component::Icon::default().path("icons/minimize.svg")
                                            } else {
                                                gpui_component::Icon::default().path("icons/maximize.svg")
                                            }
                                        )
                                        .ghost()
                                        .xsmall()
                                        .text_color(if is_active { title_fg } else { theme.colors.foreground })
                                        .on_click({
                                            let p_id = pane_id.clone();
                                            move |_event, _window, cx| {
                                                cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(|global, cx| {
                                                    let _ = global.view.update(cx, |view, cx| {
                                                        view.handle_pane_event(
                                                            &PaneGridEvent::ToggleMaximize {
                                                                pane_id: p_id.clone(),
                                                            },
                                                            cx,
                                                        );
                                                    });
                                                });
                                            }
                                        })
                                    )
                                    .child(
                                        Button::new(ElementId::Name(
                                            format!("close-{close_id}").into(),
                                        ))
                                        .icon(
                                            gpui_component::Icon::default().path("icons/close.svg"),
                                        )
                                        .ghost()
                                        .xsmall()
                                        .text_color(title_fg)
                                        .on_click(
                                            cx.listener(move |_this, _event, _win, cx| {
                                                cx.emit(PaneGridEvent::ClosePane {
                                                    pane_id: close_id.clone(),
                                                })
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    // Content Area
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_h_0()
                            .relative()
                            .overflow_hidden()
                            .child(unavailable.unwrap_or_else(|| match module_type.to_lowercase().as_str() {
                                "chart" => {
                                    let config = data.config.as_object();
                                    // Send the CCXT/api-service id (e.g. `gate`, not `gateio`).
                                    let exchange = api_exchange_id(&config_str(config, "exchange", "binance"));
                                    let symbol = config_str(config, "symbol", "BTC/USDT");
                                    // Older FinTer layouts used `timeframe`; web layouts use `interval`.
                                    let timeframe = config_str(config, "interval", &config_str(config, "timeframe", "1m"));
                                    let chart_type = config_str(config, "type", "candle_solid");
                                    // `None` for a layout with no `source` key, so the bridge keeps
                                    // the process preference exactly as it did before sources existed.
                                    let source = pinned_source(config);
                                    let source_id = source
                                        .as_ref()
                                        .map(crate::data::source_catalog::MarketSourceId::as_str)
                                        .unwrap_or_default();
                                    let market_type =
                                        resolve_market_type(config, &exchange, &symbol, module_type);

                                    let mut chart_map = self.chart_views.borrow_mut();

                                    // 1. If only the chart_type changed, don't recreate the data bridge, just update the property.
                                    if let Some(existing) = chart_map.get_mut(&pane_id) {
                                        if existing.exchange == exchange && existing.symbol == symbol && existing.timeframe == timeframe && existing.market_type == market_type && existing.source == source_id && existing.chart_type != chart_type {
                                            existing.chart_type = chart_type.clone();
                                            let candle_type = candle_type_from_config(&chart_type);
                                            existing.entity.update(cx, |chart, _| {
                                                chart.set_candle_type(candle_type);
                                            });
                                        }
                                    }

                                    let needs_recreate = match chart_map.get(&pane_id) {
                                        Some(existing) => existing.exchange != exchange || existing.symbol != symbol || existing.timeframe != timeframe || existing.market_type != market_type || existing.source != source_id,
                                        None => true,
                                    };

                                    if needs_recreate {
                                        let mut bridge_config = crate::data::bridge::BridgeConfig::default_dev(&exchange, &symbol);
                                        bridge_config.set_market_type(market_type);
                                        bridge_config.source = crate::data::source_catalog::market_source(source.as_ref());
                                        bridge_config.timeframe = timeframe.clone();
                                        // The chart pane only renders candles and ticks; the
                                        // order book is owned by the DOM pane.
                                        bridge_config.trades = false;
                                        bridge_config.orderbook = false;
                                        bridge_config.ticker = true;
                                        if timeframe == "1s" {
                                            bridge_config.fetch_history = false;
                                            bridge_config.kline = false;
                                            bridge_config.ticker = true;
                                        }
                                        let bridge_config_clone = bridge_config.clone();
                                        match crate::data::bridge::Bridge::start(bridge_config) {
                                            Ok(bridge) => {
                                                let rx = bridge.subscribe_ohlcv();
                                                let tick_rx = bridge.subscribe();
                                                let feed = crate::data::candle_feed::CandleFeed::new(rx, Some(tick_rx), Some(timeframe.clone()));
                                                let title = format!("{} {}", crate::data::products::exchange_display_name(&exchange), symbol);
                                                let tf = timeframe.clone();

                                                let bc = bridge_config_clone.clone();
                                                let feed_clone = feed.clone();
                                                let load_more: std::sync::Arc<dyn Fn(i64, std::sync::mpsc::Sender<()>) + Send + Sync> = std::sync::Arc::new(move |until: i64, done: std::sync::mpsc::Sender<()>| {
                                                    let bc = bc.clone();
                                                    let feed = feed_clone.clone();
                                                    crate::data::client::tokio_runtime().spawn(async move {
                                                        match crate::data::bridge::fetch_ohlcv_history(&bc, Some(until)).await {
                                                            Ok(history) if !history.is_empty() => {
                                                                feed.prepend_history(&history);
                                                            }
                                                            Ok(_) => {
                                                                tracing::warn!("chart: historical request returned no candles through {}", until);
                                                            }
                                                            Err(e) => {
                                                                tracing::error!("chart: historical request failed through {}: {}", until, e);
                                                                feed.set_error(format!("{e}"));
                                                            }
                                                        }
                                                        let _ = done.send(());
                                                    });
                                                });

                                                let bc_refresh = bridge_config_clone.clone();
                                                let feed_refresh = feed.clone();
                                                let refresh_latest: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
                                                    let bc = bc_refresh.clone();
                                                    let feed = feed_refresh.clone();
                                                    crate::data::client::tokio_runtime().spawn(async move {
                                                        match crate::data::bridge::fetch_ohlcv_history(&bc, None).await {
                                                            Ok(history) if !history.is_empty() => {
                                                                feed.merge_history(&history);
                                                            }
                                                            _ => {}
                                                        }
                                                    });
                                                });

                                                let precision = chart_precision_for(&exchange, &symbol);
                                                // `1s` charts are ticker-only: the bridge deliberately
                                                // skips REST history and kline reconciliation, so paging
                                                // or refetching here would only burn metered requests.
                                                let ticker_only = timeframe == "1s";
                                                let chart_panel = cx.new(|cx| {
                                                    let mut panel = crate::components::ui::chart_panel::ChartPanel::new(feed, title, tf, cx);
                                                    panel.set_precision(precision);
                                                    if !ticker_only {
                                                        panel.on_load_more = Some(load_more);
                                                        panel.on_refresh_latest = Some(refresh_latest);
                                                    }
                                                    let grid = grid_entity.downgrade();
                                                    let pane = pane_id.clone();
                                                    panel.on_open_indicators = Some(std::sync::Arc::new(move |window, cx| {
                                                        let Some(grid) = grid.upgrade() else {
                                                            return;
                                                        };
                                                        crate::components::ui::chart_tools::open_chart_tool_window(
                                                            crate::components::ui::chart_tools::ChartToolKind::Indicators,
                                                            crate::components::ui::chart_tools::ChartPaneBinding {
                                                                grid,
                                                                pane_id: pane.clone(),
                                                            },
                                                            window,
                                                            cx,
                                                        );
                                                    }));
                                                    panel.set_size(content_w, content_h);
                                                    panel
                                                });
                                                let timezone = self.timezone.clone();
                                                let candle_type = candle_type_from_config(&chart_type);
                                                chart_panel.update(cx, |chart, _| {
                                                    chart.set_context(exchange.clone(), symbol.clone());
                                                    chart.set_timezone(timezone);
                                                    chart.set_candle_type(candle_type);
                                                });
                                                let state = ChartViewState {
                                                    exchange: exchange.clone(),
                                                    symbol: symbol.clone(),
                                                    timeframe: timeframe.clone(),
                                                    chart_type: chart_type.clone(),
                                                    market_type,
                                                    source: source_id.clone(),
                                                    entity: chart_panel.clone(),
                                                    _bridge: std::sync::Arc::new(bridge),
                                                };
                                                chart_map.insert(pane_id.clone(), state);
                                                // The title-bar controls were rendered before the
                                                // chart entity existed. Re-render once so they can
                                                // bind to it instead of staying disabled.
                                                cx.notify();
                                                cached_panel(chart_panel)
                                            }
                                            Err(e) => {
                                                div().size_full().flex().items_center().justify_center().child(format!("Error starting chart: {e}")).into_any_element()
                                            }
                                        }
                                    } else {
                                        // Reuse the live feed; update layout only when the pane actually resizes.
                                        let ent = chart_map.get(&pane_id).unwrap().entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |chart, cx| {
                                                chart.resize(content_w, content_h, cx)
                                            });
                                        }
                                        cached_panel(ent)
                                    }
                                }
                                "ticker" => {
                                    let config = data.config.as_object();
                                    // Send the CCXT/api-service id (e.g. `gate`, not `gateio`).
                                    let exchange = api_exchange_id(&config_str(config, "exchange", "binance"));
                                    let symbol = config_str(config, "symbol", "BTC/USDT");
                                    let source = pinned_source(config);
                                    let source_id = source
                                        .as_ref()
                                        .map(crate::data::source_catalog::MarketSourceId::as_str)
                                        .unwrap_or_default();
                                    let market_type =
                                        resolve_market_type(config, &exchange, &symbol, module_type);

                                    let mut ticker_map = self.ticker_views.borrow_mut();
                                    let needs_recreate = match ticker_map.get(&pane_id) {
                                        Some(existing) => existing.exchange != exchange || existing.symbol != symbol || existing.market_type != market_type || existing.source != source_id,
                                        None => true,
                                    };

                                    let panel = if needs_recreate {
                                        let source_choice = crate::data::source_catalog::market_source(source.as_ref());
                                        let panel = cx.new(|cx| {
                                            let mut p = crate::components::ui::ticker_panel::TickerPanel::new(&exchange, &symbol, market_type, source_choice, cx);
                                            p.set_size(content_w, content_h);
                                            p
                                        });
                                        let state = TickerViewState {
                                            exchange: exchange.clone(),
                                            symbol: symbol.clone(),
                                            market_type,
                                            source: source_id.clone(),
                                            entity: panel.clone(),
                                        };
                                        ticker_map.insert(pane_id.clone(), state);
                                        panel
                                    } else {
                                        let ent = ticker_map.get(&pane_id).unwrap().entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        ent
                                    };
                                    cached_panel(panel)
                                }
                                "orderbook" => {
                                    let config = data.config.as_object();
                                    // Send the CCXT/api-service id (e.g. `gate`, not `gateio`).
                                    let exchange = api_exchange_id(&config_str(config, "exchange", "binance"));
                                    let symbol = config_str(config, "symbol", "BTC/USDT");
                                    let limit = config_usize(config, "limit", 20);
                                    let source = pinned_source(config);
                                    let source_id = source
                                        .as_ref()
                                        .map(crate::data::source_catalog::MarketSourceId::as_str)
                                        .unwrap_or_default();
                                    let market_type =
                                        resolve_market_type(config, &exchange, &symbol, module_type);

                                    let mut orderbook_map = self.orderbook_views.borrow_mut();
                                    let needs_recreate = match orderbook_map.get(&pane_id) {
                                        Some(existing) => existing.exchange != exchange || existing.symbol != symbol || existing.market_type != market_type || existing.limit != limit || existing.source != source_id,
                                        None => true,
                                    };

                                    if needs_recreate {
                                        let mut bridge_config = crate::data::bridge::BridgeConfig::default_dev(&exchange, &symbol);
                                        bridge_config.set_market_type(market_type);
                                        bridge_config.source = crate::data::source_catalog::market_source(source.as_ref());
                                        bridge_config.ticker = false;
                                        bridge_config.trades = false;
                                        bridge_config.kline = false;
                                        bridge_config.fetch_history = false;
                                        match crate::data::bridge::Bridge::start(bridge_config) {
                                            Ok(bridge) => {
                                                let feed = crate::data::orderbook_feed::OrderBookFeed::new(bridge.subscribe_orderbook());
                                                let title = format!("{} {}", crate::data::products::exchange_display_name(&exchange), symbol);
                                                let panel = cx.new(|cx| {
                                                    let mut p = crate::components::ui::orderbook_panel::OrderBookPanel::new(feed, title, cx);
                                                    p.set_size(content_w, content_h);
                                                    p
                                                });
                                                let state = OrderBookViewState {
                                                    exchange: exchange.clone(),
                                                    symbol: symbol.clone(),
                                                    market_type,
                                                    source: source_id.clone(),
                                                    limit,
                                                    entity: panel.clone(),
                                                    _bridge: std::sync::Arc::new(bridge),
                                                };
                                                orderbook_map.insert(pane_id.clone(), state);
                                                cached_panel(panel)
                                            }
                                            Err(e) => div().size_full().flex().items_center().justify_center().child(format!("Error starting orderbook: {e}")).into_any_element(),
                                        }
                                    } else {
                                        let ent = orderbook_map.get(&pane_id).unwrap().entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        cached_panel(ent)
                                    }
                                }
                                "agent" | "ai" | "assistant" => {
                                    let mut agent_map = self.agent_views.borrow_mut();
                                    if !agent_map.contains_key(&pane_id) {
                                        let panel = cx.new(crate::components::ui::agent_panel::AgentPanel::new);
                                        let dashboard_id = self.dashboard_id.clone();
                                        let context = self.agent_context.clone();
                                        panel.update(cx, |agent, _| {
                                            agent.set_dashboard_id(dashboard_id);
                                            agent.set_pane_id(Some(pane_id.clone()));
                                            if let Some(context) = context {
                                                agent.set_context(context);
                                            }
                                        });
                                        agent_map.insert(pane_id.clone(), AgentViewState { entity: panel });
                                    }
                                    let ent = agent_map.get(&pane_id).unwrap().entity.clone();
                                    if !ent.read(cx).has_size(content_w, content_h) {
                                        ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                    }
                                    cached_panel(ent)
                                }
                                "trades" | "tape" => {
                                    let config = data.config.as_object();
                                    // Send the CCXT/api-service id (e.g. `gate`, not `gateio`).
                                    let exchange = api_exchange_id(&config_str(config, "exchange", "binance"));
                                    let symbol = config_str(config, "symbol", "BTC/USDT");
                                    let source = pinned_source(config);
                                    let source_id = source
                                        .as_ref()
                                        .map(crate::data::source_catalog::MarketSourceId::as_str)
                                        .unwrap_or_default();
                                    let market_type =
                                        resolve_market_type(config, &exchange, &symbol, module_type);
                                    let mut tape_map = self.tape_views.borrow_mut();
                                    let needs_recreate = match tape_map.get(&pane_id) {
                                        Some(existing) => existing.exchange != exchange || existing.symbol != symbol || existing.market_type != market_type || existing.source != source_id,
                                        None => true,
                                    };

                                    if needs_recreate {
                                        let mut bridge_config = crate::data::bridge::BridgeConfig::default_dev(&exchange, &symbol);
                                        bridge_config.set_market_type(market_type);
                                        bridge_config.source = crate::data::source_catalog::market_source(source.as_ref());
                                        bridge_config.ticker = false;
                                        bridge_config.orderbook = false;
                                        bridge_config.kline = false;
                                        bridge_config.fetch_history = false;
                                        match crate::data::bridge::Bridge::start(bridge_config) {
                                            Ok(bridge) => {
                                                let feed = crate::data::feed::TickFeed::new(bridge.subscribe_trades());
                                                let title = format!("{} {} Trades", crate::data::products::exchange_display_name(&exchange), symbol);
                                                let sound_alerts = self.sound_alerts_enabled;
                                                let panel = cx.new(|cx| {
                                                    let mut p = crate::components::ui::tape_panel::TapePanel::new(feed, title, cx);
                                                    p.set_size(content_w, content_h);
                                                    p.set_global_sound_enabled(sound_alerts);
                                                    p
                                                });
                                                tape_map.insert(pane_id.clone(), TapeViewState {
                                                    exchange: exchange.clone(),
                                                    symbol: symbol.clone(),
                                                    market_type,
                                                    source: source_id.clone(),
                                                    entity: panel.clone(),
                                                    _bridge: std::sync::Arc::new(bridge),
                                                });
                                                cached_panel(panel)
                                            }
                                            Err(e) => div().size_full().flex().items_center().justify_center().child(format!("Error starting trades: {e}")).into_any_element(),
                                        }
                                    } else {
                                        let ent = tape_map.get(&pane_id).unwrap().entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        cached_panel(ent)
                                    }
                                }
                                "positions" => {
                                    let mut positions_map = self.positions_views.borrow_mut();
                                    let panel = if let Some(entity) = positions_map.get(&pane_id) {
                                        if !entity.read(cx).has_size(content_w, content_h) {
                                            entity.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        entity.clone()
                                    } else {
                                        let entity = cx.new(|cx| {
                                            let mut p = crate::components::ui::positions_panel::PositionsPanel::new(
                                                Vec::new(), "Positions", cx,
                                            );
                                            p.set_size(content_w, content_h);
                                            p
                                        });
                                        positions_map.insert(pane_id.clone(), entity.clone());
                                        entity
                                    };
                                    cached_panel(panel)
                                }
                                "execution" | "tradedesk" => {
                                    let config = data.config.as_object();
                                    // Send the CCXT/api-service id (e.g. `gate`, not `gateio`).
                                    let exchange = api_exchange_id(&config_str(config, "exchange", "binance"));
                                    let symbol = config_str(config, "symbol", "BTC/USDT");
                                    let live_mode = config_bool(config, "live_mode", true);
                                    let source = pinned_source(config);
                                    let source_id = source
                                        .as_ref()
                                        .map(crate::data::source_catalog::MarketSourceId::as_str)
                                        .unwrap_or_default();
                                    let (market_type, market_fallback) =
                                        resolve_market(config, &exchange, &symbol, module_type);
                                    // The desk names the product it actually trades, so a
                                    // saved selection the venue dropped (`binance` + futures)
                                    // is explained in the pane instead of being traded quietly.
                                    let market_fallback_label = market_fallback.map(|fallback| fallback.note(&exchange, &symbol));
                                    let mut execution_map = self.execution_views.borrow_mut();
                                    let needs_recreate = match execution_map.get(&pane_id) {
                                        Some(existing) => existing.exchange != exchange || existing.symbol != symbol || existing.market_type != market_type || existing.source != source_id,
                                        None => true,
                                    };
                                    if needs_recreate {
                                        // The desk trades the pane's product, so the
                                        // symbol it opens on must belong to it. A legacy
                                        // layout can pair `spot` with `BTC/USDT:USDT`; the
                                        // product wins and the symbol is replaced by one
                                        // from the same product.
                                        let symbol = {
                                            let infos = GatewayRegistry::global().symbol_infos(&exchange);
                                            crate::data::trade_store::symbol_for_market(
                                                &exchange,
                                                market_type,
                                                &symbol,
                                                &infos,
                                            )
                                            .unwrap_or(symbol)
                                        };
                                        let mut bridge_config = crate::data::bridge::BridgeConfig::default_dev(&exchange, &symbol);
                                        bridge_config.set_market_type(market_type);
                                        bridge_config.source = crate::data::source_catalog::market_source(source.as_ref());
                                        bridge_config.trades = false;
                                        bridge_config.orderbook = false;
                                        bridge_config.kline = false;
                                        bridge_config.fetch_history = false;
                                        match crate::data::bridge::Bridge::start(bridge_config) {
                                            Ok(bridge) => {
                                                let feed = crate::data::feed::TickFeed::new(bridge.subscribe());
                                                let title = format!("{} {} · Trade Desk", crate::data::products::exchange_display_name(&exchange), symbol);
                                                let panel = cx.new(|cx| {
                                                    let mut p = crate::components::ui::execution_panel::ExecutionPanel::new(feed, title, symbol.clone(), cx);
                                                    p.set_size(content_w, content_h);
                                                    p.set_pane_id(pane_id.clone());
                                                    p.set_exchange(exchange.clone());
                                                    p.set_live_mode(live_mode);
                                                    p.set_market_type(market_type);
                                                    p.set_market_fallback(market_fallback_label.clone());
                                                    p
                                                });
                                                execution_map.insert(pane_id.clone(), ExecutionViewState {
                                                    exchange, symbol, market_type, source: source_id.clone(), entity: panel.clone(), _bridge: std::sync::Arc::new(bridge),
                                                });
                                                cached_panel(panel)
                                            }
                                            Err(e) => div().size_full().flex().items_center().justify_center().child(format!("Error starting trade desk price feed: {e}")).into_any_element(),
                                        }
                                    } else {
                                        let entity = execution_map.get(&pane_id).unwrap().entity.clone();
                                        entity.update(cx, |panel, cx| {
                                            if !panel.has_size(content_w, content_h) {
                                                panel.set_size(content_w, content_h);
                                                cx.notify();
                                            }
                                            panel.set_pane_id(pane_id.clone());
                                            panel.set_exchange(exchange.clone());
                                            panel.set_market_fallback(market_fallback_label.clone());
                                        });
                                        cached_panel(entity)
                                    }
                                }
                                "watchlist" => {
                                    let mut watchlist_map = self.watchlist_views.borrow_mut();
                                    let panel = if let Some(existing) = watchlist_map.get(&pane_id) {
                                        let ent = existing.entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        ent
                                    } else {
                                        let config = data.config.as_object();
                                        let market = config.and_then(|c| {
                                            let exchange = c.get("exchange")?.as_str()?;
                                            let symbol = c.get("symbol")?.as_str()?;
                                            Some((exchange, symbol))
                                        });
                                        let entity = cx.new(|cx| {
                                            let mut p = crate::components::ui::watchlist_panel::WatchlistPanel::new_with_market("Watchlist", market, cx);
                                            p.set_size(content_w, content_h);
                                            p
                                        });
                                        watchlist_map.insert(pane_id.clone(), WatchlistViewState { entity: entity.clone() });
                                        entity
                                    };
                                    cached_panel(panel)
                                }
                                "marketcap" => {
                                    let mut market_cap_map = self.market_cap_views.borrow_mut();
                                    let panel = if let Some(existing) = market_cap_map.get(&pane_id) {
                                        let ent = existing.entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        ent
                                    } else {
                                        let entity = cx.new(|cx| {
                                            let mut p = crate::components::ui::market_cap_panel::MarketCapPanel::new("Market Cap", cx);
                                            p.set_size(content_w, content_h);
                                            p
                                        });
                                        market_cap_map.insert(pane_id.clone(), MarketCapViewState { entity: entity.clone() });
                                        entity
                                    };
                                    cached_panel(panel)
                                }
                                "feargreed" => {
                                    let mut fg_map = self.fear_greed_views.borrow_mut();
                                    let panel = if !fg_map.contains_key(id) {
                                        let entity = cx.new(|cx| {
                                            let mut p = crate::components::ui::fear_greed_panel::FearGreedPanel::new(cx);
                                            p.set_size(content_w, content_h);
                                            p
                                        });
                                        fg_map.insert(id.clone(), FearGreedViewState { entity: entity.clone() });
                                        entity
                                    } else {
                                        let ent = fg_map.get(id).unwrap().entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            ent.update(cx, |p, _| p.set_size(content_w, content_h));
                                        }
                                        ent
                                    };
                                    cached_panel(panel)
                                }
                                "newsfeed" => {
                                    let config = data.config.as_object();
                                    let priority = config.and_then(|c| c.get("priority")).and_then(|v| v.as_str()).unwrap_or("latest").to_string();
                                    let filter = config.and_then(|c| c.get("filter")).and_then(|v| v.as_str()).unwrap_or("").to_string();

                                    let mut newsfeed_map = self.newsfeed_views.borrow_mut();
                                    let needs_recreate = match newsfeed_map.get(id) {
                                        Some(existing) => existing.priority != priority || existing.filter != filter,
                                        None => true,
                                    };

                                    let panel = if needs_recreate {
                                        let p_id = id.clone();
                                        let p = priority.clone();
                                        let f = filter.clone();
                                        let entity = cx.new(|cx| {
                                            let mut panel = crate::components::ui::newsfeed_panel::NewsfeedPanel::new(p_id, p, f, cx);
                                            panel.set_size(content_w, content_h);
                                            panel
                                        });
                                        let timezone = self.timezone.clone();
                                        entity.update(cx, |panel, _| panel.set_timezone(timezone));
                                        let state = NewsfeedViewState { priority, filter, entity: entity.clone() };
                                        newsfeed_map.insert(id.clone(), state);
                                        entity
                                    } else {
                                        let ent = newsfeed_map.get(id).unwrap().entity.clone();
                                        if !ent.read(cx).has_size(content_w, content_h) {
                                            // A maximize transition changes the pane dimensions
                                            // outside the newsfeed entity. Notify it explicitly
                                            // so its header relayouts immediately instead of
                                            // waiting for a subsequent drag interaction.
                                            ent.update(cx, |p, cx| {
                                                p.set_size(content_w, content_h);
                                                cx.notify();
                                            });
                                        }
                                        ent
                                    };
                                    cached_panel(panel)
                                }
                                "time" | "clock" => {
                                    let config = data.config.as_object();
                                    let tz_str = config
                                        .and_then(|c| c.get("timezone"))
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(&self.timezone)
                                        .to_string();

                                    let mut clock_map = self.clock_views.borrow_mut();
                                    let needs_recreate = !clock_map.contains_key(id);

                                    let panel = if needs_recreate {
                                        let p_id = id.clone();
                                        let timezone = tz_str.clone();
                                        let entity = cx.new(|cx| {
                                            let mut p = crate::components::ui::clock_panel::ClockPanel::new(p_id, timezone.clone(), cx);
                                            p.set_size(content_w, content_h);
                                            p
                                        });
                                        let state = ClockViewState { timezone, entity: entity.clone() };
                                        clock_map.insert(id.clone(), state);
                                        entity
                                    } else {
                                        let state = clock_map.get_mut(id).unwrap();
                                        let ent = state.entity.clone();
                                        // Keep the entity synchronized with the pane config. This is
                                        // intentionally done independently of size updates so a
                                        // timezone change is visible without rebuilding the clock.
                                        // Always push the pane's configured timezone into the
                                        // cached entity. The pane tree is the source of truth;
                                        // relying only on the cached state can leave the clock
                                        // showing the previous timezone after a menu selection.
                                        let needs_resize = !ent.read(cx).has_size(content_w, content_h);
                                        state.timezone = tz_str.clone();
                                        ent.update(cx, |p, _| {
                                            p.set_timezone(tz_str.clone());
                                            if needs_resize {
                                                p.set_size(content_w, content_h);
                                            }
                                        });
                                        ent
                                    };
                                    cached_panel(panel)
                                }
                                _ => {
                                    if is_empty {
                                        self.render_placeholder_selector(&pane_id, content_w, content_h, cx)
                                    } else {
                                        div()
                                            .size_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(module_type.to_string())
                                            .into_any_element()
                                    }
                                }
                            }))
                            // Unconditionally render drop zones so they are always in the hit-test tree and stay in front of content
                            .when(self.dragged_pane.borrow().is_some(), |this| this.map(|this| {
                                let c_id = pane_id.clone();
                                let t1 = pane_id.clone();
                                let t2 = pane_id.clone();
                                let t3 = pane_id.clone();
                                let t4 = pane_id.clone();
                                this
                                    .occlude()
                                // Center (Swap)
                                .child(
                                    div()
                                        .absolute()
                                        .top(relative(0.2))
                                        .left(relative(0.2))
                                        .w(relative(0.6))
                                        .h(relative(0.6))
                                        .drag_over::<DragPane>(|style, _drag, _win, _cx| style.bg(gpui::rgba(0x4ade8033))) // Green highlight
                                                .on_drop(cx.listener(
                                            move |_this, drag_pane: &DragPane, _window, cx| {
                                                if drag_pane.0 != c_id {
                                                    cx.emit(PaneGridEvent::SwapPanes {
                                                        id_a: drag_pane.0.clone(),
                                                        id_b: c_id.clone(),
                                                    });
                                                }
                                            },
                                        ))
                                        .occlude(),
                                )
                                // Top
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .w_full()
                                        .h(relative(0.2))
                                        .drag_over::<DragPane>(|style, _drag, _win, _cx| style.bg(gpui::rgba(0x3b82f633))) // Blue highlight
                                        .on_drop(cx.listener(
                                            move |_this, drag_pane: &DragPane, _window, cx| {
                                                if drag_pane.0 != t1 {
                                                    cx.emit(PaneGridEvent::DropSplit {
                                                        target_pane_id: t1.clone(),
                                                        dragged_pane_id: drag_pane.0.clone(),
                                                        region: "top".to_string(),
                                                    });
                                                }
                                            },
                                        )),
                                )
                                // Bottom
                                .child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .w_full()
                                        .h(relative(0.2))
                                        .drag_over::<DragPane>(|style, _drag, _win, _cx| style.bg(gpui::rgba(0x3b82f633)))
                                        .on_drop(cx.listener(
                                            move |_this, drag_pane: &DragPane, _window, cx| {
                                                if drag_pane.0 != t2 {
                                                    cx.emit(PaneGridEvent::DropSplit {
                                                        target_pane_id: t2.clone(),
                                                        dragged_pane_id: drag_pane.0.clone(),
                                                        region: "bottom".to_string(),
                                                    });
                                                }
                                            },
                                        )),
                                )
                                // Left
                                .child(
                                    div()
                                        .absolute()
                                        .top(relative(0.2))
                                        .left_0()
                                        .w(relative(0.2))
                                        .h(relative(0.6))
                                        .drag_over::<DragPane>(|style, _drag, _win, _cx| style.bg(gpui::rgba(0x3b82f633)))
                                        .on_drop(cx.listener(
                                            move |_this, drag_pane: &DragPane, _window, cx| {
                                                if drag_pane.0 != t3 {
                                                    cx.emit(PaneGridEvent::DropSplit {
                                                        target_pane_id: t3.clone(),
                                                        dragged_pane_id: drag_pane.0.clone(),
                                                        region: "left".to_string(),
                                                    });
                                                }
                                            },
                                        )),
                                )
                                // Right
                                .child(
                                    div()
                                        .absolute()
                                        .top(relative(0.2))
                                        .right_0()
                                        .w(relative(0.2))
                                        .h(relative(0.6))
                                        .drag_over::<DragPane>(|style, _drag, _win, _cx| style.bg(gpui::rgba(0x3b82f633)))
                                        .on_drop(cx.listener(
                                            move |_this, drag_pane: &DragPane, _window, cx| {
                                                if drag_pane.0 != t4 {
                                                    cx.emit(PaneGridEvent::DropSplit {
                                                        target_pane_id: t4.clone(),
                                                        dragged_pane_id: drag_pane.0.clone(),
                                                        region: "right".to_string(),
                                                    });
                                                }
                                            },
                                        )),
                                )
                            }))
                    )
                    )
                    }) // close when
                    .into_any_element()
            }
            PaneNode::Split {
                id,
                axis,
                ratio,
                a,
                b,
                ..
            } => {
                let is_horizontal = *axis == Axis::Horizontal; // Horizontal divider -> top/bottom

                let ratio_a = *ratio;
                let ratio_b = 1.0 - ratio_a;

                let (size_a, size_b, total_pixels) = if is_horizontal {
                    (
                        gpui::Size {
                            width: current_size.width,
                            height: current_size.height * ratio_a,
                        },
                        gpui::Size {
                            width: current_size.width,
                            height: current_size.height * ratio_b,
                        },
                        current_size.height,
                    )
                } else {
                    (
                        gpui::Size {
                            width: current_size.width * ratio_a,
                            height: current_size.height,
                        },
                        gpui::Size {
                            width: current_size.width * ratio_b,
                            height: current_size.height,
                        },
                        current_size.width,
                    )
                };

                let split_id = id.clone();
                let split_axis = axis.clone();
                let current_ratio = *ratio;

                div()
                    .size_full()
                    .flex()
                    .when(is_horizontal, |this| this.flex_col())
                    .when(!is_horizontal, |this| this.flex_row())
                    .child(
                        div()
                            .flex_basis(relative(ratio_a))
                            .flex_grow()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(self.render_node(a, size_a, cx)),
                    )
                    .child(
                        // Divider - invisible but draggable
                        div()
                            .bg(gpui::transparent_black())
                            .when(is_horizontal, |this| {
                                this.h(px(8.0)).w_full().cursor_row_resize().my(px(-4.0))
                            })
                            .when(!is_horizontal, |this| {
                                this.w(px(8.0)).h_full().cursor_col_resize().mx(px(-4.0))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _win, _cx| {
                                    this.resizing = Some(ResizingState {
                                        split_id: split_id.clone(),
                                        axis: split_axis.clone(),
                                        initial_ratio: current_ratio,
                                        initial_mouse_pos: ev.position,
                                        container_size: total_pixels,
                                    });
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_basis(relative(ratio_b))
                            .flex_grow()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(self.render_node(b, size_b, cx)),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for PaneGridRenderer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let current_size = gpui::Size {
            width: f32::from(viewport.width),
            height: f32::from(viewport.height),
        };

        if let Some(tree) = &self.tree {
            let mut root = div().size_full().bg(theme.colors.background).p(px(4.0));

            // The root padding remains present while maximized, so pass the
            // usable inner dimensions to the pane. Passing the raw viewport
            // makes the pane's flex measurement stale until a later drag
            // forces a new layout pass.
            let root_size = gpui::Size {
                width: (current_size.width - 8.0).max(0.0),
                height: (current_size.height - 8.0).max(0.0),
            };

            // If a pane is maximized, we want to extract just that pane node
            // and render it using the root's usable dimensions
            if let Some(max_id) = &self.maximized_pane {
                let mut max_node = None;
                tree.find_node(max_id, &mut |node| {
                    max_node = Some(node.clone());
                });
                if let Some(node) = max_node {
                    return root
                        .child(
                            div()
                                .size_full()
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .flex_none()
                                .child(self.render_node(&node, root_size, cx)),
                        )
                        .into_any_element();
                }
            }

            if self.resizing.is_some() {
                root = root
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _win, cx| {
                        if let Some(state) = &this.resizing {
                            let delta = if state.axis == Axis::Horizontal {
                                f32::from(ev.position.y) - f32::from(state.initial_mouse_pos.y)
                            } else {
                                f32::from(ev.position.x) - f32::from(state.initial_mouse_pos.x)
                            };

                            let delta_ratio = delta / state.container_size;
                            let new_ratio = (state.initial_ratio + delta_ratio).clamp(0.1, 0.9);
                            cx.emit(PaneGridEvent::ResizeSplit {
                                split_id: state.split_id.clone(),
                                ratio: new_ratio,
                            });
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _win, cx| {
                            if this.resizing.is_some() {
                                this.resizing = None;
                                cx.emit(PaneGridEvent::EndResize);
                            }
                        }),
                    );
            }

            // Each module is its own entity. Render those entities through GPUI's
            // retained-view cache so an update in one live module does not rebuild
            // and repaint every idle sibling in a populated dashboard.
            root.child(self.render_node(tree, current_size, cx))
                .into_any_element()
        } else {
            div()
                .size_full()
                .bg(theme.colors.background)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child("No layout loaded"),
                )
                .into_any_element()
        }
    }
}

impl Default for PaneGridRenderer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    // Import explicitly rather than `use super::*`: the parent pulls in
    // `gpui::test`, which would shadow the built-in `#[test]` attribute.
    use super::{
        BOOTSTRAP_SYMBOLS, PrecisionInfo, SymbolInfo, chart_precision_from_infos, module_title,
        pane_source_of, pinned_source, resolve_market, source_row, symbol_choices,
    };

    /// The bridge source a saved pane config resolves to, read exactly like the panes
    /// read it.
    fn market_source_of(
        config: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> crate::data::local_market::MarketSource {
        crate::data::source_catalog::market_source(pinned_source(config).as_ref())
    }
    use crate::data::products::ModuleKind;
    use crate::data::trade_store::DeskMarket;

    /// A pane config written by an older build: `binance` + `futures`, which
    /// was a real product while COIN-M reached the venue through the
    /// multiplexed adapter.
    fn saved_futures_pane() -> serde_json::Map<String, serde_json::Value> {
        let mut config = serde_json::Map::new();
        config.insert("exchange".to_string(), serde_json::json!("binance"));
        config.insert("symbol".to_string(), serde_json::json!("BTC/USDT"));
        config.insert("market_type".to_string(), serde_json::json!("futures"));
        config
    }

    /// Requirement: a pane saved as `binance` + `futures` degrades to the
    /// venue's first advertised product and says why — in every product-aware
    /// module, and without rewriting the layout.
    #[test]
    fn saved_binance_futures_pane_degrades_to_spot_with_a_reason() {
        let config = saved_futures_pane();
        for module in ModuleKind::ALL
            .iter()
            .copied()
            .filter(|m| m.needs_product_selection())
        {
            let (market, fallback) =
                resolve_market(Some(&config), "binance", "BTC/USDT", module.as_str());
            assert_eq!(
                market,
                DeskMarket::Spot,
                "binance/{} must fall back to spot",
                module.as_str()
            );
            let fallback = fallback
                .unwrap_or_else(|| panic!("binance/{} must say why it fell back", module.as_str()));
            assert_eq!(fallback.saved, DeskMarket::Futures);
            assert_eq!(fallback.resolved, DeskMarket::Spot);
            assert_eq!(
                fallback.note("binance", "BTC/USDT"),
                "Type saved as futures; Binance does not offer it. Showing Spot."
            );
        }
        // The user's file is untouched: resolution only reads the config.
        assert_eq!(config["market_type"], serde_json::json!("futures"));
    }

    /// A saved selection the venue still serves keeps its pane and needs no
    /// explanation, and the derivative venues keep their futures pane.
    #[test]
    fn valid_saved_selections_keep_their_pane() {
        for (exchange, saved, expected) in [
            ("binance", "spot", DeskMarket::Spot),
            ("binance", "margin", DeskMarket::Margin),
            ("binanceusdm", "futures", DeskMarket::Futures),
            ("binancecoinm", "futures", DeskMarket::Futures),
        ] {
            let mut config = serde_json::Map::new();
            config.insert("market_type".to_string(), serde_json::json!(saved));
            let (market, fallback) =
                resolve_market(Some(&config), exchange, "BTC/USDT:USDT", "execution");
            assert_eq!(market, expected, "{exchange} + {saved}");
            assert!(
                fallback.is_none(),
                "{exchange} + {saved} is still offered, so nothing to explain"
            );
        }
    }

    /// COIN-M is a venue now: a pane saved as `binancecoinm` + `spot` falls
    /// back to its futures desk and says so.
    #[test]
    fn saved_coinm_spot_pane_degrades_to_its_futures_desk() {
        let mut config = serde_json::Map::new();
        config.insert("market_type".to_string(), serde_json::json!("spot"));
        let (market, fallback) =
            resolve_market(Some(&config), "binancecoinm", "BTC/USD:BTC", "execution");
        assert_eq!(market, DeskMarket::Futures);
        let fallback = fallback.expect("the pane must be told why");
        assert_eq!(
            fallback.note("binancecoinm", "BTC/USD:BTC"),
            "Type saved as spot; Binance COIN-M Futures does not offer it. Showing COIN-M Perpetual."
        );
    }

    #[test]
    fn precision_falls_back_to_flat_catalog_fields() {
        let mut info = SymbolInfo::from_symbol("BTC/USDT");
        info.tick_size = Some(0.1);
        info.price_precision = Some(1);
        info.amount_precision = Some(3);

        let precision = chart_precision_from_infos(&[info], "BTC/USDT").expect("precision");
        assert_eq!(precision.price, Some(1));
        assert_eq!(precision.amount, Some(3));
        assert_eq!(precision.tick_size, Some(0.1));
    }

    #[test]
    fn precision_prefers_nested_values_and_matches_case_insensitively() {
        let mut info = SymbolInfo::from_symbol("BTC/USDT");
        info.precision = Some(PrecisionInfo {
            price: Some(2),
            amount: None,
            tick_size: Some(0.5),
        });
        info.tick_size = Some(9.0);
        info.amount_precision = Some(4);

        let precision = chart_precision_from_infos(&[info], "btc/usdt").expect("precision");
        assert_eq!(precision.price, Some(2));
        assert_eq!(precision.amount, Some(4));
        assert_eq!(precision.tick_size, Some(0.5));
    }

    #[test]
    fn module_title_names_panes_in_text() {
        assert_eq!(module_title("chart", "UTC"), "Chart");
        assert_eq!(module_title("orderbook", "UTC"), "Order Book");
        assert_eq!(module_title("tape", "UTC"), "Trades");
        assert_eq!(module_title("tradedesk", "UTC"), "Trade Desk");
        assert_eq!(module_title("marketcap", "UTC"), "Market Cap");
        assert_eq!(
            module_title("clock", "Asia/Ho_Chi_Minh"),
            "Asia, Ho Chi Minh"
        );
        assert_eq!(module_title("empty", "UTC"), "Select Module");
    }

    /// Source of this file, compiled in so the checks below need no filesystem.
    const RENDERER_SOURCE: &str = include_str!("renderer.rs");

    /// Source of one method or function in this file, up to the next one.
    fn source_of(item_start: &str) -> &'static str {
        let start = RENDERER_SOURCE
            .find(item_start)
            .unwrap_or_else(|| panic!("{item_start} is missing from the renderer"));
        let rest = &RENDERER_SOURCE[start + item_start.len()..];
        // Methods sit four spaces deep inside their `impl`, free functions at
        // the file root; either way the next declaration ends this one.
        let end = rest
            .find("\n    fn ")
            .or_else(|| rest.find("\nfn "))
            .unwrap_or(rest.len());
        &RENDERER_SOURCE[start..start + item_start.len() + end]
    }

    /// Requirement: an empty pane offers every module, including the three the
    /// old hardcoded array had dropped (`agent`, `alerts`, `history`).
    #[test]
    fn empty_pane_selector_covers_every_module() {
        use crate::data::products::PANE_MODULES;

        let selector = source_of("fn render_placeholder_selector");
        assert!(
            selector.contains("PANE_MODULES"),
            "the selector must render the single module list"
        );
        assert!(
            selector.matches("PANE_MODULES").count() >= 3,
            "each layout (grid, list, dropdown) renders the list"
        );
        for module in PANE_MODULES {
            assert!(
                !selector.contains(&format!("\"{}\"", module.id())),
                "{} must come from PANE_MODULES, not a local id",
                module.id()
            );
            assert!(!module.label().is_empty());
            assert!(
                !module.description().is_empty(),
                "{} needs the selector's one-line description",
                module.id()
            );
        }
        for id in ["agent", "alerts", "history"] {
            assert!(
                PANE_MODULES.iter().any(|module| module.id() == id),
                "{id} must be selectable from an empty pane"
            );
        }
        let agent = PANE_MODULES
            .iter()
            .find(|module| module.id() == "agent")
            .expect("agent is listed");
        assert_eq!(agent.label(), "AI Agent");
    }

    /// Requirement: module-type components name modules in text, with no icon.
    ///
    /// A grep-style check over the compiled source: the empty-pane selector and
    /// the module-type menu may not reference an icon path or an `Icon`, and the
    /// module list carries no icon column at all.
    #[test]
    fn module_type_components_have_no_icons() {
        for (name, source) in [
            (
                "empty-pane selector",
                source_of("fn render_placeholder_selector"),
            ),
            ("module-type menu", source_of("fn menu_module_type_section")),
        ] {
            assert!(
                !source.contains("icons/"),
                "{name} still references an icon path"
            );
            assert!(!source.contains("Icon::"), "{name} still renders an Icon");
        }
        let module_list = include_str!("../../../data/products.rs");
        assert!(
            !module_list.contains(concat!(".", "svg")),
            "the module list must not carry image paths"
        );
        assert!(
            !module_list.to_lowercase().contains("icon"),
            "modules are described by label and description only"
        );
    }

    #[test]
    fn missing_symbol_has_no_precision() {
        let info = SymbolInfo::from_symbol("ETH/USDT");
        assert!(chart_precision_from_infos(&[info], "BTC/USDT").is_none());
    }

    /// Requirement: the pane settings popup is data-driven.
    ///
    /// A grep-style check over the compiled source, in the style of the
    /// `source_of` checks above: the popup must build its sections from
    /// [`crate::data::module_settings`], and the functions that do it must not
    /// name a market module at all. A `match` on a `module_type` literal in here
    /// is exactly the hardcoding this replaced, so it fails the build.
    #[test]
    fn the_pane_settings_popup_is_data_driven() {
        // The popup's whole block: from its entry point up to the clock's own
        // section, which is not a market section. `source_of` reaches to the next
        // indented method, which for a free function would run past the block.
        let popup_start = RENDERER_SOURCE
            .find("fn pane_settings_menu")
            .expect("the popup entry point");
        let popup_end = RENDERER_SOURCE
            .find("fn menu_timezone_section")
            .expect("the clock section");
        let popup = &RENDERER_SOURCE[popup_start..popup_end];

        assert!(
            popup.contains("settings_for"),
            "the popup must read the module settings table"
        );
        assert!(
            popup.contains("settings.fields"),
            "the popup must iterate the row's fields"
        );
        assert!(
            popup.matches("menu_module_type_section").count() >= 3,
            "a pane with no row must still be able to change module"
        );
        assert!(
            popup.contains("source_catalog"),
            "the Source section must read the runtime source catalog"
        );

        // Every field the table can declare has exactly one builder. A new
        // `SettingField` without an arm here is a section that never renders.
        for field in [
            "SettingField::ModuleType",
            "SettingField::Source",
            "SettingField::Exchange",
            "SettingField::Product",
            "SettingField::Symbol",
            "SettingField::Timeframe",
            "SettingField::ChartType",
        ] {
            assert!(popup.contains(field), "the popup never renders {field}");
        }

        // No market module may be named here: which sections a module gets is
        // the table's decision, not the renderer's.
        for module in [
            "chart",
            "ticker",
            "orderbook",
            "trades",
            "tape",
            "execution",
            "tradedesk",
            "positions",
            "watchlist",
            "marketcap",
        ] {
            let literal = format!("\"{module}\"");
            assert!(
                !popup.contains(&literal),
                "the pane settings popup still matches on {literal}"
            );
        }
        assert!(
            !popup.contains("module_type.to_lowercase().as_str()"),
            "the popup still dispatches on the module type string"
        );
        // The venue list is the catalog's, not a local array of ids.
        assert!(
            !popup.contains("\"binance\""),
            "the Source section must not carry a hardcoded venue list"
        );
    }

    /// Requirement: the chart toolbar and the pane Timeframe section offer one
    /// interval vocabulary, and it lives in the source catalog.
    #[test]
    fn the_interval_vocabulary_has_one_definition() {
        assert!(
            !RENDERER_SOURCE.contains("\"1s\", \"1m\""),
            "the renderer must not carry its own interval list"
        );
        assert!(
            RENDERER_SOURCE.contains("source_catalog::TIMEFRAMES"),
            "the chart toolbar must render the catalog's interval list"
        );
        assert_eq!(
            crate::data::source_catalog::TIMEFRAMES.first(),
            Some(&"1s"),
            "the shared list starts at the fastest interval"
        );
    }

    /// Requirement: a legacy pane config resolves to its venue for the popup, and its
    /// bridge keeps the process preference it had before `source` existed.
    #[test]
    fn a_pane_without_a_source_reads_its_venue() {
        use crate::data::local_market::MarketSource;
        use crate::data::source_catalog::MarketSourceId;

        let legacy = saved_futures_pane();
        assert_eq!(
            pane_source_of(Some(&legacy)),
            Some(MarketSourceId::venue("binance")),
            "the popup shows the venue the pane reads"
        );
        // Nothing was pinned, so the app-wide source still decides — a configured feed
        // must not be silently ignored by an upgraded layout.
        assert_eq!(pinned_source(Some(&legacy)), None);
        assert_eq!(
            market_source_of(Some(&legacy)),
            MarketSource::Auto,
            "a layout with no `source` key keeps following the process preference"
        );

        // A written source pins the pane.
        let mut venue = serde_json::Map::new();
        venue.insert("source".into(), serde_json::json!("venue:okx"));
        venue.insert("exchange".into(), serde_json::json!("okx"));
        assert_eq!(
            pinned_source(Some(&venue)),
            Some(MarketSourceId::venue("okx"))
        );
        assert_eq!(market_source_of(Some(&venue)), MarketSource::Local);

        let mut feed = serde_json::Map::new();
        feed.insert("source".into(), serde_json::json!("feed:desk"));
        feed.insert("exchange".into(), serde_json::json!("binance"));
        assert_eq!(
            pane_source_of(Some(&feed)),
            Some(MarketSourceId::feed("desk"))
        );
        assert_eq!(
            market_source_of(Some(&feed)),
            MarketSource::Feed("desk".to_string())
        );

        // Nothing saved: the process preference still decides, exactly as before.
        assert_eq!(pane_source_of(None), None);
        assert_eq!(market_source_of(None), MarketSource::Auto);
    }

    /// Requirement: the `Symbol` section works before a venue's catalogue has loaded.
    ///
    /// The catalogue is process-cached and never persisted, so a cold start, Guest Mode
    /// with no reachable catalogue or an offline launch has none. The pane's own symbol
    /// comes first, then the bootstrap list, and both are filtered by product class — a
    /// spot pane is never offered a perpetual. A catalogue that *has* loaded stays the
    /// truth: an empty one keeps the honest "No symbol in this product".
    #[test]
    fn the_symbol_section_survives_an_unloaded_catalogue() {
        use crate::data::models::SymbolInfo;
        use crate::data::trade_store::DeskMarket;

        // Not loaded: the pane's own pair first, then the bootstrap list.
        let unloaded = symbol_choices("binance", DeskMarket::Spot, "ETH/BTC", false, &[]);
        assert_eq!(unloaded.first().map(String::as_str), Some("ETH/BTC"));
        assert!(unloaded.contains(&"BTC/USDT".to_string()), "{unloaded:?}");
        assert_eq!(
            unloaded.len(),
            1 + BOOTSTRAP_SYMBOLS.len(),
            "every bootstrap pair fits a spot pane: {unloaded:?}"
        );
        // The current symbol is never offered twice.
        let current_is_bootstrap =
            symbol_choices("binance", DeskMarket::Spot, "BTC/USDT", false, &[]);
        assert_eq!(current_is_bootstrap.len(), BOOTSTRAP_SYMBOLS.len());
        assert_eq!(
            current_is_bootstrap.first().map(String::as_str),
            Some("BTC/USDT")
        );
        assert_eq!(
            current_is_bootstrap
                .iter()
                .filter(|s| *s == "BTC/USDT")
                .count(),
            1
        );

        // The product class is honoured: a spot-only pair is not offered to a futures
        // pane, so a derivatives desk shows nothing rather than the wrong instrument.
        assert!(
            symbol_choices("binance", DeskMarket::Futures, "BTC/USDT", false, &[]).is_empty(),
            "a spot pair must never be offered to a futures pane on a spot venue"
        );
        // On a derivative venue every plain pair *is* a futures instrument, so the
        // pane's own symbol leads the same list.
        let futures_venue =
            symbol_choices("binanceusdm", DeskMarket::Futures, "BTC/USDT", false, &[]);
        assert_eq!(futures_venue.first().map(String::as_str), Some("BTC/USDT"));
        assert_eq!(futures_venue.len(), BOOTSTRAP_SYMBOLS.len());
        // A derivative-shaped current pair is dropped from a spot pane's list, which
        // keeps the spot bootstrap instead of offering the wrong instrument.
        let spot_pane = symbol_choices("binance", DeskMarket::Spot, "BTC/USDT:USDT", false, &[]);
        assert!(
            !spot_pane.contains(&"BTC/USDT:USDT".to_string()),
            "a perpetual is not a spot instrument: {spot_pane:?}"
        );
        assert_eq!(spot_pane, BOOTSTRAP_SYMBOLS);

        // Loaded but empty: the venue answered and has nothing in this product. That is
        // the honest empty state, and the bootstrap must not paper over it.
        assert!(symbol_choices("binance", DeskMarket::Spot, "BTC/USDT", true, &[]).is_empty());

        // Loaded: the catalogue is the list, whatever the pane was showing.
        let infos = [
            SymbolInfo::from_symbol("ETH/USDT"),
            SymbolInfo::from_symbol("BTC/USDT"),
        ];
        assert_eq!(
            symbol_choices("binance", DeskMarket::Spot, "SOL/USDT", true, &infos),
            vec!["ETH/USDT".to_string(), "BTC/USDT".to_string()]
        );
    }

    /// Requirement: the picker and the pane agree about a source that cannot
    /// serve a module — one disabled row, one empty state, one reason.
    #[test]
    fn a_source_row_that_cannot_serve_says_what_it_declares() {
        use crate::data::normalize::PayloadFormat;
        use crate::data::source_catalog::{
            ChannelSet, MarketSourceId, SourceCapabilities, SourceEntry, market_source,
            unavailable_reason, venue_capabilities,
        };

        let venue = SourceEntry {
            id: MarketSourceId::venue("binance"),
            label: "Binance".to_string(),
            capabilities: venue_capabilities("binance"),
        };
        assert_eq!(
            source_row(&venue, ChannelSet::OHLCV),
            ("Binance".to_string(), false)
        );

        let feed = SourceEntry {
            id: MarketSourceId::feed("desk"),
            label: "Desk Feed".to_string(),
            capabilities: SourceCapabilities {
                channels: ChannelSet::TICKER,
                history: false,
                products: Vec::new(),
                timeframes: None,
                cadence_ms: None,
                dialect: PayloadFormat::Native,
            },
        };
        // The row is offered for a channel the feed declares, and disabled with the
        // declared list for one it does not.
        assert_eq!(
            source_row(&feed, ChannelSet::TICKER),
            ("Desk Feed".to_string(), false)
        );
        let (label, disabled) = source_row(&feed, ChannelSet::OHLCV);
        assert!(disabled, "a feed without ohlcv must not be selectable");
        assert!(label.contains("declares ticker"), "{label}");

        // The bridge follows the pane's choice, and the gate names the channels.
        assert_eq!(
            market_source(Some(&MarketSourceId::feed("desk"))),
            crate::data::local_market::MarketSource::Feed("desk".to_string())
        );
        assert!(unavailable_reason(&MarketSourceId::venue("binance"), ChannelSet::ALL).is_none());
    }
}
