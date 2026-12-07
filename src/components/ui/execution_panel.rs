//! Interactive trade desk for sizing and executing live & paper orders against the market feed.
//! Supports real-time GatewayRegistry exchange/symbol switching, live API integration,
//! instant paper fills, leverage management, and position PnL tracking.

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, hsla, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::dock::{Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::theme::ActiveTheme;
use gpui_component::{Sizable, h_flex, v_flex};

use crate::components::ui::toast;
use crate::data::api_management;
use crate::data::feed::TickFeed;
use crate::data::gateway_registry::GatewayRegistry;
pub use crate::data::trade_store::{
    DeskMarket, DeskPosition, TradeOrder as PaperOrder, TradeOrderType as OrderType,
    TradeSide as Side, TradeStore, TradingMode,
};

/// One order action of the trade desk's action bar.
///
/// Label, hover text and the side each button submits are data, so the button
/// text cannot drift away from the order it places: the action bar renders this
/// table and the tests assert it. The pairing is fixed — `ASK` buys at the
/// offer, `BID` sells into the bid — for every trade type (spot, margin,
/// futures) and every mode (paper, live), and it does not vary with pane width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TradeAction {
    /// Stable element id, so automation can target the button.
    pub id: &'static str,
    /// Button text. Never abbreviated, decorated or swapped.
    pub label: &'static str,
    /// Hover text: `bid`/`ask` can also read as price levels, so the mapping is
    /// spelled out on hover.
    pub hover: &'static str,
    /// Side the button submits: `ASK` is `Side::Long`, `BID` is `Side::Short`.
    pub side: Side,
}

/// The action bar, left to right: ASK (buy) then BID (sell).
pub const TRADE_ACTIONS: [TradeAction; 2] = [
    TradeAction {
        id: "submit-ask-btn",
        label: "ASK",
        hover: "Buy at ask",
        side: Side::Long,
    },
    TradeAction {
        id: "submit-bid-btn",
        label: "BID",
        hover: "Sell at bid",
        side: Side::Short,
    },
];

pub struct ExecutionPanel {
    feed: TickFeed,
    title: String,
    exchange: String,
    symbol: String,
    pane_id: Option<String>,
    focus_handle: FocusHandle,
    width: f32,
    height: f32,
    side: Side,
    order_type: OrderType,
    leverage: u32,
    margin: f64,
    is_live_mode: bool,
    /// The pane's product (`market_type` in the module config): spot, margin or
    /// futures. The desk has no product switch of its own.
    market_type: DeskMarket,
    /// Why this venue cannot serve the pane's product, when it cannot.
    ///
    /// Cached: the render path must not clone the symbol catalog every frame,
    /// so it is recomputed when the venue/product changes and once more when the
    /// venue's catalog finishes loading.
    product_problem: Option<String>,
    /// Why the pane's saved `Type` is not the one it trades, when it is not.
    ///
    /// The pane resolver replaces a saved product the venue no longer advertises
    /// (`binance` + `futures`, after COIN-M became the `binancecoinm` catalog
    /// id) and hands the desk the reason. The layout file is never rewritten, so
    /// this line is how the user learns about the fallback.
    market_fallback: Option<String>,
    /// True once the availability check has seen the venue's loaded catalog.
    catalog_seen: bool,
    /// Real quote-currency balance fetched from the selected exchange.
    live_balance: Option<f64>,
    live_balance_loading: bool,
    live_balance_error: Option<String>,
    last_live_balance_fetch: Option<std::time::Instant>,
    last_price: Option<f64>,
    price_direction: i8, // 1 = up, -1 = down, 0 = neutral
    limit_price: Option<f64>,
    price_input: Option<Entity<InputState>>,
    margin_input: Option<Entity<InputState>>,
    size_input: Option<Entity<InputState>>,
    price_focused: bool,
    margin_focused: bool,
    size_focused: bool,
}

