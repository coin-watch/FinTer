use crate::components::ui::pane_grid::renderer::PaneGridRenderer;
use crate::data::models::SettingsData;
use crate::data::pane_tree::PaneNode;
use gpui::*;
use gpui_component::ActiveTheme;

pub struct GlobalHomeView {
    pub view: gpui::WeakEntity<HomePage>,
}
impl gpui::Global for GlobalHomeView {}

pub enum HomePageEvent {
    LayoutModified,
}

pub struct HomePage {
    pub pane_grid: Entity<PaneGridRenderer>,
    _grid_subscription: Subscription,
}

impl HomePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<crate::components::ui::pane_grid::renderer::PendingGridEvents>() {
            cx.set_global(crate::components::ui::pane_grid::renderer::PendingGridEvents::default());
        }

        let pane_grid = cx.new(|_cx| PaneGridRenderer::new());
        let subscription = cx.subscribe(
            &pane_grid,
            |this: &mut HomePage,
             _,
             event: &crate::components::ui::pane_grid::renderer::PaneGridEvent,
             cx| {
                this.handle_grid_event(event, cx);
            },
        );

        Self {
            pane_grid,
            _grid_subscription: subscription,
        }
    }

    pub fn request_module_load(
        &mut self,
        module_json: serde_json::Value,
        module_id: String,
        cx: &mut Context<Self>,
    ) {
        // Stamp the dashboard identity onto the grid so Agent panes created
        // inside it can default their `ui` directives to this dashboard.
        if !module_id.trim().is_empty() {
            self.pane_grid.update(cx, |grid, _| {
                grid.dashboard_id = Some(module_id.clone());
            });
        }
        if let Ok(mut tree) = serde_json::from_value::<PaneNode>(module_json.clone()) {
            // Migrate removed Depth panes to an empty placeholder pane.
            fn migrate_depth(node: &mut PaneNode) {
                match node {
                    PaneNode::Pane { data, .. } => {
                        if data
                            .module_type
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case("depth"))
                        {
                            data.module_type = Some("empty".into());
                        }
                    }
                    PaneNode::Split { a, b, .. } => {
                        migrate_depth(a);
                        migrate_depth(b);
                    }
                }
            }
            migrate_depth(&mut tree);
            tracing::info!("Successfully parsed PaneNode tree!");
            self.pane_grid.update(cx, |grid, cx| {
                grid.set_tree(tree, cx);
            });
            // Grid events are subscribed once in `new` and retained for this page's lifetime.
        } else {
            tracing::warn!("Failed to parse module JSON into PaneNode tree.");
        }
    }

    fn handle_grid_event(
        &mut self,
        event: &crate::components::ui::pane_grid::renderer::PaneGridEvent,
        cx: &mut Context<Self>,
    ) {
        use crate::components::ui::pane_grid::renderer::PaneGridEvent;

        let mut modified = false;
        self.pane_grid.update(cx, |grid, cx| {
            if let Some(mut tree) = grid.tree.clone() {
                match event {
                    PaneGridEvent::SwapPanes { id_a, id_b } => {
                        grid.dragged_pane.borrow_mut().take();
                        if id_a != id_b && tree.swap_panes(id_a, id_b) {
                            grid.set_tree(tree, cx);
                            modified = true;
                        }
                    }
                    PaneGridEvent::DropSplit {
                        target_pane_id,
                        dragged_pane_id,
                        region,
                    } => {
                        grid.dragged_pane.borrow_mut().take();
                        println!(
                            "DropSplit: target={}, dragged={}, region={}",
                            target_pane_id, dragged_pane_id, region
                        );
                        if target_pane_id != dragged_pane_id {
                            let mut dragged_node_opt = None;
                            tree.modify_node(dragged_pane_id, &mut |node| {
                                dragged_node_opt = Some(node.clone());
                            });

                            if let Some(PaneNode::Pane {
                                data: dragged_data, ..
                            }) = dragged_node_opt
                            {
                                if let Some(new_tree) = tree.clone().remove_node(dragged_pane_id) {
                                    let mut updated_tree = new_tree;
                                    updated_tree.modify_node(target_pane_id, &mut |node| {
                                        if let PaneNode::Pane { id, data } = node.clone() {
                                            let target_leaf = PaneNode::Pane {
                                                id: id.clone(),
                                                data: data.clone(),
                                            };
                                            let dragged_leaf = PaneNode::Pane {
                                                id: dragged_pane_id.clone(),
                                                data: dragged_data.clone(),
                                            };

                                            let (axis, a, b) = match region.as_str() {
                                                "top" => (
                                                    crate::data::pane_tree::Axis::Horizontal,
                                                    dragged_leaf,
                                                    target_leaf,
                                                ),
                                                "bottom" => (
                                                    crate::data::pane_tree::Axis::Horizontal,
                                                    target_leaf,
                                                    dragged_leaf,
                                                ),
                                                "left" => (
                                                    crate::data::pane_tree::Axis::Vertical,
                                                    dragged_leaf,
                                                    target_leaf,
                                                ),
                                                "right" => (
                                                    crate::data::pane_tree::Axis::Vertical,
                                                    target_leaf,
                                                    dragged_leaf,
                                                ),
                                                _ => (
                                                    crate::data::pane_tree::Axis::Horizontal,
                                                    target_leaf,
                                                    dragged_leaf,
                                                ),
                                            };

                                            *node = PaneNode::Split {
                                                id: PaneNode::generate_id(),
                                                axis,
                                                ratio: 0.5,
                                                a: Box::new(a),
                                                b: Box::new(b),
                                            };
                                        }
                                    });
                                    grid.set_tree(updated_tree, cx);
                                    modified = true;
                                }
                            }
                        }
                    }
                    PaneGridEvent::SetActivePane { pane_id } => {
                        grid.active_pane_id = Some(pane_id.clone());
                        cx.notify();
                    }
                    PaneGridEvent::SetModuleType {
                        pane_id,
                        module_type,
                    } => {
                        tree.modify_node(pane_id, &mut |node| {
                            if let PaneNode::Pane { data, .. } = node {
                                data.module_type = Some(module_type.clone());
                            }
                        });
                        grid.set_tree(tree, cx);
                        modified = true;
                    }
                    PaneGridEvent::UpdateModuleConfig { pane_id, config } => {
                        tree.modify_node(pane_id, &mut |node| {
                            if let PaneNode::Pane { data, .. } = node {
                                if let (Some(current), Some(update)) =
                                    (data.config.as_object_mut(), config.as_object())
                                {
                                    // A source change is more than one key: a feed
                                    // publishes its own venue, product, symbols and
                                    // intervals, so the rest of the config is reconciled
                                    // through the same rule the popup previews. Every
                                    // writer funnels through here — the popup, the Agent,
                                    // a preset — so the invariant cannot be skirted, and a
                                    // merge that does not name a source is left alone.
                                    // Only a merge that *names* a source can change it: the
                                    // `exchange` section writes the venue alone, and
                                    // reading that as a source change would drag a feed
                                    // pane back to ccxt.
                                    let named = update
                                        .get(crate::data::source_catalog::SOURCE_KEY)
                                        .and_then(|value| value.as_str())
                                        .and_then(crate::data::source_catalog::MarketSourceId::parse);
                                    let before =
                                        crate::data::source_catalog::MarketSourceId::from_pane_config(current);
                                    current.extend(update.clone());
                                    if let Some(after) = named
                                        && before.as_ref() != Some(&after)
                                        && let Some(module) =
                                            crate::data::products::ModuleKind::from_pane_type(
                                                data.module_type.as_deref().unwrap_or_default(),
                                            )
                                    {
                                        let change = crate::data::pane_config::reconcile_source(
                                            current, &after, module,
                                        );
                                        current.extend(change.config);
                                    }
                                    // The popup only offers sources the catalog resolves, but
                                    // a feed can vanish between the render and the click. Drop
                                    // such a `source` here rather than saving it: a pane that
                                    // names a feed nothing declares would have no data and no
                                    // way back. `exchange` still names its venue.
                                    if let Some(reason) =
                                        crate::data::pane_config::retain_valid_source(current)
                                    {
                                        tracing::warn!(
                                            "pane {pane_id}: {reason} The pane keeps its venue."
                                        );
                                    }
                                } else {
                                    data.config = config.clone();
                                }
                            }
                        });
                        grid.set_tree(tree, cx);
                        modified = true;
                    }
                    PaneGridEvent::SplitPane { pane_id, axis } => {
                        tree.modify_node(pane_id, &mut |node| {
                            if let PaneNode::Pane { id, data } = node.clone() {
                                let new_a = PaneNode::Pane {
                                    id: id.clone(),
                                    data: data.clone(),
                                };
                                let new_b = PaneNode::Pane {
                                    id: PaneNode::generate_id(),
                                    data: crate::data::pane_tree::ModuleData::default(),
                                };
                                *node = PaneNode::Split {
                                    id: PaneNode::generate_id(),
                                    axis: axis.clone(),
                                    ratio: 0.5,
                                    a: Box::new(new_a),
                                    b: Box::new(new_b),
                                };
                            }
                        });
                        grid.set_tree(tree, cx);
                        modified = true;
                    }
                    PaneGridEvent::ClosePane { pane_id } => {
                        if let Some(new_tree) = tree.remove_node(pane_id) {
                            grid.set_tree(new_tree, cx);
                            modified = true;
                        }
                    }
                    PaneGridEvent::ResizeSplit { split_id, ratio } => {
                        tree.modify_node(split_id, &mut |node| {
                            if let PaneNode::Split { ratio: r, .. } = node {
                                *r = *ratio;
                            }
                        });
                        grid.set_tree(tree.clone(), cx);
                        modified = false; // don't save to DB on every tick!
                    }
                    PaneGridEvent::ToggleMaximize { pane_id } => { grid.maximized_pane = if grid.maximized_pane.as_ref() == Some(pane_id) { None } else { Some(pane_id.clone()) }; cx.notify(); }, PaneGridEvent::SplitMatrix { pane_id, rows, cols } => {
                        tree.split_matrix(pane_id, *rows, *cols);
                        grid.set_tree(tree, cx);
                        modified = true;
                    }
                    PaneGridEvent::EndResize => {
                        modified = true; // save to DB when user drops the divider
                    }
                }
            }
        });

        if modified {
            cx.emit(HomePageEvent::LayoutModified);
        }
    }

    pub fn handle_pane_event(
        &mut self,
        event: &crate::components::ui::pane_grid::renderer::PaneGridEvent,
        cx: &mut Context<Self>,
    ) {
        self.handle_grid_event(event, cx);
    }

    /// Applies one Agent-issued pane-grid command and reports the outcome.
    ///
    /// This is the single entry point the cross-window registry uses. It routes
    /// through the same `set_tree` path as the mouse-driven controls, then emits
    /// [`HomePageEvent::LayoutModified`] so the change is persisted exactly like
    /// a user edit.
    pub fn apply_ui_action(
        &mut self,
        action: &crate::data::pane_control::UiAction,
        caller_pane: Option<&str>,
        cx: &mut Context<Self>,
    ) -> crate::data::pane_control::UiActionResult {
        let mut result = crate::data::pane_control::UiActionResult::failure(
            action.action_name(),
            "The pane grid was unavailable.",
        );
        self.pane_grid.update(cx, |grid, cx| {
            result = crate::components::ui::pane_control::apply_action_to_grid(
                grid,
                action,
                caller_pane,
                cx,
            );
        });
        if result.ok {
            cx.emit(HomePageEvent::LayoutModified);
        }
        result
    }

    /// Push one market configuration to every matching pane in this dashboard.
    ///
    /// Used by the Agent's `set_market` directive. Returns the number of panes
    /// whose config actually changed; `LayoutModified` is emitted so the edit is
    /// persisted exactly like a mouse-driven change.
    pub fn apply_market_broadcast(
        &mut self,
        exchange: Option<&str>,
        symbol: Option<&str>,
        timeframe: Option<&str>,
        scope: &str,
        cx: &mut Context<Self>,
    ) -> usize {
        let mut updated = 0usize;
        let scope = scope.trim().to_ascii_lowercase();
        self.pane_grid.update(cx, |grid, cx| {
            let Some(mut tree) = grid.tree.clone() else {
                return;
            };
            tree.for_each_pane_mut(&mut |data| {
                let kind = data
                    .module_type
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let matches = match scope.as_str() {
                    "" | "all" => matches!(
                        kind.as_str(),
                        "chart"
                            | "ticker"
                            | "orderbook"
                            | "trades"
                            | "tape"
                            | "watchlist"
                            | "execution"
                    ),
                    "charts" | "chart" => kind == "chart",
                    "tickers" | "ticker" => kind == "ticker",
                    "orderbooks" | "orderbook" | "books" => kind == "orderbook",
                    "trades" | "tape" => kind == "trades" || kind == "tape",
                    "watchlist" => kind == "watchlist",
                    "execution" => kind == "execution",
                    _ => false,
                };
                if !matches {
                    return;
                }
                if data.config.is_null() {
                    data.config = serde_json::json!({});
                }
                let Some(config) = data.config.as_object_mut() else {
                    return;
                };
                let mut changed = false;
                if let Some(exchange) = exchange {
                    config.insert("exchange".into(), serde_json::json!(exchange));
                    changed = true;
                }
                if let Some(symbol) = symbol {
                    config.insert("symbol".into(), serde_json::json!(symbol));
                    changed = true;
                }
                if kind == "chart" {
                    if let Some(timeframe) = timeframe {
                        config.insert("timeframe".into(), serde_json::json!(timeframe));
                        config.insert("interval".into(), serde_json::json!(timeframe));
                        changed = true;
                    }
                }
                if changed {
                    updated += 1;
                }
            });
            if updated > 0 {
                grid.set_tree(tree, cx);
            }
        });
        if updated > 0 {
            cx.emit(HomePageEvent::LayoutModified);
        }
        updated
    }

    pub fn apply_settings(&mut self, settings: SettingsData, cx: &mut Context<Self>) {
        let timezone = settings.timezone.unwrap_or_else(|| "UTC".into());
        let sound_alerts = settings.alert_sound_enabled.unwrap_or(true);
        crate::data::terminal_audio::TerminalAudio::set_global_enabled(sound_alerts);
        self.pane_grid.update(cx, |grid, cx| {
            grid.timezone = timezone.clone();
            grid.sound_alerts_enabled = sound_alerts;
            for state in grid.chart_views.borrow().values() {
                let timezone = timezone.clone();
                state
                    .entity
                    .update(cx, |chart, _| chart.set_timezone(timezone));
            }
            for state in grid.newsfeed_views.borrow().values() {
                let timezone = timezone.clone();
                state
                    .entity
                    .update(cx, |panel, _| panel.set_timezone(timezone));
            }
            for state in grid.clock_views.borrow().values() {
                let timezone = timezone.clone();
                state
                    .entity
                    .update(cx, |panel, _| panel.set_timezone(timezone));
            }
            for state in grid.tape_views.borrow().values() {
                state
                    .entity
                    .update(cx, |tape, _| tape.set_global_sound_enabled(sound_alerts));
            }
            cx.notify();
        });
    }
}

impl Render for HomePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Pane controls use GlobalHomeView for legacy callbacks. Refresh it at
        // the event boundary so the window/tab under the cursor owns the edit,
        // rather than whichever dashboard happened to render last.
        let current_home = cx.weak_entity();
        div()
            .id("home-dashboard-workspace")
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().colors.background)
            .on_mouse_down(gpui::MouseButton::Left, move |_event, _window, cx| {
                cx.set_global(GlobalHomeView {
                    view: current_home.clone(),
                });
            })
            .child(self.pane_grid.clone())
    }
}

impl gpui::EventEmitter<HomePageEvent> for HomePage {}