impl ExecutionPanel {
    pub fn new(
        feed: TickFeed,
        title: impl Into<String>,
        symbol: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let title_str = title.into();
        let sym_str = symbol.into();

        let ex = title_str
            .split_whitespace()
            .next()
            .unwrap_or("binance")
            .to_lowercase();

        let feed_for_timer = feed.clone();
        cx.spawn(async move |this, cx| {
            let mut last_seq = feed_for_timer.sequence();
            let mut last_ver = 0;
            let mut last_credit_rev = u64::MAX;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let sequence = feed_for_timer.sequence();
                let ver = TradeStore::global().lock().unwrap().version;
                let credit_rev = crate::data::credits::CreditStore::revision();
                let changed =
                    sequence != last_seq || ver != last_ver || credit_rev != last_credit_rev;
                last_seq = sequence;
                last_ver = ver;
                last_credit_rev = credit_rev;
                if this
                    .update(cx, |this, cx| {
                        if changed {
                            if let Some(prev) = this.last_price {
                                if let Some(p) = this.price() {
                                    if p > prev {
                                        this.price_direction = 1;
                                    } else if p < prev {
                                        this.price_direction = -1;
                                    }
                                }
                            }
                            if let Some(p) = this.price() {
                                this.last_price = Some(p);
                            }
                        }
                        // Publish the mark price every tick (not only when the UI
                        // notices a change) so it is always the freshest feed value
                        // that the trade desk, positions panel and chart read.
                        if let Some(p) = this.price() {
                            TradeStore::global()
                                .lock()
                                .unwrap()
                                .set_mark_price(&this.symbol, p);
                        }
                        if this.is_live_mode {
                            let due = this
                                .last_live_balance_fetch
                                .map(|t| t.elapsed() >= std::time::Duration::from_secs(30))
                                .unwrap_or(true);
                            if due {
                                this.refresh_live_balance(cx);
                            }
                        }
                        // Until the venue's symbol catalog arrives, the
                        // product check can only see the contract. Re-run it
                        // once the catalog lands, so "no symbol in this
                        // product" is reported instead of a forever-spinner.
                        if !this.catalog_seen {
                            let previous = this.product_problem.clone();
                            this.refresh_product_problem();
                            if this.product_problem != previous {
                                cx.notify();
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let initial_price = TradeStore::global()
            .lock()
            .ok()
            .and_then(|ts| ts.get_mark_price(&sym_str));

        TradeStore::global().lock().unwrap().active_mode = TradingMode::Live;
        let market_type = DeskMarket::default_for_exchange(&ex);

        let mut panel = Self {
            feed,
            title: title_str,
            exchange: ex,
            symbol: sym_str,
            pane_id: None,
            focus_handle: cx.focus_handle(),
            width: 360.0,
            height: 480.0,
            side: Side::Long,
            order_type: OrderType::Market,
            leverage: 10,
            margin: 100.0,
            // The desk opens in live mode by default; restored panes override
            // this from their saved module config.
            is_live_mode: true,
            market_type,
            product_problem: None,
            market_fallback: None,
            catalog_seen: false,
            live_balance: None,
            live_balance_loading: false,
            live_balance_error: None,
            last_live_balance_fetch: None,
            last_price: initial_price,
            price_direction: 0,
            limit_price: None,
            price_input: None,
            margin_input: None,
            size_input: None,
            price_focused: false,
            margin_focused: false,
            size_focused: false,
        };
        // A saved layout can pair a product with a symbol from another product
        // (older builds did not filter). Repair it before the desk renders, so
        // a spot desk never opens on `BTC/USDT:USDT`.
        panel.reconcile_symbol();
        panel.refresh_product_problem();
        panel
    }

    pub fn set_size(&mut self, width: f32, height: f32) {
        let w = width.max(10.0);
        let h = height.max(10.0);
        if (self.width - w).abs() < 0.5 && (self.height - h).abs() < 0.5 {
            return;
        }
        self.width = w;
        self.height = h;
    }

    pub fn has_size(&self, width: f32, height: f32) -> bool {
        let w = width.max(10.0);
        let h = height.max(10.0);
        (self.width - w).abs() < 0.5 && (self.height - h).abs() < 0.5
    }

    /// Point the desk at another venue.
    ///
    /// The product is **not** re-derived here: it is the pane's `market_type`
    /// (see [`ExecutionPanel::set_market_type`]), so the desk cannot start
    /// showing a market the pane settings never selected. The saved symbol is
    /// repaired to the pane's product when it does not belong to it.
    pub fn set_exchange(&mut self, exchange: impl Into<String>) {
        let exchange = exchange.into();
        if exchange == self.exchange {
            return;
        }
        self.exchange = exchange;
        self.limit_price = None;
        self.price_focused = false;
        self.margin_focused = false;
        self.size_focused = false;
        self.live_balance = None;
        self.live_balance_error = None;
        self.live_balance_loading = false;
        self.reconcile_symbol();
        self.refresh_product_problem();
    }

    pub fn set_pane_id(&mut self, pane_id: impl Into<String>) {
        self.pane_id = Some(pane_id.into());
    }

    /// Apply the persisted live/paper mode when a pane is restored.
    pub fn set_live_mode(&mut self, live: bool) {
        self.is_live_mode = live;
        TradeStore::global().lock().unwrap().active_mode = self.active_mode();
    }

    /// Apply the pane's persisted product (`market_type` in the module config).
    ///
    /// This is the desk's only source of product: module settings write the
    /// pane's `Type`, the pane resolver reads it, and the desk follows. There is
    /// no separate product switch here that could contradict it.
    pub fn set_market_type(&mut self, market_type: DeskMarket) {
        self.market_type = market_type;
        if market_type == DeskMarket::Spot {
            self.leverage = 1;
            self.side = Side::Long;
        }
        // The live balance is account-type specific, so drop the cached value.
        self.live_balance = None;
        self.live_balance_error = None;
        self.live_balance_loading = false;
        // A symbol from another product is replaced by one from this product.
        self.reconcile_symbol();
        self.refresh_product_problem();
    }

    /// Explain a saved `Type` the pane had to replace.
    ///
    /// Set by the pane resolver every frame it renders the desk, so the note
    /// disappears as soon as the pane's saved product is one the venue serves
    /// again. `None` when nothing was replaced.
    pub fn set_market_fallback(&mut self, note: Option<String>) {
        if self.market_fallback != note {
            self.market_fallback = note;
        }
    }

    /// [`ExecutionPanel::set_market_fallback`]: the note to display, if any.
    pub fn market_fallback(&self) -> Option<&str> {
        self.market_fallback.as_deref()
    }

    /// Persist the current live/paper mode into the pane's module config.
    fn persist_live_mode(&self, cx: &mut Context<Self>) {
        let Some(pane_id) = self.pane_id.clone() else {
            return;
        };
        let live_mode = self.is_live_mode;
        cx.spawn(async move |_this, cx| {
            let mut config = serde_json::Map::new();
            config.insert(
                "live_mode".to_string(),
                serde_json::Value::Bool(live_mode),
            );
            let _ = cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(
                |global, cx| {
                    let _ = global.view.update(cx, |view, cx| {
                        view.handle_pane_event(
                            &crate::components::ui::pane_grid::renderer::PaneGridEvent::UpdateModuleConfig {
                                pane_id,
                                config: serde_json::Value::Object(config),
                            },
                            cx,
                        );
                    });
                },
            );
        })
        .detach();
    }

    fn price(&self) -> Option<f64> {
        self.feed
            .latest()
            .map(|t| t.price)
            .filter(|p| p.is_finite() && *p > 0.0)
            .or_else(|| {
                TradeStore::global()
                    .lock()
                    .ok()
                    .and_then(|ts| ts.get_mark_price(&self.symbol))
            })
    }

    fn fmt_price(v: f64) -> String {
        if v >= 1000.0 {
            format!("{v:.2}")
        } else if v >= 1.0 {
            format!("{v:.4}")
        } else {
            format!("{v:.6}")
        }
    }

    fn fmt_size(qty: f64) -> String {
        if !qty.is_finite() || qty <= 0.0 {
            "0.00".to_string()
        } else if qty >= 1000.0 {
            format!("{qty:.1}")
        } else if qty >= 100.0 {
            format!("{qty:.2}")
        } else if qty >= 1.0 {
            format!("{qty:.3}")
        } else if qty >= 0.01 {
            format!("{qty:.4}")
        } else {
            format!("{qty:.6}")
        }
    }

    /// Pick black or white text for a filled button so the label stays legible
    /// regardless of the selected theme's bullish/bearish colors.
    fn contrasting_text(bg: gpui::Hsla) -> gpui::Hsla {
        let rgb = bg.to_rgb();
        let linear = |channel: f32| {
            if channel <= 0.03928 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        let luma = 0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b);
        // 0.179 is the luminance where black and white text have equal contrast.
        if luma > 0.179 {
            gpui::black()
        } else {
            gpui::white()
        }
    }

    fn base_asset(&self) -> &str {
        if let Some(pos) = self.symbol.find('/') {
            &self.symbol[..pos]
        } else if let Some(pos) = self.symbol.find('-') {
            &self.symbol[..pos]
        } else {
            &self.symbol
        }
    }

    fn quote_asset(&self) -> &str {
        let quote = if let Some(pos) = self.symbol.find('/') {
            &self.symbol[pos + 1..]
        } else if let Some(pos) = self.symbol.find('-') {
            &self.symbol[pos + 1..]
        } else {
            "USDT"
        };
        // Futures symbols may carry a settlement suffix, e.g. BTC/USDT:USDT.
        quote.split(':').next().unwrap_or(quote)
    }

    /// Product family the pane's selection resolves to for the current venue
    /// and symbol.
    ///
    /// The desk has no product switch of its own: this is the pane's `Type`
    /// (`market_type` in the module config) expressed on the catalog axis.
    fn product(&self) -> crate::data::products::MarketType {
        self.market_type.product(&self.exchange, &self.symbol)
    }

    /// `Binance · USD-M Futures`: the venue and the product actually traded.
    ///
    /// Both halves come from the product contract — the venue from
    /// [`products::exchange_label`] and the product from
    /// [`products::ExchangeProduct::label`] — never from the raw catalog id or a
    /// generic `FUTURES`.
    fn venue_label(&self) -> String {
        crate::data::products::exchange_product_label(&self.exchange, self.product())
    }

    /// Symbols of this venue that belong to the pane's product.
    ///
    /// Empty means the venue has no instrument in that product.
    fn symbols_for_product(&self) -> Vec<String> {
        let infos = GatewayRegistry::global().symbol_infos(&self.exchange);
        crate::data::trade_store::symbols_for_market(&self.exchange, self.market_type, &infos)
    }

    /// Move to a symbol of the pane's product when the saved one belongs to
    /// another product.
    ///
    /// A layout written before the desk filtered by product can hold
    /// `binance` + `spot` + `BTC/USDT:USDT`. The desk repairs that in memory
    /// instead of trading the wrong market; when the venue has no symbol in the
    /// pane's product the symbol is left alone and
    /// [`ExecutionPanel::product_unavailable`] explains why nothing is shown.
    fn reconcile_symbol(&mut self) -> bool {
        let infos = GatewayRegistry::global().symbol_infos(&self.exchange);
        match crate::data::trade_store::symbol_for_market(
            &self.exchange,
            self.market_type,
            &self.symbol,
            &infos,
        ) {
            Some(symbol) if symbol != self.symbol => {
                self.symbol = symbol;
                true
            }
            _ => false,
        }
    }

    /// Why the desk cannot show the pane's product, or `None` when it can.
    ///
    /// Read from the cached check (see [`ExecutionPanel::refresh_product_problem`])
    /// so rendering never touches the symbol catalog.
    pub fn product_unavailable(&self) -> Option<&str> {
        self.product_problem.as_deref()
    }

    /// The venue does not advertise the pane's product at all.
    ///
    /// Pure contract check: no catalog, no allocation beyond the message.
    fn contract_problem(&self) -> Option<String> {
        if crate::data::products::advertised(&self.exchange).is_none()
            || crate::data::products::advertises(&self.exchange, self.product())
        {
            return None;
        }
        Some(format!(
            "{} does not offer {}. Pick a product this venue trades in the pane's Type \
             menu (module settings).",
            crate::data::products::exchange_display_name(&self.exchange),
            self.market_type.product_label(&self.exchange, &self.symbol),
        ))
    }

    /// Recompute [`ExecutionPanel::product_problem`].
    ///
    /// A venue that trades the product but has no symbol in it is only
    /// detectable from the loaded catalog, which is cloned — so this is called
    /// on venue/product changes and, from the ticker, only until the catalog has
    /// been seen once.
    fn refresh_product_problem(&mut self) {
        self.catalog_seen = GatewayRegistry::global().symbols_loaded(&self.exchange);
        self.product_problem = self.contract_problem().or_else(|| {
            if self.catalog_seen && self.symbols_for_product().is_empty() {
                Some(format!(
                    "There is no {} symbol to trade here. Pick another Type or venue in the \
                     pane's module settings.",
                    self.market_type.product_label(&self.exchange, &self.symbol),
                ))
            } else {
                None
            }
        });
    }

    fn calculate_liquidation(&self, entry: f64) -> f64 {
        let lev = self.leverage.max(1) as f64;
        let mmr = 0.005; // 0.5% maintenance margin
        match self.side {
            Side::Long => (entry * (1.0 - (1.0 / lev) + mmr)).max(0.0),
            Side::Short => entry * (1.0 + (1.0 / lev) - mmr),
        }
    }

    pub fn active_mode(&self) -> TradingMode {
        if self.is_live_mode {
            TradingMode::Live
        } else {
            TradingMode::Paper
        }
    }

    /// Maximum amount the desk can commit for the current side and market.
    ///
    /// Buys are capped by the quote cash balance. Spot sells are capped by the
    /// base-asset holding, priced in the quote currency.
    fn max_order_amount(&self, mode: TradingMode) -> f64 {
        if self.market_type == DeskMarket::Spot && self.side == Side::Short {
            let price = match self.order_type {
                OrderType::Limit => self.limit_price.or_else(|| self.price()),
                OrderType::Market => self.price(),
            }
            .unwrap_or(0.0);
            let qty = TradeStore::global()
                .lock()
                .map(|store| store.available_spot_quantity(mode, &self.symbol))
                .unwrap_or(0.0);
            (qty * price).max(0.0)
        } else {
            TradeStore::global()
                .lock()
                .map(|store| store.balance(mode))
                .unwrap_or(0.0)
        }
    }

    /// Clamp helper that keeps the historical $10 floor for cash orders while
    /// letting spot sells use the full holding value even when it is small.
    fn amount_cap(&self, mode: TradingMode) -> f64 {
        let max = self.max_order_amount(mode);
        if self.market_type == DeskMarket::Spot && self.side == Side::Short {
            max
        } else {
            max.max(10.0)
        }
    }

    /// Refresh the real account balance for the selected exchange.
    ///
    /// Runs the blocking CCXT request on the shared Tokio runtime and applies
    /// the result back on the GPUI thread. The periodic timer calls this again
    /// once the refresh interval has elapsed; results from a previous venue are
    /// discarded if the desk switches exchanges mid-request.
    fn refresh_live_balance(&mut self, cx: &mut Context<Self>) {
        if !self.is_live_mode || self.live_balance_loading {
            return;
        }

        let exchange = self.exchange.clone();
        let exchange_for_result = exchange.clone();
        let quote = self.quote_asset().to_string();
        let quote_for_result = quote.clone();
        let market_type = self.market_type;
        let market_type_for_result = market_type;

        self.live_balance_loading = true;
        self.last_live_balance_fetch = Some(std::time::Instant::now());

        let (tx, rx) = tokio::sync::oneshot::channel();
        crate::data::client::tokio_runtime().spawn(async move {
            let result = crate::data::exchange_balance::fetch_available_balance(
                &exchange,
                &quote,
                market_type,
            )
            .await;
            let _ = tx.send(result);
        });

        cx.spawn(async move |this, cx| {
            let result = rx
                .await
                .unwrap_or_else(|_| Err("Live balance request was cancelled".to_string()));
            this.update(cx, |this, cx| {
                // Ignore a response that arrived after the desk switched venues
                // or changed to a symbol with a different quote currency.
                if this.exchange != exchange_for_result
                    || this.quote_asset() != quote_for_result.as_str()
                    || this.market_type != market_type_for_result
                {
                    this.live_balance_loading = false;
                    return;
                }
                this.live_balance_loading = false;
                match result {
                    Ok(balance) => {
                        this.live_balance = Some(balance);
                        this.live_balance_error = None;
                        TradeStore::global()
                            .lock()
                            .unwrap()
                            .set_live_balance(balance);
                    }
                    Err(error) => {
                        // Avoid re-notifying the same failure on every refresh.
                        let is_new_error =
                            this.live_balance_error.as_deref() != Some(error.as_str());
                        this.live_balance_error = Some(error.clone());
                        if is_new_error {
                            toast::system(format!("LIVE BALANCE: {error}"))
                                .error()
                                .push_ctx(cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn adjust_margin(&mut self, delta: f64, cx: &mut Context<Self>) {
        let mode = self.active_mode();
        let cap = self.amount_cap(mode);
        let floor = if self.market_type == DeskMarket::Spot && self.side == Side::Short {
            0.0
        } else {
            10.0
        };
        let new_margin = (self.margin + delta).max(floor).min(cap.max(floor));
        self.margin = (new_margin * 100.0).round() / 100.0;
        self.margin_focused = false;
        self.size_focused = false;
        cx.notify();
    }

    pub fn set_margin_percent(&mut self, pct: f64, cx: &mut Context<Self>) {
        let mode = self.active_mode();
        let cap = self.amount_cap(mode);
        let raw = cap * pct;
        let rounded = if raw >= 100.0 {
            (raw / 25.0).round() * 25.0
        } else {
            (raw * 10.0).round() / 10.0
        };
        let floor = if self.market_type == DeskMarket::Spot && self.side == Side::Short {
            0.0
        } else {
            10.0
        };
        self.margin = rounded.max(floor).min(cap.max(floor));
        self.margin_focused = false;
        self.size_focused = false;
        cx.notify();
    }

    /// Switch venue and keep the pane's product.
    ///
    /// The product comes from the pane (`market_type`), never from the venue:
    /// a `spot` pane that switches to `binance` stays on spot and keeps only a
    /// spot symbol. When the new venue has no instrument in the pane's product,
    /// the symbol is left alone and [`ExecutionPanel::product_unavailable`]
    /// explains the empty state instead of substituting another product.
    pub fn switch_exchange(&mut self, new_exchange: String, cx: &mut Context<Self>) {
        self.exchange = new_exchange.clone();
        self.limit_price = None;
        self.price_focused = false;
        self.margin_focused = false;
        self.size_focused = false;
        self.live_balance = None;
        self.live_balance_error = None;
        // Allow a fresh request even if the previous venue's request is still
        // in flight; its result is discarded by the exchange check below.
        self.live_balance_loading = false;
        if self.market_type == DeskMarket::Spot {
            self.leverage = 1;
            self.side = Side::Long;
        }
        self.reconcile_symbol();
        self.refresh_product_problem();
        // Refresh after the symbol update so the request uses the new venue's
        // quote currency and account type.
        if self.is_live_mode {
            self.refresh_live_balance(cx);
        }

        if let Some(ref pid) = self.pane_id {
            let pane_id = pid.clone();
            let ex = self.exchange.clone();
            let sym = self.symbol.clone();
            let market_type = self.market_type.as_str().to_string();
            cx.spawn(async move |_this, cx| {
                let mut config = serde_json::Map::new();
                config.insert("exchange".to_string(), serde_json::Value::String(ex));
                config.insert("symbol".to_string(), serde_json::Value::String(sym));
                config.insert(
                    "market_type".to_string(),
                    serde_json::Value::String(market_type),
                );
                let _ = cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(
                    |global, cx| {
                        let _ = global.view.update(cx, |view, cx| {
                            view.handle_pane_event(
                                &crate::components::ui::pane_grid::renderer::PaneGridEvent::UpdateModuleConfig {
                                    pane_id,
                                    config: serde_json::Value::Object(config),
                                },
                                cx,
                            );
                        });
                    },
                );
            })
            .detach();
        }
        cx.notify();
    }

    pub fn switch_symbol(&mut self, new_symbol: String, cx: &mut Context<Self>) {
        let previous_quote = self.quote_asset().to_string();
        self.symbol = new_symbol.clone();
        self.limit_price = None;
        self.price_focused = false;
        self.margin_focused = false;
        self.size_focused = false;
        // A spot sell side is only valid while the new symbol has a holding.
        if self.market_type == DeskMarket::Spot && self.side == Side::Short {
            let has_holding = TradeStore::global()
                .lock()
                .map(|store| store.available_spot_quantity(self.active_mode(), &self.symbol) > 0.0)
                .unwrap_or(false);
            if !has_holding {
                self.side = Side::Long;
            }
        }
        // The live balance is denominated in the quote currency, so refresh it
        // when the new symbol settles in a different currency.
        if self.is_live_mode && self.quote_asset() != previous_quote.as_str() {
            self.live_balance = None;
            self.live_balance_loading = false;
            self.refresh_live_balance(cx);
        }
        if let Some(ref pid) = self.pane_id {
            let pane_id = pid.clone();
            let sym = self.symbol.clone();
            cx.spawn(async move |_this, cx| {
                let mut config = serde_json::Map::new();
                config.insert("symbol".to_string(), serde_json::Value::String(sym));
                let _ = cx.update_global::<crate::components::pages::home::GlobalHomeView, _>(
                    |global, cx| {
                        let _ = global.view.update(cx, |view, cx| {
                            view.handle_pane_event(
                                &crate::components::ui::pane_grid::renderer::PaneGridEvent::UpdateModuleConfig {
                                    pane_id,
                                    config: serde_json::Value::Object(config),
                                },
                                cx,
                            );
                        });
                    },
                );
            })
            .detach();
        }
        cx.notify();
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.price_input.is_none() {
            let mark = self.price();
            let initial_p = self.limit_price.or(mark);
            let p_str = initial_p.map(Self::fmt_price).unwrap_or_default();
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("0.00");
                if !p_str.is_empty() {
                    state.set_value(p_str, window, cx);
                }
                state
            });
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Focus => {
                    this.price_focused = true;
                }
                InputEvent::Blur => {
                    this.price_focused = false;
                    let text = input.read(cx).value().to_string();
                    if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val > 0.0 && val.is_finite() {
                            this.limit_price = Some(val);
                        }
                    }
                    cx.notify();
                }
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val > 0.0 && val.is_finite() {
                            this.limit_price = Some(val);
                            cx.notify();
                        }
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let text = input.read(cx).value().to_string();
                    if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val > 0.0 && val.is_finite() {
                            this.limit_price = Some(val);
                            cx.notify();
                        }
                    }
                }
            })
            .detach();
            self.price_input = Some(input);
        }

        if self.margin_input.is_none() {
            let m_str = format!("{:.2}", self.margin);
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("0.00");
                state.set_value(m_str, window, cx);
                state
            });
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Focus => {
                    this.margin_focused = true;
                }
                InputEvent::Blur => {
                    this.margin_focused = false;
                    let text = input.read(cx).value().to_string();
                    if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val >= 0.0 && val.is_finite() {
                            let mode = this.active_mode();
                            let cap = this.amount_cap(mode);
                            this.margin = val.min(cap);
                        }
                    }
                    cx.notify();
                }
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val >= 0.0 && val.is_finite() {
                            let mode = this.active_mode();
                            let cap = this.amount_cap(mode);
                            this.margin = val.min(cap);
                            cx.notify();
                        }
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let text = input.read(cx).value().to_string();
                    if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val >= 0.0 && val.is_finite() {
                            let mode = this.active_mode();
                            let cap = this.amount_cap(mode);
                            this.margin = val.min(cap);
                            cx.notify();
                        }
                    }
                }
            })
            .detach();
            self.margin_input = Some(input);
        }

        if self.size_input.is_none() {
            let mark = self.price();
            let exec_price = match self.order_type {
                OrderType::Limit => self.limit_price.or(mark).unwrap_or(1.0),
                OrderType::Market => mark.unwrap_or(1.0),
            };
            let notional = self.margin * self.leverage as f64;
            let qty = if exec_price > 0.0 {
                notional / exec_price
            } else {
                0.0
            };
            let s_str = Self::fmt_size(qty);
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("0.0000");
                state.set_value(s_str, window, cx);
                state
            });
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Focus => {
                    this.size_focused = true;
                }
                InputEvent::Blur => {
                    this.size_focused = false;
                    let text = input.read(cx).value().to_string();
                    if let Ok(qty) = text.trim().replace(',', "").parse::<f64>() {
                        if qty >= 0.0 && qty.is_finite() {
                            let exec_price = match this.order_type {
                                OrderType::Limit => {
                                    this.limit_price.or_else(|| this.price()).unwrap_or(1.0)
                                }
                                OrderType::Market => this.price().unwrap_or(1.0),
                            };
                            let lev = this.leverage.max(1) as f64;
                            let mode = this.active_mode();
                            let cap = this.amount_cap(mode);
                            let computed_margin = (qty * exec_price) / lev;
                            this.margin = computed_margin.min(cap);
                        }
                    }
                    cx.notify();
                }
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    if let Ok(qty) = text.trim().replace(',', "").parse::<f64>() {
                        if qty >= 0.0 && qty.is_finite() {
                            let exec_price = match this.order_type {
                                OrderType::Limit => {
                                    this.limit_price.or_else(|| this.price()).unwrap_or(1.0)
                                }
                                OrderType::Market => this.price().unwrap_or(1.0),
                            };
                            let lev = this.leverage.max(1) as f64;
                            let mode = this.active_mode();
                            let cap = this.amount_cap(mode);
                            let computed_margin = (qty * exec_price) / lev;
                            this.margin = computed_margin.min(cap);
                            cx.notify();
                        }
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let text = input.read(cx).value().to_string();
                    if let Ok(qty) = text.trim().replace(',', "").parse::<f64>() {
                        if qty >= 0.0 && qty.is_finite() {
                            let exec_price = match this.order_type {
                                OrderType::Limit => {
                                    this.limit_price.or_else(|| this.price()).unwrap_or(1.0)
                                }
                                OrderType::Market => this.price().unwrap_or(1.0),
                            };
                            let lev = this.leverage.max(1) as f64;
                            let mode = this.active_mode();
                            let cap = this.amount_cap(mode);
                            let computed_margin = (qty * exec_price) / lev;
                            this.margin = computed_margin.min(cap);
                        }
                    }
                    cx.notify();
                }
            })
            .detach();
            self.size_input = Some(input);
        }
    }

    pub fn execute_order(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.active_mode();

        // Enforce live trading prerequisites: configured API key
        if mode == TradingMode::Live && !api_management::has_credential(&self.exchange) {
            toast::validation(format!(
                "LIVE ORDER BLOCKED: No API key for {}. Add API credentials in Settings -> API Keys to enable live execution.",
                crate::data::products::exchange_display_name(&self.exchange)
            ))
            .error()
            .push(window, cx);
            cx.notify();
            return;
        }

        let Some(mark) = self.price() else {
            toast::validation("Awaiting live market price feed...")
                .warning()
                .push(window, cx);
            cx.notify();
            return;
        };

        // For limit orders: first read and sync latest value directly from price_input
        if self.order_type == OrderType::Limit {
            if let Some(ref price_inp) = self.price_input {
                let text = price_inp.read(cx).value().to_string();
                if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                    if val > 0.0 && val.is_finite() {
                        self.limit_price = Some(val);
                    }
                }
            }
        }

        let exec_price = match self.order_type {
            OrderType::Limit => {
                let Some(lp) = self.limit_price else {
                    toast::validation("Please specify a valid limit price for the limit order.")
                        .error()
                        .push(window, cx);
                    cx.notify();
                    return;
                };
                if lp <= 0.0 || !lp.is_finite() {
                    toast::validation("Limit price must be greater than 0.")
                        .error()
                        .push(window, cx);
                    cx.notify();
                    return;
                }
                lp
            }
            OrderType::Market => mark,
        };

        if exec_price <= 0.0 || !exec_price.is_finite() {
            toast::validation("Invalid order execution price.")
                .error()
                .push(window, cx);
            cx.notify();
            return;
        }

        let result = if self.market_type == DeskMarket::Spot && self.side == Side::Short {
            // Spot sells dispose of an existing holding; they are never naked
            // shorts. The quote amount is converted to base quantity at the
            // execution price (spot always settles at 1x).
            let quantity = self.margin / exec_price;
            TradeStore::global().lock().unwrap().execute_spot_sell(
                mode,
                self.symbol.clone(),
                self.order_type,
                exec_price,
                quantity,
            )
        } else {
            TradeStore::global().lock().unwrap().execute_order_typed(
                mode,
                self.market_type,
                self.symbol.clone(),
                self.side,
                self.order_type,
                exec_price,
                self.margin,
                self.leverage,
            )
        };

        match result {
            Ok(order) => {
                let side_str = if self.market_type == DeskMarket::Spot && self.side == Side::Short {
                    "SELL"
                } else {
                    match self.side {
                        Side::Long => "BUY / LONG",
                        Side::Short => "SELL / SHORT",
                    }
                };
                let type_str = match self.order_type {
                    OrderType::Limit => "LIMIT",
                    OrderType::Market => "MARKET",
                };
                let base = self.base_asset().to_string();
                let mode_prefix = if mode == TradingMode::Live {
                    let creds = api_management::get_credentials_for_exchange(&self.exchange);
                    let label = creds.first().map(|c| c.label.as_str()).unwrap_or("API Key");
                    let testnet_tag = if creds.first().map(|c| c.is_testnet).unwrap_or(false) {
                        " [TESTNET]"
                    } else {
                        ""
                    };
                    format!("LIVE{testnet_tag} ({label})")
                } else {
                    "PAPER".to_string()
                };
                toast::order(format!(
                    "{mode_prefix} [{}] {}: {type_str} {side_str} {} {base} @ ${} (Notional: ${:.2})",
                    self.market_type.product_label(&self.exchange, &self.symbol),
                    order.status,
                    Self::fmt_size(order.quantity),
                    Self::fmt_price(exec_price),
                    order.notional
                ))
                .success()
                .push(window, cx);
            }
            Err(err) => {
                let mode_str = if mode == TradingMode::Live {
                    "LIVE"
                } else {
                    "PAPER"
                };
                toast::order(format!(
                    "[{mode_str} · {}] {err}",
                    self.market_type.product_label(&self.exchange, &self.symbol)
                ))
                .error()
                .push(window, cx);
            }
        }
        cx.notify();
    }

    pub fn reset_balance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_live_mode {
            TradeStore::global().lock().unwrap().reset_live_positions();
            toast::system("Live trading desk reset: simulated live positions and orders cleared.")
                .success()
                .push(window, cx);
            self.refresh_live_balance(cx);
        } else {
            TradeStore::global().lock().unwrap().reset_paper();
            toast::system("Virtual paper balance reset to $100,000.00 USDT.")
                .success()
                .push(window, cx);
        }
        cx.notify();
    }
}

impl Render for ExecutionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mark = self.price();

        if self.order_type == OrderType::Limit && self.limit_price.is_none() {
            if let Some(ref price_inp) = self.price_input {
                let text = price_inp.read(cx).value().to_string();
                if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                    if val > 0.0 && val.is_finite() {
                        self.limit_price = Some(val);
                    }
                }
            }
            if self.limit_price.is_none() {
                self.limit_price = mark;
            }
        }

        let exec_price = match self.order_type {
            OrderType::Limit => self.limit_price.or(mark).unwrap_or(1.0),
            OrderType::Market => mark.unwrap_or(1.0),
        };
        let notional = self.margin * self.leverage as f64;
        let qty = if exec_price > 0.0 {
            notional / exec_price
        } else {
            0.0
        };
        let liq_price = mark.map(|p| self.calculate_liquidation(p));

        self.ensure_inputs(window, cx);

        // Keep inputs in sync with model state when not actively focused
        if let Some(ref price_inp) = self.price_input {
            if !self.price_focused {
                if self.order_type == OrderType::Limit {
                    let cur = price_inp.read(cx).value().to_string();
                    if let Ok(val) = cur.trim().replace('$', "").replace(',', "").parse::<f64>() {
                        if val > 0.0 && val.is_finite() {
                            self.limit_price = Some(val);
                        }
                    }
                }
                let target_price = match self.order_type {
                    OrderType::Limit => self.limit_price,
                    OrderType::Market => mark,
                };
                if let Some(p) = target_price {
                    let cur = price_inp.read(cx).value().to_string();
                    let diff = cur
                        .trim()
                        .replace('$', "")
                        .replace(',', "")
                        .parse::<f64>()
                        .map(|v| (v - p).abs() > 0.0001)
                        .unwrap_or(true);
                    if diff {
                        let formatted = Self::fmt_price(p);
                        price_inp.update(cx, |state, cx| {
                            state.set_value(formatted, window, cx);
                        });
                    }
                }
            }
        }

        if let Some(ref margin_inp) = self.margin_input {
            if !self.margin_focused {
                let cur = margin_inp.read(cx).value().to_string();
                let diff = cur
                    .trim()
                    .replace(',', "")
                    .parse::<f64>()
                    .map(|v| (v - self.margin).abs() > 0.01)
                    .unwrap_or(true);
                if diff {
                    let formatted = format!("{:.2}", self.margin);
                    margin_inp.update(cx, |state, cx| {
                        state.set_value(formatted, window, cx);
                    });
                }
            }
        }

        if let Some(ref size_inp) = self.size_input {
            if !self.size_focused {
                let cur = size_inp.read(cx).value().to_string();
                let diff = cur
                    .trim()
                    .replace(',', "")
                    .parse::<f64>()
                    .map(|v| (v - qty).abs() > 0.000001)
                    .unwrap_or(true);
                if diff {
                    let formatted = Self::fmt_size(qty);
                    size_inp.update(cx, |state, cx| {
                        state.set_value(formatted, window, cx);
                    });
                }
            }
        }

        let c = &cx.theme().colors;

        let has_api = api_management::has_credential(&self.exchange);
        let api_creds = api_management::get_credentials_for_exchange(&self.exchange);
        let cred_label = api_creds
            .first()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| "Direct API".to_string());

        let mode = self.active_mode();
        let (avail_balance, deployed_margin, total_unrealized_pnl, total_equity) = {
            let store = TradeStore::global().lock().unwrap();
            let bal = store.balance(mode);
            let dep = store.deployed_margin(mode);
            let upnl = store.total_unrealized_pnl(mode);
            let eq = store.total_equity(mode);
            (bal, dep, upnl, eq)
        };

        // Spot holdings drive whether the SELL button is actionable. This is the
        // ledger holding for the active mode, minus quantity reserved by open
        // spot sell orders.
        let (spot_holding_qty, spot_available_qty) = if self.market_type == DeskMarket::Spot {
            let store = TradeStore::global().lock().unwrap();
            (
                store.spot_holding_quantity(mode, &self.symbol),
                store.available_spot_quantity(mode, &self.symbol),
            )
        } else {
            (0.0, 0.0)
        };
        let can_sell_spot = spot_available_qty > 0.0;
        // A short side only makes sense while a spot holding remains; reset it
        // after the last unit is sold or when switching to a symbol with none.
        if self.market_type == DeskMarket::Spot && self.side == Side::Short && !can_sell_spot {
            self.side = Side::Long;
        }

        let liq_buffer_pct = match (mark, liq_price) {
            (Some(m), Some(l)) if m > 0.0 => ((m - l).abs() / m) * 100.0,
            _ => 0.0,
        };

        let base = self.base_asset().to_string();
        let quote = self.quote_asset().to_string();
        let mono_font = cx.theme().mono_font_family.clone();

        // In live mode the displayed balance is the real exchange balance. Until
        // the first successful CCXT response arrives, show a placeholder rather
        // than the simulated ledger value.
        let live_balance_ready = !self.is_live_mode || self.live_balance.is_some();
        let avail_header = if live_balance_ready {
            format!("${avail_balance:.2} {quote}")
        } else if self.live_balance_loading {
            format!("syncing {quote}")
        } else {
            format!("— {quote}")
        };
        let avail_compact = if live_balance_ready {
            format!("${avail_balance:.0}")
        } else {
            "—".to_string()
        };
        let avail_wide = if live_balance_ready {
            format!("${avail_balance:.1}")
        } else {
            "—".to_string()
        };
        let equity_compact = if live_balance_ready {
            format!("EQ ${total_equity:.0}")
        } else {
            "EQ —".to_string()
        };
        let equity_wide = if live_balance_ready {
            format!("EQ: ${total_equity:.1}")
        } else {
            "EQ: —".to_string()
        };

        // Responsive breakpoints based on pane dimensions
        let is_ultra_wide = self.width >= 700.0 && self.height < 450.0;
        let is_wide = !is_ultra_wide
            && ((self.width >= 420.0 && self.height >= 200.0)
                || (self.width >= 380.0 && self.height < 340.0));
        let is_narrow = self.width < 360.0;
        let is_very_narrow = self.width < 290.0;
        let is_compact_h = self.height < 380.0;
        let is_micro_h = self.height < 290.0;

        let credit_error = crate::data::credits::CreditStore::module_error("Trade");

        if let Some(ref ce) = credit_error {
            return v_flex()
                .size_full()
                .overflow_hidden()
                .bg(c.background)
                .child(
                    crate::components::ui::credit_alert::render_credits_exhausted_empty(
                        "Trading Desk",
                        Some(ce),
                        is_compact_h || is_narrow,
                        cx.theme(),
                    ),
                );
        }

        // The pane's product is the desk's product. When the venue cannot serve
        // it, say so instead of showing another product's market.
        let product_problem = self.product_unavailable().map(str::to_string);
        if let Some(reason) = product_problem {
            return v_flex()
                .size_full()
                .overflow_hidden()
                .bg(c.background)
                .items_center()
                .justify_center()
                .p_4()
                .child(
                    v_flex()
                        .items_center()
                        .gap_2()
                        .max_w(px(360.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.foreground)
                                .child("Product unavailable"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.foreground)
                                .child(self.venue_label()),
                        )
                        .child(div().text_xs().text_color(c.muted_foreground).child(reason)),
                );
        }

        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(c.background)
            // Top Tactical Control Bar
            .child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .items_center()
                    .justify_between()
                    .bg(c.table_head)
                    .border_b_1()
                    .border_color(c.border)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .flex_shrink_0()
                            // Live Price Beacon & Dynamic Ticker
                            .child(
                                h_flex()
                                    .gap(px(4.0))
                                    .items_center()
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(c.background)
                                    .border_1()
                                    .border_color(c.border.opacity(0.6))
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(if mark.is_some() { c.bullish } else { c.muted_foreground }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(c.muted_foreground)
                                            .child(self.symbol.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .font_family(mono_font.clone())
                                            .text_color(if self.price_direction > 0 {
                                                c.bullish
                                            } else if self.price_direction < 0 {
                                                c.bearish
                                            } else {
                                                c.foreground
                                            })
                                            .child(format!(
                                                "${}",
                                                mark.map(Self::fmt_price).unwrap_or_else(|| "—".into())
                                            )),
                                    ),
                                // The mark price is already coloured
                                // bullish/bearish, so the direction needs no
                                // glyph of its own.
                            ),
                    )
                    // Right Header Controls: Mode Switcher & API Badge
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .flex_shrink_0()
                            // Interactive Mode Pill Switcher (Click to toggle Live/Paper)
                            .child(
                                div()
                                    .id("desk-mode-toggle")
                                    .px_2()
                                    .py(px(2.0))
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(if self.is_live_mode {
                                        c.danger.opacity(0.8)
                                    } else {
                                        c.primary.opacity(0.8)
                                    })
                                    .bg(if self.is_live_mode {
                                        c.danger.opacity(0.18)
                                    } else {
                                        c.primary.opacity(0.15)
                                    })
                                    .text_color(if self.is_live_mode {
                                        c.danger
                                    } else {
                                        c.primary
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .hover(|s| s.opacity(0.85))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.is_live_mode = !this.is_live_mode;
                                            let mode = this.active_mode();
                                            TradeStore::global().lock().unwrap().active_mode = mode;
                                            if this.is_live_mode {
                                                let has_api = api_management::has_credential(&this.exchange);
                                                if has_api {
                                                    let creds = api_management::get_credentials_for_exchange(&this.exchange);
                                                    let label = creds.first().map(|c| c.label.as_str()).unwrap_or("API Key");
                                                    let testnet = creds.first().map(|c| c.is_testnet).unwrap_or(false);
                                                    let env = if testnet { " [TESTNET]" } else { "" };
                                                    toast::system(format!("Switched to LIVE API Execution Mode{env} (Account: {label})"))
                                                        .success()
                                                        .push(window, cx);
                                                } else {
                                                    toast::system(format!("Switched to LIVE Mode (WARNING: No API key for {}. Go to Settings -> API Keys)", crate::data::products::exchange_display_name(&this.exchange)))
                                                        .warning()
                                                        .push(window, cx);
                                                }
                                            } else {
                                                toast::system(
                                                    "Switched to VIRTUAL PAPER Simulation Mode (Risk-Free)",
                                                )
                                                .info()
                                                .push(window, cx);
                                            }
                                            if this.is_live_mode {
                                                this.refresh_live_balance(cx);
                                            }
                                            this.persist_live_mode(cx);
                                            cx.notify();
                                        }),
                                    )
                                    // One word per mode at every width: the pill
                                    // does not abbreviate PAPER.
                                    .child(if self.is_live_mode { "LIVE" } else { "PAPER" }),
                            )
                            .when(has_api && self.width >= 460.0, |this| {
                                this.child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(c.accent.opacity(0.2))
                                        .border_1()
                                        .border_color(c.accent.opacity(0.4))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c.primary)
                                        .child(format!("KEY: {cred_label}")),
                                )
                            }),
                    ),
            )
            // Main Body Station
            .child({
                let is_spot = self.market_type == DeskMarket::Spot;

                // 0. What is actually traded: the venue and the product the
                // pane's `Type` selected. Read-only on purpose — the product is
                // the pane's, so it cannot be changed from the desk, and the
                // desk cannot display a market the pane settings did not pick.
                let venue_label = self.venue_label();
                let market_row = v_flex()
                    .w_full()
                    .gap(px(2.0))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_1()
                            .items_center()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.muted_foreground)
                                    .child("VENUE"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.foreground)
                                    .child(venue_label),
                            ),
                    )
                    // A saved `Type` the venue no longer trades is replaced by
                    // the pane resolver; say so here instead of trading a
                    // different product silently. The layout keeps its value.
                    .when_some(self.market_fallback.clone(), |this, note| {
                        this.child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(c.warning)
                                .child(note),
                        )
                    });

                // 1. Order Execution Type Row (Exchange Segmented Control)
                let type_row = h_flex()
                    .w_full()
                    .p(px(2.0))
                    .bg(c.muted.opacity(0.28))
                    .border_1()
                    .border_color(c.border.opacity(0.5))
                    .gap(px(2.0))
                    .child(
                        div()
                            .id("tab-market")
                            .flex_1()
                            .py(if is_micro_h { px(1.5) } else { px(3.0) })
                            .items_center()
                            .justify_center()
                            .text_center()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .bg(if self.order_type == OrderType::Market {
                                c.background
                            } else {
                                hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_color(if self.order_type == OrderType::Market {
                                c.foreground
                            } else {
                                c.muted_foreground
                            })
                            .when(self.order_type == OrderType::Market, |s| {
                                s.shadow_xs().border_1().border_color(c.border)
                            })
                            .hover(|s| s.text_color(c.foreground))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.order_type = OrderType::Market;
                                    cx.notify();
                                }),
                            )
                            .child("MARKET"),
                    )
                    .child(
                        div()
                            .id("tab-limit")
                            .flex_1()
                            .py(if is_micro_h { px(1.5) } else { px(3.0) })
                            .items_center()
                            .justify_center()
                            .text_center()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .bg(if self.order_type == OrderType::Limit {
                                c.background
                            } else {
                                hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_color(if self.order_type == OrderType::Limit {
                                c.foreground
                            } else {
                                c.muted_foreground
                            })
                            .when(self.order_type == OrderType::Limit, |s| {
                                s.shadow_xs().border_1().border_color(c.border)
                            })
                            .hover(|s| s.text_color(c.foreground))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.order_type = OrderType::Limit;
                                    if let Some(ref price_inp) = this.price_input {
                                        let text = price_inp.read(cx).value().to_string();
                                        if let Ok(val) = text.trim().replace('$', "").replace(',', "").parse::<f64>() {
                                            if val > 0.0 && val.is_finite() {
                                                this.limit_price = Some(val);
                                            }
                                        }
                                    }
                                    if this.limit_price.is_none() {
                                        this.limit_price = this.price();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("LIMIT"),
                    );

                let lev_chips: Vec<u32> = if is_very_narrow {
                    vec![1, 5, 20, 100]
                } else if is_narrow {
                    vec![1, 5, 10, 50, 100]
                } else {
                    vec![1, 2, 5, 10, 20, 50, 100]
                };

                // 2. Leverage Multiplier Matrix with Risk Badging
                let leverage_el = v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(c.muted_foreground)
                                            .child("LEVERAGE"),
                                    )
                                    .when(!is_very_narrow, |this| {
                                        this.child(
                                            div()
                                                .px_1p5()
                                                .py(px(0.5))
                                                .rounded(px(2.0))
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .bg(if is_spot {
                                                    c.primary.opacity(0.18)
                                                } else if self.leverage <= 5 {
                                                    c.bullish.opacity(0.18)
                                                } else if self.leverage <= 20 {
                                                    c.warning.opacity(0.18)
                                                } else {
                                                    c.danger.opacity(0.18)
                                                })
                                                .text_color(if is_spot {
                                                    c.primary
                                                } else if self.leverage <= 5 {
                                                    c.bullish
                                                } else if self.leverage <= 20 {
                                                    c.warning
                                                } else {
                                                    c.danger
                                                })
                                                .child(if is_spot {
                                                    "SPOT"
                                                } else if self.leverage <= 5 {
                                                    "SAFE"
                                                } else if self.leverage <= 20 {
                                                    "TACTICAL"
                                                } else {
                                                    "HIGH RISK"
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .font_family(mono_font.clone())
                                    .text_color(c.primary)
                                    .child(format!("{}x", self.leverage)),
                            ),
                    )
                    .when(!is_spot, |this| {
                        this.child(
                            h_flex().flex_wrap().gap_1().children(
                                lev_chips.into_iter().map(|lev| {
                                    let active = self.leverage == lev;
                                    div()
                                        .id(ElementId::Name(format!("lev-{lev}").into()))
                                        .flex_1()
                                        .min_w(px(22.0))
                                        .items_center()
                                        .justify_center()
                                        .text_center()
                                        .py(if is_micro_h { px(1.5) } else { px(2.5) })
                                        .cursor_pointer()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(mono_font.clone())
                                        .border_1()
                                        .border_color(if active {
                                            c.primary
                                        } else {
                                            c.border
                                        })
                                        .bg(if active {
                                            c.primary
                                        } else {
                                            c.muted.opacity(0.35)
                                        })
                                        .text_color(if active {
                                            c.primary_foreground
                                        } else {
                                            c.muted_foreground
                                        })
                                        .hover(move |s| {
                                            // Keep the selected chip on its primary palette so
                                            // the foreground stays legible in dark themes.
                                            if active {
                                                s.bg(c.primary_hover)
                                                    .border_color(c.primary_hover)
                                                    .text_color(c.primary_foreground)
                                            } else {
                                                s.bg(c.muted.opacity(0.45))
                                                    .border_color(c.border)
                                                    .text_color(c.foreground)
                                            }
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.leverage = lev;
                                                this.size_focused = false;
                                                cx.notify();
                                            }),
                                        )
                                        .child(format!("{lev}x"))
                                }),
                            ),
                        )
                    })
                    .when(is_spot, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(c.muted_foreground)
                                .child("Spot settlement · 1x only (no leverage)"),
                        )
                    });

                let pct_chips: Vec<(f64, &str)> = if is_very_narrow {
                    vec![(0.25, "25%"), (0.50, "50%"), (1.00, "MAX")]
                } else {
                    vec![(0.10, "10%"), (0.25, "25%"), (0.50, "50%"), (0.75, "75%"), (1.00, "MAX")]
                };

                // Stepper options adapted to width
                let steppers: Vec<(f64, &str)> = if is_very_narrow {
                    vec![(-25.0, "-25"), (25.0, "+25")]
                } else if is_narrow {
                    vec![(-100.0, "-100"), (-25.0, "-25"), (25.0, "+25"), (100.0, "+100")]
                } else {
                    vec![(-100.0, "-$100"), (-25.0, "-$25"), (25.0, "+$25"), (100.0, "+$100"), (500.0, "+$500")]
                };

                let price_input_el = if self.order_type == OrderType::Limit {
                    if let Some(ref price_inp) = self.price_input {
                        Input::new(price_inp)
                            .small()
                            .prefix(
                                div()
                                    .text_xs()
                                    .text_color(c.muted_foreground)
                                    .font_weight(FontWeight::MEDIUM)
                                    .w(px(46.0))
                                    .mr_1()
                                    .child("Price"),
                            )
                            .suffix(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(c.muted_foreground)
                                            .child(quote.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("last-price-pill")
                                            .px_1()
                                            .py(px(0.5))
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .cursor_pointer()
                                            .bg(c.muted.opacity(0.5))
                                            .hover(|s| s.bg(c.accent.opacity(0.35)).text_color(c.primary))
                                            .text_color(c.foreground)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(p) = this.price() {
                                                        this.limit_price = Some(p);
                                                        this.price_focused = false;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                            .child("Last"),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }
                } else {
                    h_flex()
                        .w_full()
                        .h(px(24.0))
                        .items_center()
                        .justify_between()
                        .px_2()
                        .rounded(cx.theme().radius)
                        .bg(c.muted.opacity(0.12))
                        .border_1()
                        .border_color(c.border.opacity(0.35))
                        .child(
                            div()
                                .text_xs()
                                .text_color(c.muted_foreground)
                                .font_weight(FontWeight::MEDIUM)
                                .w(px(46.0))
                                .child("Price"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(c.muted_foreground.opacity(0.85))
                                .child(if let Some(m) = mark {
                                    format!("Market (~${})", Self::fmt_price(m))
                                } else {
                                    "Market (Best Execution)".to_string()
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c.muted_foreground)
                                .child(quote.clone()),
                        )
                        .into_any_element()
                };

                let size_input_el = if let Some(ref size_inp) = self.size_input {
                    Input::new(size_inp)
                        .small()
                        .prefix(
                            div()
                                .text_xs()
                                .text_color(c.muted_foreground)
                                .font_weight(FontWeight::MEDIUM)
                                .w(px(46.0))
                                .mr_1()
                                .child("Size"),
                        )
                        .suffix(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c.muted_foreground)
                                .child(base.clone()),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                };

                let margin_input_el = if let Some(ref margin_inp) = self.margin_input {
                    Input::new(margin_inp)
                        .small()
                        .prefix(
                            div()
                                .text_xs()
                                .text_color(c.muted_foreground)
                                .font_weight(FontWeight::MEDIUM)
                                .w(px(46.0))
                                .mr_1()
                                .child(if is_spot { "Amount" } else { "Margin" }),
                        )
                        .suffix(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c.muted_foreground)
                                .child(quote.clone()),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                };

                // 3. Custom Exchange Order Inputs Block (Price, Size, Margin, %, Steppers)
                let inputs_el = v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.muted_foreground)
                                    .child("ORDER CONFIG"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if self.is_live_mode { c.danger } else { c.muted_foreground })
                                    .font_weight(if self.is_live_mode { FontWeight::BOLD } else { FontWeight::NORMAL })
                                    .child(format!(
                                        "Avail: {avail_header} [{}]",
                                        if self.is_live_mode { "LIVE" } else { "PAPER" }
                                    )),
                            ),
                    )
                    .child(price_input_el)
                    .child(size_input_el)
                    .child(margin_input_el)
                    // Quick Cash Allocation Chips (%)
                    .child(
                        h_flex().gap_1().children(
                            pct_chips.into_iter().map(|(pct, label)| {
                                div()
                                    .id(ElementId::Name(format!("pct-{label}").into()))
                                    .flex_1()
                                    .min_w(px(22.0))
                                    .py(if is_micro_h { px(1.5) } else { px(2.5) })
                                    .items_center()
                                    .justify_center()
                                    .text_center()
                                    .cursor_pointer()
                                    .bg(c.muted.opacity(0.35))
                                    .border_1()
                                    .border_color(c.border)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c.muted_foreground)
                                    .hover(|s| s.bg(c.accent.opacity(0.35)).text_color(c.foreground))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.set_margin_percent(pct, cx);
                                        }),
                                    )
                                    .child(label)
                            }),
                        ),
                    )
                    // Tactile Stepper Adjustment Controls
                    .when(!is_micro_h, |this| {
                        this.child(
                            h_flex().gap_1().items_center().children(
                                steppers.into_iter().map(|(delta, label)| {
                                    div()
                                        .id(ElementId::Name(format!("step-{}", label.replace('$', "")).into()))
                                        .flex_1()
                                        .min_w(px(22.0))
                                        .py(if is_compact_h { px(1.5) } else { px(2.5) })
                                        .items_center()
                                        .justify_center()
                                        .text_center()
                                        .cursor_pointer()
                                        .bg(c.muted.opacity(0.3))
                                        .border_1()
                                        .border_color(c.border)
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(mono_font.clone())
                                        .text_color(c.foreground)
                                        .hover(|s| s.bg(c.muted.opacity(0.55)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.adjust_margin(delta, cx);
                                            }),
                                        )
                                        .child(label)
                                }),
                            ),
                        )
                    })
                    // Fixed Value Presets (only shown when tall pane to conserve space)
                    .when(self.height >= 520.0 && !is_wide && !is_ultra_wide, |this| {
                        this.child(
                            h_flex().flex_wrap().gap_1().children(
                                [50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0].into_iter().map(|m| {
                                    let active = (self.margin - m).abs() < 0.1;
                                    div()
                                        .id(ElementId::Name(format!("preset-{m:.0}").into()))
                                        .flex_1()
                                        .py_0p5()
                                        .items_center()
                                        .justify_center()
                                        .text_center()
                                        .cursor_pointer()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .font_family(mono_font.clone())
                                        .bg(if active {
                                            c.accent.opacity(0.35)
                                        } else {
                                            c.muted.opacity(0.3)
                                        })
                                        .text_color(if active {
                                            c.foreground
                                        } else {
                                            c.muted_foreground
                                        })
                                        .border_1()
                                        .border_color(if active {
                                            c.primary
                                        } else {
                                            c.border
                                        })
                                        .hover(move |s| {
                                            if active {
                                                s.bg(c.accent.opacity(0.5))
                                                    .text_color(c.foreground)
                                                    .border_color(c.primary)
                                            } else {
                                                s.bg(c.muted.opacity(0.55))
                                                    .text_color(c.foreground)
                                                    .border_color(c.border)
                                            }
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.margin = m;
                                                this.margin_focused = false;
                                                this.size_focused = false;
                                                cx.notify();
                                            }),
                                        )
                                        .child(format!("${m:.0}"))
                                }),
                            ),
                        )
                    });

                // 4. Terminal Risk HUD & Liquidation Proximity Gauge
                let risk_hud_el = v_flex()
                    .w_full()
                    .gap_1()
                    .p(if is_micro_h {
                        px(4.0)
                    } else if is_compact_h {
                        px(6.0)
                    } else {
                        px(8.0)
                    })
                    .rounded(px(5.0))
                    .bg(c.muted.opacity(0.2))
                    .border_1()
                    .border_color(c.border.opacity(0.5))
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .child(
                                div().text_color(c.muted_foreground).child(if is_very_narrow { "Notional:" } else { "Indicative Notional:" }),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .font_family(mono_font.clone())
                                    .text_color(c.foreground)
                                    .child(format!("${notional:.2}")),
                            ),
                    )
                    .when(!is_micro_h, |this| {
                        this.child(
                            h_flex()
                                .justify_between()
                                .text_xs()
                                .child(
                                    div().text_color(c.muted_foreground).child(if is_very_narrow { "Quantity:" } else { "Position Quantity:" }),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(mono_font.clone())
                                        .text_color(c.foreground)
                                        .child(format!("{} {base}", Self::fmt_size(qty))),
                                ),
                        )
                    })
                    .when(!is_spot, |this| {
                        this.child(
                            h_flex()
                                .justify_between()
                                .text_xs()
                                .child(
                                    div().text_color(c.muted_foreground).child(if is_very_narrow { "Liq Price:" } else { "Est. Liquidation Price:" }),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(mono_font.clone())
                                        .text_color(if self.leverage >= 50 {
                                            c.danger
                                        } else {
                                            c.warning
                                        })
                                        .child(format!(
                                            "${}",
                                            liq_price.map(Self::fmt_price).unwrap_or_else(|| "—".into())
                                        )),
                                ),
                        )
                        // Visual Liquidation Buffer Gauge Bar (Relative width to fit dynamic pane)
                        .child(
                            v_flex()
                                .gap(px(2.0))
                                .mt(px(2.0))
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .text_xs()
                                        .child(
                                            div()
                                                .text_color(c.muted_foreground)
                                                .child(if is_very_narrow { "Buffer:" } else { "Liquidation Buffer:" }),
                                        )
                                        .child(
                                            div()
                                                .font_weight(FontWeight::BOLD)
                                                .font_family(mono_font.clone())
                                                .text_color(if liq_buffer_pct > 20.0 {
                                                    c.bullish
                                                } else if liq_buffer_pct > 8.0 {
                                                    c.warning
                                                } else {
                                                    c.danger
                                                })
                                                .child(if is_very_narrow {
                                                    format!("{liq_buffer_pct:.1}%")
                                                } else {
                                                    format!("{liq_buffer_pct:.1}% buffer")
                                                }),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .h(px(4.0))
                                        .rounded(px(2.0))
                                        .bg(c.background)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .w(gpui::relative((liq_buffer_pct.min(100.0) / 100.0) as f32))
                                                .h_full()
                                                .bg(if liq_buffer_pct > 20.0 {
                                                    c.bullish
                                                } else if liq_buffer_pct > 8.0 {
                                                    c.warning
                                                } else {
                                                    c.danger
                                                }),
                                        ),
                                ),
                        )
                    })
                    .when(is_spot, |this| {
                        let reserved = (spot_holding_qty - spot_available_qty).max(0.0);
                        let holdings_label = match mark {
                            Some(price) if spot_holding_qty > 0.0 => format!(
                                "Spot holdings: {} {} (≈ ${:.2})",
                                Self::fmt_size(spot_holding_qty),
                                base,
                                spot_holding_qty * price
                            ),
                            _ if spot_holding_qty > 0.0 => format!(
                                "Spot holdings: {} {}",
                                Self::fmt_size(spot_holding_qty),
                                base
                            ),
                            _ => "Spot holdings: none".to_string(),
                        };
                        this.child(
                            div()
                                .text_xs()
                                .text_color(c.muted_foreground)
                                .child(if reserved > 0.0 {
                                    format!(
                                        "{holdings_label} · {} reserved",
                                        Self::fmt_size(reserved)
                                    )
                                } else {
                                    holdings_label
                                }),
                        )
                    });

                // 5. Tactical Execution Action Bar: ASK buys, BID sells.
                //
                // The two words are order actions, not price levels: ASK lifts
                // the offer (the existing `Side::Long` path, bullish), BID hits
                // the bid (the existing `Side::Short` path, bearish). The
                // mapping is the same for spot, margin, futures, paper and live,
                // and the hover text names it, because "bid"/"ask" can also be
                // read as quotes.
                let exec_h = px(if is_micro_h {
                    25.0
                } else if is_compact_h {
                    27.0
                } else {
                    29.0
                });
                // Spot markets can only sell an existing holding; derivatives can
                // always open either side. The guard stays on the sell (BID)
                // button, which is the side that disposes of a holding.
                let can_execute_sell = !is_spot || can_sell_spot;

                let ask = TRADE_ACTIONS[0];
                let bid = TRADE_ACTIONS[1];

                let ask_btn = h_flex()
                    .id(ask.id)
                    .flex_1()
                    .min_w_0()
                    .h(exec_h)
                    .items_center()
                    .justify_center()
                    .text_center()
                    .cursor_pointer()
                    .border_1()
                    .border_color(c.bullish.opacity(0.8))
                    .bg(c.bullish)
                    .text_color(Self::contrasting_text(c.bullish))
                    .shadow_sm()
                    .hover(|s| s.opacity(0.92))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(ask.hover).build(window, cx)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.side = ask.side;
                            this.execute_order(window, cx);
                        }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(gpui::relative(1.0))
                            .font_weight(FontWeight::BOLD)
                            .child(ask.label),
                    );

                let bid_btn = h_flex()
                    .id(bid.id)
                    .flex_1()
                    .min_w_0()
                    .h(exec_h)
                    .items_center()
                    .justify_center()
                    .text_center()
                    .border_1()
                    .border_color(if can_execute_sell {
                        c.bearish.opacity(0.8)
                    } else {
                        c.border
                    })
                    .bg(if can_execute_sell {
                        c.bearish
                    } else {
                        c.muted.opacity(0.3)
                    })
                    .text_color(if can_execute_sell {
                        Self::contrasting_text(c.bearish)
                    } else {
                        c.muted_foreground
                    })
                    .shadow_sm()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(bid.hover).build(window, cx)
                    })
                    .when(can_execute_sell, |this| {
                        this.cursor_pointer()
                            .hover(|s| s.opacity(0.92))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.side = bid.side;
                                    // Never default a spot sell above the
                                    // quantity actually held.
                                    if this.market_type == DeskMarket::Spot {
                                        let cap = this.max_order_amount(this.active_mode());
                                        if cap > 0.0 && this.margin > cap {
                                            this.margin = cap;
                                        }
                                    }
                                    this.execute_order(window, cx);
                                }),
                            )
                    })
                    .when(!can_execute_sell, |this| this.opacity(0.55))
                    .child(
                        div()
                            .text_xs()
                            .line_height(gpui::relative(1.0))
                            .font_weight(FontWeight::BOLD)
                            .child(bid.label),
                    );

                let execute_btn_el = h_flex()
                    .w_full()
                    .gap_1p5()
                    .child(ask_btn)
                    .child(bid_btn);

                v_flex()
                    .id("trade-desk-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(if is_micro_h || is_very_narrow {
                        px(4.0)
                    } else if is_compact_h || is_narrow {
                        px(6.0)
                    } else {
                        px(8.0)
                    })
                    .child(if is_ultra_wide {
                        h_flex()
                            .w_full()
                            .gap_2p5()
                            .items_start()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_2()
                                    .child(market_row)
                                    .child(type_row),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_2()
                                    .child(inputs_el)
                                    .child(leverage_el),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_2()
                                    .child(risk_hud_el)
                                    .child(execute_btn_el),
                            )
                            .into_any_element()
                    } else if is_wide {
                        h_flex()
                            .w_full()
                            .gap_2p5()
                            .items_start()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(if is_compact_h { px(4.0) } else { px(6.0) })
                                    .child(market_row)
                                    .child(type_row)
                                    .child(inputs_el)
                                    .child(leverage_el),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(if is_compact_h { px(4.0) } else { px(6.0) })
                                    .child(risk_hud_el)
                                    .child(execute_btn_el),
                            )
                            .into_any_element()
                    } else {
                        v_flex()
                            .w_full()
                            .gap(if is_micro_h || is_very_narrow {
                                px(4.0)
                            } else if is_compact_h || is_narrow {
                                px(6.0)
                            } else {
                                px(8.0)
                            })
                            .child(market_row)
                            .child(type_row)
                            .child(inputs_el)
                            .child(leverage_el)
                            .child(risk_hud_el)
                            .child(execute_btn_el)
                            .into_any_element()
                    })
            })
            // Interactive Terminal Footer Telemetry
            .child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .bg(c.table_head)
                    .border_t_1()
                    .border_color(c.border)
                    .justify_between()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .gap(if is_narrow { px(4.0) } else { px(8.0) })
                            .items_center()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .text_color(c.muted_foreground)
                                    .child(if is_very_narrow {
                                        avail_compact.clone()
                                    } else if is_narrow {
                                        format!("{} {}", if self.is_live_mode { "LIVE" } else { "CASH" }, avail_compact)
                                    } else {
                                        format!("{}: {}", if self.is_live_mode { "LIVE CASH" } else { "PAPER CASH" }, avail_wide)
                                    }),
                            )
                            .when(!is_narrow, |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .font_family(mono_font.clone())
                                        .text_color(if total_unrealized_pnl >= 0.0 {
                                            c.bullish
                                        } else {
                                            c.bearish
                                        })
                                        .child(format!(
                                            "PNL: {}${:.1}",
                                            if total_unrealized_pnl >= 0.0 { "+" } else { "" },
                                            total_unrealized_pnl
                                        )),
                                )
                            })
                            .when(self.width >= 420.0, |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .font_family(mono_font.clone())
                                        .text_color(c.muted_foreground)
                                        .child(format!("MRG: ${:.1}", deployed_margin)),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .font_family(mono_font)
                                    .text_color(c.foreground)
                                    .child(if is_very_narrow || is_narrow {
                                        equity_compact
                                    } else {
                                        equity_wide
                                    }),
                            ),
                    )
                    .child(
                        Button::new("reset-desk-btn")
                            .xsmall()
                            .ghost()
                            .rounded(px(0.0))
                            .label(if is_narrow {
                                "Reset"
                            } else if self.is_live_mode {
                                "Reset Live"
                            } else {
                                "Reset Paper"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_balance(window, cx);
                            })),
                    ),
            )
    }
}

impl Panel for ExecutionPanel {
    fn panel_name(&self) -> &'static str {
        "ExecutionPanel"
    }
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(self.title.clone())
    }
    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        None
    }
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn dump(&self, _: &App) -> PanelState {
        PanelState {
            panel_name: "ExecutionPanel".into(),
            children: vec![],
            info: PanelInfo::Panel(serde_json::json!({
                "title": self.title,
                "exchange": self.exchange,
                "symbol": self.symbol,
                "live_mode": self.is_live_mode,
                "market_type": self.market_type.as_str()
            })),
        }
    }
}

impl EventEmitter<PanelEvent> for ExecutionPanel {}
impl Focusable for ExecutionPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{Side, TRADE_ACTIONS};

    /// Source of this file, compiled in so the checks below need no filesystem.
    const DESK_SOURCE: &str = include_str!("execution_panel.rs");

    /// The slice of the source between two markers.
    fn source_region(start: &str, end: &str) -> &'static str {
        let from = DESK_SOURCE
            .find(start)
            .unwrap_or_else(|| panic!("{start} is missing from the trade desk"));
        let rest = &DESK_SOURCE[from..];
        let to = rest
            .find(end)
            .unwrap_or_else(|| panic!("{end} is missing from the trade desk"));
        &rest[..to]
    }

    /// Whether `ch` is an icon/emoji glyph rather than text.
    ///
    /// Covers every block the trade desk used to carry a symbol from: arrows,
    /// geometric shapes (black up/down triangles, circles, diamonds), technical
    /// and dingbat symbols (lightning, warning), pictographs and emoji (shield,
    /// lock), box drawing, and the Greek delta that venue labels used as a
    /// glyph. Typographic punctuation (middle dot, em dash) is text, not an
    /// icon, and stays allowed.
    fn is_icon_glyph(ch: char) -> bool {
        matches!(
            ch as u32,
            0x0394 // Greek capital delta, used as a symbol
                | 0x2190..=0x21FF // arrows
                | 0x2300..=0x23FF // technical symbols
                | 0x2500..=0x257F // box drawing
                | 0x2580..=0x259F // block elements
                | 0x25A0..=0x25FF // geometric shapes: triangles, circles, diamonds
                | 0x2600..=0x27BF // misc symbols and dingbats: lightning, warning
                | 0x2B00..=0x2BFF // misc symbols and arrows
                | 0x200D // zero-width joiner, emoji sequences only
                | 0xFE0F // emoji variation selector
                // emoji, pictographs and regional-indicator flag glyphs
                | 0x1F000..=0x1FAFF
        )
    }

    /// Requirement: the trade desk carries no icon or emoji at all — not in its
    /// labels, not in its toasts, not in its comments. A grep-style check over
    /// the compiled source, the same way the pane chrome is checked.
    #[test]
    fn trade_desk_has_no_icon_or_emoji() {
        for (index, line) in DESK_SOURCE.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_icon_glyph(ch),
                    "line {}: the trade desk still carries the glyph {}",
                    index + 1,
                    ch.escape_unicode()
                );
            }
        }
        // The desk renders no svg/icon element either.
        let icon_constructor = concat!("Icon", "::");
        assert!(
            !DESK_SOURCE.contains(icon_constructor),
            "the trade desk must not render an Icon"
        );
        assert!(
            !DESK_SOURCE.contains(concat!("icons", "/")),
            "the trade desk must not reference an icon path"
        );
    }

    /// Requirement: the two action buttons are `ASK` (buy) and `BID` (sell), in
    /// that left-to-right order, and the mapping is a constant of the desk —
    /// not a function of the product, the mode or the pane width.
    #[test]
    fn action_bar_is_bid_and_ask_for_every_trade_type() {
        let [ask, bid] = TRADE_ACTIONS;
        assert_eq!(ask.label, "ASK");
        assert_eq!(bid.label, "BID");
        assert_eq!(ask.hover, "Buy at ask");
        assert_eq!(bid.hover, "Sell at bid");
        // ASK is the buy action, BID is the sell action, for every product.
        assert_eq!(ask.side, Side::Long, "ASK buys at the offer");
        assert_eq!(bid.side, Side::Short, "BID sells into the bid");
        assert_ne!(ask.id, bid.id);

        // The render reads the table, so no product or width condition can
        // relabel either button: no `BUY`/`SELL`/`LONG`/`SHORT` label strings
        // and no width-dependent label variables survive in the action bar.
        let bar = source_region("let ask = TRADE_ACTIONS[0];", "let execute_btn_el");
        assert!(bar.contains(".child(ask.label)"), "ASK renders its label");
        assert!(bar.contains(".child(bid.label)"), "BID renders its label");
        assert!(bar.contains("this.side = ask.side"), "ASK submits its side");
        assert!(bar.contains("this.side = bid.side"), "BID submits its side");
        assert!(
            bar.find("let ask_btn").unwrap() < bar.find("let bid_btn").unwrap(),
            "ASK stays on the left, BID on the right"
        );
        // Built from parts so this assertion cannot find its own literal.
        for retired in [
            concat!("long", "_label"),
            concat!("short", "_label"),
            concat!("mode", "_icon"),
        ] {
            assert!(
                !DESK_SOURCE.contains(retired),
                "{retired} was a width/product-dependent label"
            );
        }
        for glyph_label in ["BUY / LONG", "SELL / SHORT", "BUY", "SELL"] {
            assert!(
                !bar.contains(glyph_label),
                "the action bar must not label a button {glyph_label}"
            );
        }
    }

    /// Requirement: the spot-can-only-sell-a-holding guard, the live/paper
    /// checks and the disabled state stay on the action buttons — only the
    /// wording changed.
    #[test]
    fn action_bar_keeps_its_guards() {
        let bar = source_region("let ask = TRADE_ACTIONS[0];", "let execute_btn_el");
        // The sell (BID) button stays disabled without a holding to dispose of.
        let bid = source_region("let bid_btn = h_flex()", "let execute_btn_el");
        assert!(
            bid.contains("can_execute_sell"),
            "BID keeps the spot-holding guard"
        );
        assert!(
            bid.contains(".when(!can_execute_sell, |this| this.opacity(0.55))"),
            "BID keeps its disabled state"
        );
        // Both buttons submit through the unchanged order path.
        assert_eq!(
            bar.matches("this.execute_order(window, cx);").count(),
            2,
            "both actions go through execute_order"
        );
        assert!(
            bar.contains("this.max_order_amount(this.active_mode())"),
            "a spot sell is still capped by the holding"
        );
        // The live/paper key check still runs before any order is placed.
        let execution = source_region("pub fn execute_order", "pub fn reset_balance");
        assert!(
            execution.contains("api_management::has_credential(&self.exchange)"),
            "the live-mode API-key check is unchanged"
        );
        assert!(execution.contains("mode == TradingMode::Live"));
    }

    /// Requirement: both buttons are rendered in every layout branch, so no
    /// pane shape drops one of them.
    #[test]
    fn both_actions_are_always_rendered() {
        let layouts = source_region("let execute_btn_el", "// Interactive Terminal Footer");
        assert_eq!(
            layouts.matches(".child(execute_btn_el)").count(),
            3,
            "ultra-wide, wide and stacked layouts each render the action bar"
        );
        let bar = source_region(
            "let execute_btn_el",
            "v_flex()\n                    .id(\"trade-desk-body\")",
        );
        assert!(bar.contains(".child(ask_btn)"));
        assert!(bar.contains(".child(bid_btn)"));
    }

    #[test]
    fn test_liquidation_calculation_long_and_short() {
        let entry = 50_000.0;
        let lev = 10;

        // Long liquidation: entry * (1 - 1/lev + 0.005) = 50,000 * (1 - 0.1 + 0.005) = 50,000 * 0.905 = 45,250
        let long_liq = entry * (1.0 - (1.0 / lev as f64) + 0.005);
        assert!((long_liq - 45_250.0).abs() < 1e-4);

        // Short liquidation: entry * (1 + 1/lev - 0.005) = 50,000 * (1 + 0.1 - 0.005) = 50,000 * 1.095 = 54,750
        let short_liq = entry * (1.0 + (1.0 / lev as f64) - 0.005);
        assert!((short_liq - 54_750.0).abs() < 1e-4);
    }

    #[test]
    fn test_order_and_position_math() {
        let margin = 500.0;
        let leverage = 20;
        let mark_price = 2_500.0; // e.g. ETH

        let notional = margin * leverage as f64; // 10,000
        assert_eq!(notional, 10_000.0);

        let quantity = notional / mark_price; // 4.0 ETH
        assert_eq!(quantity, 4.0);

        // Long position PnL when price moves to 2,600 (+100 per ETH)
        let new_price = 2_600.0;
        let pnl = (new_price - mark_price) * quantity;
        assert_eq!(pnl, 400.0);
        let roe = (pnl / margin) * 100.0; // 400 / 500 = 80%
        assert_eq!(roe, 80.0);
    }
}
