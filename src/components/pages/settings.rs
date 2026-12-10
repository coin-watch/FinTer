use crate::components::pages::api_management_view::ApiManagementView;
use crate::data::models::SettingsData;
use crate::data::theme;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::Sizable;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollableElement;
use gpui_component::{
    ActiveTheme, Icon, IconName, h_flex,
    setting::{
        NumberFieldOptions, RenderOptions, SettingField, SettingGroup, SettingItem, SettingPage,
        Settings,
    },
    v_flex,
};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::data::normalize::PayloadFormat;

type OnChangeFn = Option<Arc<dyn Fn(&mut App) + Send + Sync>>;

/// Delay applied before cloud settings changes are pushed to the backend so
/// that rapid edits (e.g. typing a server URL) collapse into a single sync.
const CLOUD_SYNC_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(350);

/// Shared debounce state for automatic cloud settings sync.
#[derive(Default)]
struct CloudSyncState {
    generation: u64,
}

/// Local editor state for the AI provider card on the AI Agent settings page.
#[derive(Default)]
struct AgentProviderState {
    editing: bool,
    delete_confirm: bool,
    /// `(is_error, message)` shown above the connected-provider card.
    feedback: Option<(bool, String)>,
}

/// Commits draft values into the committed settings and schedules a debounced
/// save. Cloud-synced pages use this instead of an explicit Save button.
#[derive(Clone)]
struct CloudSync {
    draft: Entity<AppSettings>,
    committed: Entity<AppSettings>,
    state: Entity<CloudSyncState>,
    on_change: OnChangeFn,
}

impl CloudSync {
    fn commit(&self, cx: &mut App) {
        let values = self.draft.read(cx).clone();
        self.committed.update(cx, |committed, _| {
            committed.apply_cloud_fields(&values);
        });

        // Only the last change in a burst is allowed to reach the backend.
        let generation = self.state.update(cx, |state, _| {
            state.generation = state.generation.wrapping_add(1);
            state.generation
        });

        let state = self.state.clone();
        let on_change = self.on_change.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(CLOUD_SYNC_DEBOUNCE).await;
            let is_latest = cx
                .read_entity(&state, |state, _| state.generation == generation)
                .unwrap_or(false);
            if !is_latest {
                return;
            }
            let _ = cx.update(|cx| {
                if let Some(callback) = &on_change {
                    callback(cx);
                }
            });
        })
        .detach();
    }
}

fn finter_timezones() -> Vec<(SharedString, SharedString)> {
    [
        ("UTC", "UTC"),
        ("GMT", "GMT"),
        ("America/New_York", "New York, United States"),
        ("America/Chicago", "Chicago, United States"),
        ("America/Denver", "Denver, United States"),
        ("America/Los_Angeles", "Los Angeles, United States"),
        ("America/Toronto", "Toronto, Canada"),
        ("America/Vancouver", "Vancouver, Canada"),
        ("America/Sao_Paulo", "São Paulo, Brazil"),
        ("America/Mexico_City", "Mexico City, Mexico"),
        ("America/Buenos_Aires", "Buenos Aires, Argentina"),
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
        ("Australia/Sydney", "Sydney, Australia"),
        ("Australia/Melbourne", "Melbourne, Australia"),
        ("Australia/Perth", "Perth, Australia"),
        ("Australia/Brisbane", "Brisbane, Australia"),
        ("Australia/Adelaide", "Adelaide, Australia"),
        ("Pacific/Auckland", "Auckland, New Zealand"),
        ("Pacific/Fiji", "Fiji"),
        ("Pacific/Honolulu", "Honolulu, United States"),
        ("Africa/Cairo", "Cairo, Egypt"),
        ("Africa/Johannesburg", "Johannesburg, South Africa"),
        ("Africa/Lagos", "Lagos, Nigeria"),
        ("Africa/Nairobi", "Nairobi, Kenya"),
        ("Africa/Casablanca", "Casablanca, Morocco"),
        ("Africa/Tunis", "Tunis, Tunisia"),
        ("Africa/Algiers", "Algiers, Algeria"),
    ]
    .into_iter()
    .map(|(value, label)| (value.into(), label.into()))
    .collect()
}

#[derive(Clone)]
pub struct AppSettings {
    pub server_url: SharedString,
    /// Where market data comes from: `local` (default) or `feed:<id>`.
    ///
    /// Stored so the choice survives a restart, and applied to
    /// [`crate::data::local_market`] on every commit so it also takes effect *without*
    /// one. An environment variable still wins, and the page says when it does.
    pub market_source: SharedString,
    /// Local ccxt transport: `ws` (socket) or `rest` (polling).
    pub market_transport: SharedString,
    pub dark_mode: bool,
    pub theme: SharedString,
    pub enable_animations: bool,
    pub default_exchange: SharedString,
    pub default_trading_pair: SharedString,
    pub max_fps: f64,
    pub enable_price_alerts: bool,
    pub enable_desktop_notifications: bool,
    pub enable_sound_alerts: bool,
    pub auto_save_dashboard: bool,
    pub data_update_frequency: f64,
    pub enable_chart_grid: bool,
    pub enable_magnet_snap: bool,
    pub auto_check_updates: bool,
    pub update_channel: SharedString,
    pub sync_dashboard_tabs: bool,
    pub default_timezone: gpui::SharedString,
    /// Local-only startup tab behavior; never included in SettingsData.
    pub startup_tabs_mode: SharedString,
    /// Local-only dashboard ids selected for `StartupTabMode::Selected`.
    pub startup_tab_ids: Vec<String>,
    /// Local-only Agent configuration; never included in SettingsData.
    pub agent_base_url: SharedString,
    pub agent_api_key: SharedString,
    /// Local-only exchange API credentials.
    pub api_exchange: SharedString,
    pub api_key: SharedString,
    pub api_secret: SharedString,
    pub api_passphrase: SharedString,
}

impl Default for AppSettings {
    fn default() -> Self {
        let saved_creds = crate::data::api_management::load();
        let tab_preferences =
            crate::data::tab_settings::load(crate::data::tab_settings::TabProfile::Guest);
        let initial_ex = saved_creds
            .first()
            .map(|c| c.exchange.clone())
            .unwrap_or_else(|| "binance".to_string());
        let initial_cred = saved_creds
            .iter()
            .find(|c| c.exchange.eq_ignore_ascii_case(&initial_ex))
            .cloned()
            .unwrap_or_default();

        let agent_config = resolved_agent_config();
        Self {
            server_url: crate::data::client::default_api_url().into(),
            market_source: MARKET_SOURCE_LOCAL.into(),
            market_transport: MARKET_TRANSPORT_WS.into(),
            dark_mode: false,
            theme: "gruvbox".into(),
            enable_animations: true,
            default_exchange: "binance".into(),
            default_trading_pair: "BTC/USDT".into(),
            max_fps: 60.0,
            enable_price_alerts: true,
            enable_desktop_notifications: true,
            enable_sound_alerts: true,
            auto_save_dashboard: true,
            data_update_frequency: 100.0,
            enable_chart_grid: true,
            enable_magnet_snap: true,
            auto_check_updates: true,
            update_channel: crate::data::version::selected_channel().as_str().into(),
            sync_dashboard_tabs: true,
            default_timezone: "UTC".into(),
            startup_tabs_mode: tab_preferences.startup_mode.as_str().into(),
            startup_tab_ids: tab_preferences.selected_tab_ids,
            agent_base_url: agent_config.base_url.into(),
            agent_api_key: agent_config.api_key.into(),
            api_exchange: initial_ex.into(),
            api_key: initial_cred.api_key.into(),
            api_secret: initial_cred.api_secret.into(),
            api_passphrase: initial_cred.passphrase.into(),
        }
    }
}

impl AppSettings {
    pub fn from_settings_data(
        data: &SettingsData,
        profile: crate::data::tab_settings::TabProfile,
    ) -> Self {
        let tab_preferences = crate::data::tab_settings::load(profile);
        let agent_config = resolved_agent_config();
        Self {
            server_url: data
                .server_url
                .as_deref()
                .and_then(crate::data::client::normalize_api_origin)
                .unwrap_or_else(crate::data::client::default_api_url)
                .into(),
            market_source: normalise_market_source(data.market_source.as_deref()).into(),
            market_transport: normalise_market_transport(data.market_transport.as_deref()).into(),
            dark_mode: data.dark_mode.as_deref() == Some("dark"),
            theme: data
                .theme
                .clone()
                .unwrap_or_else(|| "gruvbox".into())
                .into(),
            enable_animations: data.enable_animations.unwrap_or(true),
            default_exchange: data
                .default_ticker_exchange
                .clone()
                .unwrap_or_else(|| "binance".into())
                .into(),
            default_trading_pair: data
                .default_trading_pair
                .clone()
                .unwrap_or_else(|| "BTC/USDT".into())
                .into(),
            max_fps: data.max_fps.unwrap_or(60) as f64,
            enable_price_alerts: data.enable_price_alerts.unwrap_or(true),
            enable_desktop_notifications: data.alert_desktop_notifications.unwrap_or(true),
            enable_sound_alerts: data.alert_sound_enabled.unwrap_or(true),
            auto_save_dashboard: data.auto_backup_enabled.unwrap_or(true),
            data_update_frequency: data.data_update_frequency.unwrap_or(100) as f64,
            enable_chart_grid: data.chart_grid_visible.unwrap_or(false),
            enable_magnet_snap: data.magnet_snap_enabled.unwrap_or(true),
            sync_dashboard_tabs: data.link_dashboard_tabs.unwrap_or(true),
            default_timezone: data.timezone.clone().unwrap_or_else(|| "UTC".into()).into(),
            auto_check_updates: data.auto_check_updates.unwrap_or(true),
            update_channel: data
                .update_channel
                .as_deref()
                .and_then(crate::data::version::UpdateChannel::parse)
                .unwrap_or_else(crate::data::version::selected_channel)
                .as_str()
                .into(),
            startup_tabs_mode: tab_preferences.startup_mode.as_str().into(),
            startup_tab_ids: tab_preferences.selected_tab_ids,
            agent_base_url: agent_config.base_url.into(),
            agent_api_key: agent_config.api_key.into(),
            api_exchange: crate::data::api_management::load()
                .first()
                .map(|c| c.exchange.clone())
                .unwrap_or_else(|| "binance".into())
                .into(),
            api_key: String::new().into(),
            api_secret: String::new().into(),
            api_passphrase: String::new().into(),
        }
    }

    /// Copy every cloud-synced field from `other` into `self`.
    ///
    /// Local-only settings (Agent provider, exchange API keys, startup tabs)
    /// are intentionally left untouched.
    pub fn apply_cloud_fields(&mut self, other: &AppSettings) {
        self.server_url = other.server_url.clone();
        self.market_source = other.market_source.clone();
        self.market_transport = other.market_transport.clone();
        // The market-data preference is read by the catalog, the empty-state
        // predicates and every bridge start, so it is pushed here — the one place
        // settings are committed — instead of requiring a restart.
        self.apply_market_preference();
        self.dark_mode = other.dark_mode;
        self.theme = other.theme.clone();
        self.enable_animations = other.enable_animations;
        self.default_exchange = other.default_exchange.clone();
        self.default_trading_pair = other.default_trading_pair.clone();
        self.max_fps = other.max_fps;
        self.enable_price_alerts = other.enable_price_alerts;
        self.enable_desktop_notifications = other.enable_desktop_notifications;
        self.enable_sound_alerts = other.enable_sound_alerts;
        self.auto_save_dashboard = other.auto_save_dashboard;
        self.data_update_frequency = other.data_update_frequency;
        self.enable_chart_grid = other.enable_chart_grid;
        self.enable_magnet_snap = other.enable_magnet_snap;
        self.auto_check_updates = other.auto_check_updates;
        self.update_channel = other.update_channel.clone();
        self.sync_dashboard_tabs = other.sync_dashboard_tabs;
        self.default_timezone = other.default_timezone.clone();
    }

    /// Push this editor state's market-data preference into the market layer.
    ///
    /// Built as a record so the normalisation happens once, in
    /// [`apply_market_preference_from_record`], however the value got here.
    pub fn apply_market_preference(&self) {
        apply_market_preference_from_record(&SettingsData {
            market_source: Some(self.market_source.to_string()),
            market_transport: Some(self.market_transport.to_string()),
            ..Default::default()
        });
    }

    pub fn to_settings_data(&self) -> SettingsData {
        SettingsData {
            server_url: crate::data::client::normalize_api_origin(&self.server_url),
            market_source: Some(self.market_source.to_string()),
            market_transport: Some(self.market_transport.to_string()),
            dark_mode: Some(if self.dark_mode {
                "dark".into()
            } else {
                "light".into()
            }),
            theme: Some(self.theme.to_string()),
            enable_animations: Some(self.enable_animations),
            // Map desktop "default_exchange" → web "defaultTickerExchange"
            default_ticker_exchange: Some(self.default_exchange.to_string()),
            default_trading_pair: Some(self.default_trading_pair.to_string()),
            max_fps: Some(self.max_fps as u32),
            enable_price_alerts: Some(self.enable_price_alerts),
            alert_desktop_notifications: Some(self.enable_desktop_notifications),
            alert_sound_enabled: Some(self.enable_sound_alerts),
            auto_backup_enabled: Some(self.auto_save_dashboard),
            data_update_frequency: Some(self.data_update_frequency as u32),
            chart_grid_visible: Some(self.enable_chart_grid),
            magnet_snap_enabled: Some(self.enable_magnet_snap),
            link_dashboard_tabs: Some(self.sync_dashboard_tabs),
            timezone: Some(self.default_timezone.to_string()),
            auto_check_updates: Some(self.auto_check_updates),
            update_channel: Some(self.update_channel.to_string()),
            ..Default::default()
        }
    }
}

/// Payload for reordering the selected startup dashboards.
#[derive(Clone)]
struct DragStartupTab(String);

struct StartupTabDragPreview(String);

impl Render for StartupTabDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        div()
            .w(px(180.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(colors.popover)
            .border_1()
            .border_color(colors.border)
            .text_xs()
            .child(self.0.clone())
    }
}

/// Move `dragged` immediately before `target` in the selected-tab order.
fn reorder_startup_id(ids: &mut Vec<String>, dragged: &str, target: &str) {
    if dragged == target {
        return;
    }
    let Some(from) = ids.iter().position(|id| id == dragged) else {
        return;
    };
    let moved = ids.remove(from);
    let to = ids.iter().position(|id| id == target).unwrap_or(ids.len());
    ids.insert(to, moved);
}

/// Move a selected startup tab one slot up (`-1`) or down (`+1`).
fn move_startup_id_step(ids: &mut Vec<String>, id: &str, delta: isize) {
    let Some(from) = ids.iter().position(|candidate| candidate == id) else {
        return;
    };
    if ids.len() < 2 {
        return;
    }
    let last = ids.len() as isize - 1;
    let to = (from as isize + delta).clamp(0, last) as usize;
    if from == to {
        return;
    }
    let moved = ids.remove(from);
    ids.insert(to, moved);
}

/// Ordered multi-select for startup dashboards.
///
/// The selected section is the persisted tab order: drag a row (or use the
/// arrow buttons) to choose the order tabs open in "Open selected dashboards".
/// Selections are written to the draft settings entity immediately; the Tabs
/// page's Save Section button commits them.
fn dashboard_multi_select(
    settings: Entity<AppSettings>,
    dashboards: Vec<(String, String)>,
    options: &RenderOptions,
    cx: &mut App,
) -> AnyElement {
    let selected_ids = settings.read(cx).startup_tab_ids.clone();
    let selected_count = dashboards
        .iter()
        .filter(|(id, _)| selected_ids.contains(id))
        .count();
    let label = if dashboards.is_empty() {
        "No dashboards available".to_string()
    } else if selected_count == 0 {
        "Select dashboards".to_string()
    } else if selected_count == dashboards.len() {
        format!("All dashboards ({selected_count}, ordered)")
    } else {
        format!("{selected_count} dashboards selected")
    };

    let trigger = Button::new("tabs-dashboard-multiselect")
        .w_full()
        .label(label)
        .dropdown_caret(true)
        .outline()
        .with_size(options.size);

    let content_settings = settings.clone();
    let content_dashboards = dashboards.clone();

    Popover::new("tabs-dashboard-multiselect-popover")
        .anchor(Corner::TopRight)
        .trigger(trigger)
        .content(move |_state, _window, cx| {
            let settings = content_settings.clone();
            let dashboards = content_dashboards.clone();
            let selected_ids = settings.read(cx).startup_tab_ids.clone();
            let all_selected = !dashboards.is_empty()
                && dashboards.iter().all(|(id, _)| selected_ids.contains(id));

            let select_all_settings = settings.clone();
            let select_all_dashboards = dashboards.clone();
            let select_all = Checkbox::new("tabs-dashboard-select-all")
                .label(if all_selected {
                    "Clear all"
                } else {
                    "Select all"
                })
                .checked(all_selected)
                .on_click(move |checked, _window, cx| {
                    let ids = select_all_dashboards
                        .iter()
                        .map(|(id, _)| id.clone())
                        .collect::<Vec<_>>();
                    select_all_settings.update(cx, |saved, _| {
                        if *checked {
                            for id in ids {
                                if !saved.startup_tab_ids.contains(&id) {
                                    saved.startup_tab_ids.push(id);
                                }
                            }
                        } else {
                            saved.startup_tab_ids.clear();
                        }
                    });
                    cx.refresh_windows();
                });

            // Selected rows keep their persisted order; available rows follow
            // the explorer's order.
            let selected: Vec<(String, String)> = selected_ids
                .iter()
                .filter_map(|id| {
                    dashboards
                        .iter()
                        .find(|(dashboard_id, _)| dashboard_id == id)
                        .cloned()
                })
                .collect();
            let available: Vec<(String, String)> = dashboards
                .iter()
                .filter(|(id, _)| !selected_ids.contains(id))
                .cloned()
                .collect();

            let colors = cx.theme().colors;
            let row_hover = colors.list_hover;
            let mut list = div()
                .w_full()
                .min_w(px(240.0))
                .max_w(px(360.0))
                .max_h(px(420.0))
                .overflow_y_scrollbar()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(6.0))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px(px(6.0))
                        .py(px(4.0))
                        .border_b_1()
                        .border_color(colors.border)
                        .child(select_all),
                );

            if !selected.is_empty() {
                list = list.child(
                    div()
                        .px(px(6.0))
                        .pt(px(4.0))
                        .text_xs()
                        .text_color(colors.muted_foreground)
                        .child("Selected — drag or use ↑↓ to set tab order"),
                );
            }

            let selected_len = selected.len();
            for (index, (id, name)) in selected.into_iter().enumerate() {
                let checked = true;
                let checkbox_settings = settings.clone();
                let checkbox_id = id.clone();
                let drag_settings = settings.clone();
                let drag_target = id.clone();
                let drag_name = name.clone();
                let up_settings = settings.clone();
                let up_id = id.clone();
                let down_settings = settings.clone();
                let down_id = id.clone();

                list = list.child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!(
                            "tabs-selected-{id}"
                        ))))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .drag_over::<DragStartupTab>(move |style, _, _, _| style.bg(row_hover))
                        .on_drop(move |drag: &DragStartupTab, _window, app| {
                            let dragged = drag.0.clone();
                            let target = drag_target.clone();
                            drag_settings.update(app, |saved, _| {
                                reorder_startup_id(&mut saved.startup_tab_ids, &dragged, &target);
                            });
                            app.refresh_windows();
                        })
                        .on_drag(
                            DragStartupTab(id.clone()),
                            move |_drag, _offset, _window, app| {
                                let name = drag_name.clone();
                                app.new(|_| StartupTabDragPreview(name))
                            },
                        )
                        .child(
                            div()
                                .cursor_pointer()
                                .text_color(colors.muted_foreground)
                                .child("⋮⋮"),
                        )
                        .child(
                            Checkbox::new(ElementId::Name(SharedString::from(format!(
                                "tabs-dashboard-{id}"
                            ))))
                            .label(name)
                            .checked(checked)
                            .on_click(
                                move |checked, _window, cx| {
                                    checkbox_settings.update(cx, |saved, _| {
                                        if *checked {
                                            if !saved.startup_tab_ids.contains(&checkbox_id) {
                                                saved.startup_tab_ids.push(checkbox_id.clone());
                                            }
                                        } else {
                                            saved
                                                .startup_tab_ids
                                                .retain(|saved_id| saved_id != &checkbox_id);
                                        }
                                    });
                                    cx.refresh_windows();
                                },
                            ),
                        )
                        .child(div().flex_1())
                        .when(index > 0, |this| {
                            this.child(
                                Button::new(ElementId::Name(SharedString::from(format!(
                                    "tabs-up-{id}"
                                ))))
                                .label("↑")
                                .xsmall()
                                .ghost()
                                .on_click(
                                    move |_event, _window, cx| {
                                        up_settings.update(cx, |saved, _| {
                                            move_startup_id_step(
                                                &mut saved.startup_tab_ids,
                                                &up_id,
                                                -1,
                                            );
                                        });
                                        cx.refresh_windows();
                                    },
                                ),
                            )
                        })
                        .when(index + 1 < selected_len, |this| {
                            this.child(
                                Button::new(ElementId::Name(SharedString::from(format!(
                                    "tabs-down-{id}"
                                ))))
                                .label("↓")
                                .xsmall()
                                .ghost()
                                .on_click(
                                    move |_event, _window, cx| {
                                        down_settings.update(cx, |saved, _| {
                                            move_startup_id_step(
                                                &mut saved.startup_tab_ids,
                                                &down_id,
                                                1,
                                            );
                                        });
                                        cx.refresh_windows();
                                    },
                                ),
                            )
                        }),
                );
            }

            if !available.is_empty() {
                list = list.child(
                    div()
                        .px(px(6.0))
                        .pt(px(6.0))
                        .text_xs()
                        .text_color(colors.muted_foreground)
                        .child("Available"),
                );
                for (id, name) in available {
                    let checkbox_settings = settings.clone();
                    let checkbox_id = id.clone();
                    list = list.child(
                        div().w_full().min_w_0().px(px(6.0)).py(px(3.0)).child(
                            Checkbox::new(ElementId::Name(SharedString::from(format!(
                                "tabs-dashboard-{id}"
                            ))))
                            .label(name)
                            .checked(false)
                            .on_click(
                                move |checked, _window, cx| {
                                    checkbox_settings.update(cx, |saved, _| {
                                        if *checked {
                                            if !saved.startup_tab_ids.contains(&checkbox_id) {
                                                saved.startup_tab_ids.push(checkbox_id.clone());
                                            }
                                        } else {
                                            saved
                                                .startup_tab_ids
                                                .retain(|saved_id| saved_id != &checkbox_id);
                                        }
                                    });
                                    cx.refresh_windows();
                                },
                            ),
                        ),
                    );
                }
            }

            list.into_any_element()
        })
        .into_any_element()
}

/// Interactive release-channel selector.
///
/// Clicking a channel applies it immediately and asks MainView to check that
/// channel and install its current version. Switching channels may upgrade or
/// downgrade the application.
fn update_channel_selector(
    settings: Entity<AppSettings>,
    committed: Entity<AppSettings>,
    on_channel_selected: OnChangeFn,
    cx: &mut App,
) -> AnyElement {
    let selected = settings.read(cx).update_channel.clone();
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(6.0))
        .w_full()
        .min_w_0();

    for channel in [
        crate::data::version::UpdateChannel::Stable,
        crate::data::version::UpdateChannel::Beta,
        crate::data::version::UpdateChannel::Alpha,
    ] {
        let is_selected = selected.as_ref() == channel.as_str();
        let settings = settings.clone();
        let committed = committed.clone();
        let on_channel_selected = on_channel_selected.clone();

        row = row.child(
            Button::new(SharedString::from(format!(
                "update-channel-{}",
                channel.as_str()
            )))
            .label(channel.label())
            .small()
            .when(is_selected, |button| button.primary())
            .when(!is_selected, |button| button.outline())
            .on_click(move |_, _, cx| {
                let value: SharedString = channel.as_str().into();
                settings.update(cx, |s, _| s.update_channel = value.clone());
                committed.update(cx, |s, _| s.update_channel = value.clone());
                if let Some(callback) = &on_channel_selected {
                    callback(cx);
                }
                cx.refresh_windows();
            }),
        );
    }

    row.into_any_element()
}

/// Load the connected provider into the editable settings draft.
fn reload_agent_draft(settings: &Entity<AppSettings>, cx: &mut App) {
    let config = resolved_agent_config();
    settings.update(cx, |settings, _| {
        settings.agent_base_url = config.base_url.into();
        settings.agent_api_key = config.api_key.into();
    });
}

/// Provider config with the same environment fallbacks that `analyze` applies,
/// so this page lists the endpoint the Agent will actually call.
fn resolved_agent_config() -> crate::data::agent::LocalConfig {
    let mut config = crate::data::agent::provider_config();
    if config.base_url.trim().is_empty() {
        config.base_url = std::env::var("FINTER_AI_BASE_URL")
            .unwrap_or_else(|_| "https://api.openai.com/v1".into());
    }
    if config.api_key.trim().is_empty() {
        config.api_key = std::env::var("FINTER_AI_API_KEY").unwrap_or_default();
    }
    if config.model.as_deref().is_none_or(|m| m.trim().is_empty()) {
        config.model = std::env::var("FINTER_AI_MODEL")
            .ok()
            .filter(|model| !model.trim().is_empty());
    }
    config
}

/// Friendly provider name derived from an OpenAI-compatible base URL.
fn agent_provider_name(base_url: &str) -> String {
    let lower = base_url.trim().to_lowercase();
    let host = lower
        .split("://")
        .nth(1)
        .unwrap_or(&lower)
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");

    if host.is_empty() {
        "CUSTOM".to_string()
    } else if host.contains("openrouter") {
        "OPENROUTER".to_string()
    } else if host.contains("openai") {
        "OPENAI".to_string()
    } else if host.contains("anthropic") || host.contains("claude") {
        "ANTHROPIC".to_string()
    } else if host.contains("groq") {
        "GROQ".to_string()
    } else if host.contains("9router") {
        "9ROUTER".to_string()
    } else if host.contains("ollama")
        || host.contains("localhost")
        || host.contains("127.0.0.1")
        || host.contains("0.0.0.0")
    {
        "OLLAMA / LOCAL".to_string()
    } else {
        "CUSTOM".to_string()
    }
}

/// Mask a stored AI API key down to its first and last four characters.
fn mask_agent_key(key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        return "Not configured".to_string();
    }

    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }

    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••••••{tail}")
}

/// List of the AI endpoints FinTer is currently configured against, styled
/// like the credential cards on the APIs Management page.
fn connected_ai_providers(
    settings: Entity<AppSettings>,
    state: Entity<AgentProviderState>,
    cx: &mut App,
) -> AnyElement {
    let config = resolved_agent_config();
    let base_url = config.base_url.trim().to_string();
    let api_key = config.api_key.trim().to_string();
    let model = config.model.unwrap_or_default().trim().to_string();

    let is_local = base_url.contains("localhost")
        || base_url.contains("127.0.0.1")
        || base_url.contains("0.0.0.0");
    let is_connected = !base_url.is_empty() && (!api_key.is_empty() || is_local);

    let delete_confirm = state.read(cx).delete_confirm;
    let feedback = state.read(cx).feedback.clone();

    let border_color = cx.theme().border;
    let card_bg = cx.theme().background;
    let text_muted = cx.theme().muted_foreground;
    let text_primary = cx.theme().foreground;
    let primary_color = cx.theme().primary;

    let body = if !is_connected {
        let add_settings = settings.clone();
        let add_state = state.clone();
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .py(px(28.))
            .px(px(20.))
            .border_1()
            .border_color(border_color)
            .rounded(px(6.))
            .bg(card_bg)
            // A fixed-width column keeps text measurement and wrapping in
            // agreement; `w_full().max_w(..)` measured wider than it painted,
            // so the button was laid out on top of the last text line.
            .child(
                v_flex()
                    .w(px(420.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        Icon::new(IconName::Bot)
                            .size(px(28.))
                            .text_color(text_muted),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(text_primary)
                            .child("No AI Provider Connected"),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_xs()
                            .text_color(text_muted)
                            .child("Connect an OpenAI-compatible endpoint to let the Agent answer questions and control your workspace."),
                    )
                    .child(
                        Button::new("add-ai-provider")
                            .primary()
                            .icon(Icon::new(IconName::Plus))
                            .label("Add provider")
                            .on_click(move |_, _, cx| {
                                reload_agent_draft(&add_settings, cx);
                                add_state.update(cx, |state, _| {
                                    state.editing = true;
                                    state.delete_confirm = false;
                                    state.feedback = None;
                                });
                                cx.refresh_windows();
                            }),
                    ),
            )
            .into_any_element()
    } else {
        let provider = agent_provider_name(&base_url);

        let edit_settings = settings.clone();
        let edit_state = state.clone();
        let confirm_state = state.clone();
        let delete_settings = settings.clone();
        let delete_state = state.clone();

        let status_badge = |label: &'static str| {
            div()
                .flex_shrink_0()
                .px(px(6.))
                .py(px(1.5))
                .rounded(px(4.))
                .bg(primary_color.opacity(0.08))
                .border_1()
                .border_color(primary_color.opacity(0.2))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(primary_color)
                .child(label)
        };
        let status_line = |label: String, ok: bool| {
            h_flex()
                .flex_shrink_0()
                .gap(px(4.))
                .items_center()
                .child(
                    Icon::new(if ok { IconName::Check } else { IconName::Dash })
                        .size(px(12.))
                        .flex_shrink_0()
                        .text_color(if ok { primary_color } else { text_muted }),
                )
                .child(label)
        };

        v_flex()
            .w_full()
            .min_w_0()
            .p(px(14.))
            .rounded(px(6.))
            .bg(card_bg)
            .border_1()
            .border_color(border_color)
            .gap(px(12.))
            // Header: provider identity, status, and actions.
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .flex_wrap()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(12.))
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .p(px(8.))
                                    .rounded(px(6.))
                                    .bg(cx.theme().muted)
                                    .child(
                                        Icon::new(IconName::Bot)
                                            .size(px(20.))
                                            .text_color(primary_color),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(3.))
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap(px(8.))
                                            .items_center()
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(6.))
                                                    .py(px(1.5))
                                                    .rounded(px(4.))
                                                    .bg(primary_color.opacity(0.12))
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(primary_color)
                                                    .child(provider),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .max_w_full()
                                                    .text_sm()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(text_primary)
                                                    .child("OpenAI-compatible provider"),
                                            )
                                            .child(status_badge("CONNECTED"))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(6.))
                                                    .py(px(1.5))
                                                    .rounded(px(4.))
                                                    .bg(cx.theme().muted)
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(text_muted)
                                                    .child("LOCAL 0600"),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap_x(px(10.))
                                            .gap_y(px(2.))
                                            .items_center()
                                            .flex_wrap()
                                            .text_xs()
                                            .text_color(text_muted)
                                            .child(status_line(
                                                "Endpoint Configured".to_string(),
                                                !base_url.is_empty(),
                                            ))
                                            .child(status_line(
                                                if api_key.is_empty() {
                                                    "No API Key".to_string()
                                                } else {
                                                    "API Key Stored".to_string()
                                                },
                                                !api_key.is_empty(),
                                            ))
                                            .child(status_line(
                                                if model.is_empty() {
                                                    "No Model Selected".to_string()
                                                } else {
                                                    "Model Selected".to_string()
                                                },
                                                !model.is_empty(),
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                Button::new("edit-ai-provider")
                                    .flex_shrink_0()
                                    .outline()
                                    .icon(Icon::new(IconName::Settings2))
                                    .tooltip("Edit AI provider")
                                    .on_click(move |_, _, cx| {
                                        reload_agent_draft(&edit_settings, cx);
                                        edit_state.update(cx, |state, _| {
                                            state.editing = true;
                                            state.delete_confirm = false;
                                            state.feedback = None;
                                        });
                                        cx.refresh_windows();
                                    }),
                            )
                            .child(if delete_confirm {
                                Button::new("confirm-delete-ai-provider")
                                    .flex_shrink_0()
                                    .danger()
                                    .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                                    .tooltip("Confirm delete AI provider")
                                    .on_click(move |_, _, cx| {
                                        match crate::data::agent::clear_provider_config() {
                                            Ok(()) => {
                                                // SAFETY: GPUI mutates this process
                                                // environment on its UI thread.
                                                unsafe {
                                                    std::env::remove_var("FINTER_AI_BASE_URL");
                                                    std::env::remove_var("FINTER_AI_API_KEY");
                                                    std::env::remove_var("FINTER_AI_MODEL");
                                                }
                                                let default_url = "https://api.openai.com/v1";
                                                delete_settings.update(cx, |settings, _| {
                                                    settings.agent_base_url = default_url.into();
                                                    settings.agent_api_key = String::new().into();
                                                });
                                                delete_state.update(cx, |state, _| {
                                                    state.editing = false;
                                                    state.delete_confirm = false;
                                                    state.feedback = Some((
                                                        false,
                                                        "AI provider disconnected.".to_string(),
                                                    ));
                                                });
                                            }
                                            Err(error) => {
                                                delete_state.update(cx, |state, _| {
                                                    state.feedback = Some((
                                                        true,
                                                        format!(
                                                            "Could not remove AI provider: {error}"
                                                        ),
                                                    ));
                                                });
                                            }
                                        }
                                        cx.refresh_windows();
                                    })
                            } else {
                                Button::new("delete-ai-provider")
                                    .flex_shrink_0()
                                    .outline()
                                    .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                                    .tooltip("Delete AI provider")
                                    .on_click(move |_, _, cx| {
                                        confirm_state.update(cx, |state, _| {
                                            state.delete_confirm = true;
                                            state.feedback = None;
                                        });
                                        cx.refresh_windows();
                                    })
                            }),
                    ),
            )
            // Divider
            .child(div().w_full().h_px().bg(border_color.opacity(0.5)))
            // Connection details: endpoint, model, masked key.
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(8.))
                            .items_center()
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_muted)
                                    .child("ENDPOINT:"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(4.))
                                    .bg(cx.theme().muted.opacity(0.5))
                                    .border_1()
                                    .border_color(border_color.opacity(0.4))
                                    .truncate()
                                    .text_xs()
                                    .font_family("monospace")
                                    .text_color(text_primary)
                                    .child(base_url.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(8.))
                            .items_center()
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_muted)
                                    .child("MODEL:"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_primary)
                                    .child(if model.is_empty() {
                                        "Not selected".to_string()
                                    } else {
                                        model.clone()
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(8.))
                            .items_center()
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_muted)
                                    .child("API KEY:"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(4.))
                                    .bg(cx.theme().muted.opacity(0.5))
                                    .border_1()
                                    .border_color(border_color.opacity(0.4))
                                    .truncate()
                                    .text_xs()
                                    .font_family("monospace")
                                    .text_color(text_primary)
                                    .child(mask_agent_key(&api_key)),
                            ),
                    ),
            )
            .into_any_element()
    };

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .when_some(feedback, |this, (is_error, message)| {
            this.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(4.))
                    .gap(px(8.))
                    .items_center()
                    .bg(if is_error {
                        cx.theme().danger.opacity(0.15)
                    } else {
                        cx.theme().accent.opacity(0.2)
                    })
                    .border_1()
                    .border_color(if is_error {
                        cx.theme().danger.opacity(0.4)
                    } else {
                        cx.theme().primary.opacity(0.4)
                    })
                    .child(
                        Icon::new(if is_error {
                            IconName::TriangleAlert
                        } else {
                            IconName::Check
                        })
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(if is_error {
                            cx.theme().danger
                        } else {
                            cx.theme().primary
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary)
                            .child(message),
                    ),
            )
        })
        .child(body)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Market data (Network & Server)
// ---------------------------------------------------------------------------

/// Stored value for "read market data from the venue through ccxt": the default.
const MARKET_SOURCE_LOCAL: &str = "local";
/// Stored value for the socket transport.
const MARKET_TRANSPORT_WS: &str = "ws";
/// Stored value for the REST pollers.
const MARKET_TRANSPORT_REST: &str = "rest";

/// The stored market-source value for a declared feed.
fn feed_source_value(id: &str) -> String {
    format!("feed:{id}")
}

/// Normalise a stored `marketSource` to the vocabulary this page offers.
///
/// Anything unrecognised becomes `local`, which is also what an absent key means: a
/// corrupt or future value must never leave the terminal with no market data. `auto`
/// is accepted as a synonym for `local` because that is what it resolves to.
fn normalise_market_source(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        // A record written by a build where the CoinWatch backend served market data.
        // It is not a source any more: fold it to the venue and say so once.
        Some(value) if crate::data::local_market::is_legacy_backend_source(value) => {
            crate::data::local_market::report_legacy_backend_source();
            MARKET_SOURCE_LOCAL.to_string()
        }
        Some(value)
            if value.eq_ignore_ascii_case("local") || value.eq_ignore_ascii_case("auto") =>
        {
            MARKET_SOURCE_LOCAL.to_string()
        }
        Some(value) if value.to_ascii_lowercase().starts_with("feed:") => {
            let id = value["feed:".len()..].trim().to_ascii_lowercase();
            if id.is_empty() {
                MARKET_SOURCE_LOCAL.to_string()
            } else {
                feed_source_value(&id)
            }
        }
        _ => MARKET_SOURCE_LOCAL.to_string(),
    }
}

/// Normalise a stored `marketTransport`; an absent or unknown value means the socket.
fn normalise_market_transport(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case(MARKET_TRANSPORT_REST) => {
            MARKET_TRANSPORT_REST.to_string()
        }
        _ => MARKET_TRANSPORT_WS.to_string(),
    }
}

/// Apply the market-data preference stored in a settings record.
///
/// The one implementation behind every seeding point: the startup loader (which has a
/// [`SettingsData`] in hand and must run this **before** any pane or bridge is built),
/// [`SettingsPage::new_with_data`], and `AppSettings::apply_cloud_fields` (the live
/// commit path). Both values are normalised here, so a record written by a newer build
/// cannot push an unknown vocabulary into the market layer.
pub(crate) fn apply_market_preference_from_record(data: &SettingsData) {
    // An absent key stays absent: the market layer then reports the built-in default,
    // which is the truth for a record written before these settings existed. A present
    // but unrecognised value normalises to the default *as a setting*, because someone
    // did store something.
    let source = data
        .market_source
        .as_deref()
        .map(|raw| normalise_market_source(Some(raw)));
    let transport = data
        .market_transport
        .as_deref()
        .map(|raw| normalise_market_transport(Some(raw)));
    crate::data::local_market::apply_settings(source.as_deref(), transport.as_deref());
}

/// What to fall back to when the selected feed is deleted.
///
/// Removing the feed that is currently selected must not leave every pane pointed at
/// a source that no longer exists, so the stored preference resets to the venue.
fn source_after_removing(selected: &str, removed_id: &str) -> String {
    if selected
        .trim()
        .eq_ignore_ascii_case(&feed_source_value(removed_id))
    {
        MARKET_SOURCE_LOCAL.to_string()
    } else {
        selected.to_string()
    }
}

/// Words for the active market source: the status block's headline.
///
/// Where the choice came from ("Default", "Settings", "Forced") is the badge beside
/// this name, and how it is delivered is the line beneath it, so the label stays a
/// name instead of a sentence.
fn market_source_label(source: &crate::data::local_market::MarketSource) -> String {
    use crate::data::local_market::MarketSource;
    match source {
        MarketSource::Auto | MarketSource::Local => "Local ccxt".to_string(),
        MarketSource::Feed(id) if id.trim().is_empty() => "Custom feed".to_string(),
        MarketSource::Feed(id) => format!("Custom feed · {id}"),
    }
}

/// The single footnote under the status block: what the active source is.
///
/// A declared feed is described by the format it decodes, because that is the choice
/// that decides whether its endpoint works — the same word the row carries and the
/// `format` key `feeds.json` holds.
fn market_source_hint(
    source: &crate::data::local_market::MarketSource,
    feed: Option<&crate::data::feed_sources::FeedSpec>,
) -> String {
    use crate::data::local_market::MarketSource;
    match source {
        MarketSource::Auto | MarketSource::Local => {
            "Straight from the venue through ccxt. No backend, no account, no API key.".to_string()
        }
        MarketSource::Feed(_) => match feed {
            Some(spec) => feed_format_hint(spec.format),
            // An id the file does not declare falls back to the venue (see
            // `local_market::resolve_feed`), so the footnote says where the numbers are
            // coming from instead of claiming a feed that is not there.
            None => "This feed is not in feeds.json, so market data is coming from the \
                     venue instead — add the entry or switch the source back to the venue."
                .to_string(),
        },
    }
}

/// What a declared feed's footnote says about its payload: the format, in the words the
/// row, the form's chips and `feeds.json` all use.
///
/// Every [`PayloadFormat::description`] is a sentence that ends with a full stop, so the
/// two simply join with a space.
fn feed_format_hint(format: PayloadFormat) -> String {
    format!(
        "Decoded as `{}` — {} Its URL and channels are listed below.",
        format.as_str(),
        format.description()
    )
}

/// Badge word for where the source in effect came from.
fn market_source_state(origin: crate::data::local_market::PrefOrigin) -> &'static str {
    use crate::data::local_market::PrefOrigin;
    match origin {
        PrefOrigin::Default => "Default",
        PrefOrigin::Settings => "Settings",
        PrefOrigin::Environment => "Forced",
    }
}

/// How the source in effect delivers data, in one line under the headline.
fn market_route_summary(
    source: &crate::data::local_market::MarketSource,
    transport: crate::data::local_market::TransportChoice,
    feed: Option<&crate::data::feed_sources::FeedSpec>,
) -> String {
    use crate::data::local_market::{MarketSource, TransportChoice};
    match source {
        MarketSource::Auto | MarketSource::Local => match transport {
            TransportChoice::Ws => "WebSocket · venue via ccxt".to_string(),
            TransportChoice::Rest => "REST polling · venue via ccxt".to_string(),
        },
        MarketSource::Feed(_) => match feed {
            Some(spec) => format!("{} · custom feed", feed_kind_label(spec.kind)),
            None => "Custom feed · not in feeds.json".to_string(),
        },
    }
}

/// Transport word for a declared feed, matching the local transport row.
fn feed_kind_label(kind: crate::data::feed_sources::FeedKind) -> &'static str {
    use crate::data::feed_sources::FeedKind;
    match kind {
        FeedKind::Ws => "WebSocket",
        FeedKind::Rest => "REST polling",
    }
}

/// The "this was overridden" line, or `None` when nothing overrides the stored value.
///
/// A user who picked one transport and sees another in effect must be able to read the
/// reason here rather than guess. `setting` names the stored field that lost, because the
/// controls no longer sit directly under the note.
fn override_note(
    env_var: &str,
    origin: crate::data::local_market::PrefOrigin,
    value: Option<&str>,
    setting: &str,
) -> Option<String> {
    match origin {
        crate::data::local_market::PrefOrigin::Environment => Some(match value {
            Some(value) => {
                format!("Forced by {env_var}={value} — the stored {setting} is ignored.")
            }
            None => format!("Forced by {env_var} — the stored {setting} is ignored."),
        }),
        _ => None,
    }
}

/// What the "Add data source" form is building.
///
/// Only declared feeds are sources: the account backend holds the API origin FinTer's
/// account features call and serves no market data, so it is not offered here. The two
/// feed kinds are separate choices rather than a transport toggle beside a URL, because
/// the transport is what decides which schemes the URL may use — asking for both invites
/// the pair that cannot work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AddSourceKind {
    #[default]
    WsFeed,
    RestFeed,
}

impl AddSourceKind {
    /// The picker's order: the two ways to point FinTer at somebody else's socket or
    /// REST endpoints.
    const ALL: [AddSourceKind; 2] = [AddSourceKind::WsFeed, AddSourceKind::RestFeed];

    const fn as_str(self) -> &'static str {
        match self {
            AddSourceKind::WsFeed => "ws",
            AddSourceKind::RestFeed => "rest",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            AddSourceKind::WsFeed => "WebSocket feed",
            AddSourceKind::RestFeed => "REST feed",
        }
    }

    /// The feed transport this choice builds.
    const fn feed_kind(self) -> crate::data::feed_sources::FeedKind {
        use crate::data::feed_sources::FeedKind;
        match self {
            AddSourceKind::WsFeed => FeedKind::Ws,
            AddSourceKind::RestFeed => FeedKind::Rest,
        }
    }

    /// The picker choice that edits a feed of this kind.
    const fn for_feed_kind(kind: crate::data::feed_sources::FeedKind) -> Self {
        use crate::data::feed_sources::FeedKind;
        match kind {
            FeedKind::Ws => AddSourceKind::WsFeed,
            FeedKind::Rest => AddSourceKind::RestFeed,
        }
    }
}

/// One name/value header pair being edited: entities because GPUI inputs are stateful.
struct HeaderRow {
    name: Entity<gpui_component::input::InputState>,
    value: Entity<gpui_component::input::InputState>,
}

/// A text control the inline form owns.
///
/// Created when the form opens, because a half-typed feed is not a setting: nothing
/// reaches the settings record until Save validates it. The subscription mirrors every
/// keystroke back into the plain editor state the validators already read, so
/// [`MarketUiState::draft`] keeps working on this struct alone.
struct FormInput {
    input: Entity<gpui_component::input::InputState>,
    _subscription: Subscription,
}

/// Build one form input and keep `sink` in step with it.
fn form_input(
    window: &mut Window,
    cx: &mut Context<MarketUiState>,
    placeholder: &'static str,
    sink: fn(&mut MarketUiState) -> &mut SharedString,
) -> FormInput {
    let input =
        cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder(placeholder));
    let subscription = cx.subscribe(&input, move |state, input, event, cx| {
        if matches!(event, gpui_component::input::InputEvent::Change) {
            *sink(state) = input.read(cx).value();
        }
    });
    FormInput {
        input,
        _subscription: subscription,
    }
}

/// Build one multi-line form input (the mapping JSON) and keep `sink` in step with it.
fn form_input_multiline(
    window: &mut Window,
    cx: &mut Context<MarketUiState>,
    placeholder: &'static str,
    sink: fn(&mut MarketUiState) -> &mut SharedString,
    rows: usize,
) -> FormInput {
    let input = cx.new(|cx| {
        gpui_component::input::InputState::new(window, cx)
            .placeholder(placeholder)
            .multi_line(true)
            .rows(rows)
    });
    let subscription = cx.subscribe(&input, move |state, input, event, cx| {
        if matches!(event, gpui_component::input::InputEvent::Change) {
            *sink(state) = input.read(cx).value();
        }
    });
    FormInput {
        input,
        _subscription: subscription,
    }
}

/// Local editor state for the market-data rows.
///
/// Kept out of [`AppSettings`] because a half-typed feed is not a setting: nothing is
/// persisted until Save validates and writes it, so an abandoned form cannot leave a
/// broken entry in `feeds.json`.
struct MarketUiState {
    adding: bool,
    add_kind: AddSourceKind,
    /// The wire format the endpoint speaks.
    format: PayloadFormat,
    /// Vendor-symbol template, e.g. `X:{symbol}`.
    symbol: SharedString,
    /// The mapping JSON, as the user typed it. Parsed on Save only.
    mapping_json: SharedString,
    /// Pane timeframe → vendor timeframe. Carried through an edit unchanged: the form
    /// does not edit it, but dropping it would silently change what a feed asks for.
    timeframe: BTreeMap<String, String>,
    /// Vendor dataset (Databento), e.g. `GLBX.MDP3`. Edited only while the format is
    /// `databento`; prefilled from the feed on an edit, like the timeframe map.
    dataset: SharedString,
    /// The feed the form is editing, if it was opened from a feed row. `None` means the
    /// save creates a new feed.
    editing: Option<String>,
    label: SharedString,
    url: SharedString,
    /// ticker, trades, orderbook, ohlcv — every channel on by default.
    channels: [bool; 4],
    poll_ms: SharedString,
    /// Per-channel REST endpoints, indexed like [`FeedChannel::ALL`]. Empty keeps the
    /// single URL as the template for every ticked channel.
    rest: [SharedString; 4],
    /// The "Advanced" disclosure. Closed until a user needs a different endpoint per
    /// channel; the one-URL form is the common case and stays uncluttered.
    advanced: bool,
    headers: Vec<HeaderRow>,
    /// Headers an edited feed already has. The values are secrets, so they are merged
    /// into the save and never rendered: the form lists the names as `<redacted>`.
    stored_headers: Vec<(String, String)>,
    /// The account backend row's inline origin editor.
    editing_backend: bool,
    backend_url: SharedString,
    /// `(is_error, message)` for the account-backend row. Kept apart from
    /// [`MarketUiState::feedback`] because the row sits in its own section: a forgotten
    /// origin must not print a message above the data-source list, and a saved feed must
    /// not print one under the backend.
    backend_feedback: Option<(bool, String)>,
    /// The form's text controls, created on the first open and reset on every open.
    label_input: Option<FormInput>,
    url_input: Option<FormInput>,
    symbol_input: Option<FormInput>,
    /// The Dataset control. Only shown for [`PayloadFormat::Databento`], created with
    /// the rest so switching formats cannot leave a half-built row behind.
    dataset_input: Option<FormInput>,
    poll_input: Option<FormInput>,
    rest_inputs: [Option<FormInput>; 4],
    mapping_input: Option<FormInput>,
    backend_input: Option<FormInput>,
    /// First validation error from the feed registry, shown inline.
    error: Option<String>,
    /// `(is_error, message)` for the list above the form.
    feedback: Option<(bool, String)>,
}

impl Default for MarketUiState {
    fn default() -> Self {
        Self {
            adding: false,
            add_kind: AddSourceKind::default(),
            format: PayloadFormat::default(),
            symbol: SharedString::default(),
            mapping_json: SharedString::default(),
            timeframe: BTreeMap::new(),
            dataset: SharedString::default(),
            editing: None,
            label: SharedString::default(),
            url: SharedString::default(),
            channels: [true; 4],
            poll_ms: SharedString::default(),
            rest: std::array::from_fn(|_| SharedString::default()),
            advanced: false,
            headers: Vec::new(),
            stored_headers: Vec::new(),
            editing_backend: false,
            backend_url: SharedString::default(),
            backend_feedback: None,
            label_input: None,
            url_input: None,
            symbol_input: None,
            dataset_input: None,
            poll_input: None,
            rest_inputs: std::array::from_fn(|_| None),
            mapping_input: None,
            backend_input: None,
            error: None,
            feedback: None,
        }
    }
}

impl MarketUiState {
    /// Open the form on a clean slate: a new source of the default kind.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_form();
        self.adding = true;
        self.feedback = None;
        self.ensure_inputs(window, cx);
        self.sync_inputs(window, cx);
    }

    /// Open the form on an existing feed, prefilled from it.
    ///
    /// Header values are the one thing the form cannot show: they stay in
    /// [`MarketUiState::stored_headers`] and are written back untouched unless the user
    /// removes one, so an edit never needs the secret on screen to preserve it.
    fn open_edit(
        &mut self,
        spec: &crate::data::feed_sources::FeedSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::data::feed_sources::FeedChannel;

        self.reset_form();
        self.adding = true;
        self.feedback = None;
        self.add_kind = AddSourceKind::for_feed_kind(spec.kind);
        self.editing = Some(spec.id.clone());
        self.label = SharedString::from(spec.label.clone());
        self.url = SharedString::from(spec.url.clone());
        self.format = spec.format;
        self.symbol = SharedString::from(spec.symbol.clone().unwrap_or_default());
        self.timeframe = spec.timeframe.clone();
        self.dataset = SharedString::from(spec.dataset.clone().unwrap_or_default());
        // Pretty-printed, because the field is a JSON document a person edits. A
        // mapping that will not serialise back is a bug in `Mapping`, not user input.
        self.mapping_json = SharedString::from(
            spec.mapping
                .as_ref()
                .and_then(|mapping| serde_json::to_string_pretty(mapping).ok())
                .unwrap_or_default(),
        );
        for (index, channel) in FeedChannel::ALL.iter().enumerate() {
            self.channels[index] = spec.speaks(*channel);
            self.rest[index] = SharedString::from(
                spec.rest
                    .for_channel(*channel)
                    .map(str::to_string)
                    .unwrap_or_default(),
            );
        }
        self.poll_ms =
            SharedString::from(spec.poll_ms.map(|ms| ms.to_string()).unwrap_or_default());
        self.stored_headers = spec.header_pairs().to_vec();
        self.ensure_inputs(window, cx);
        self.sync_inputs(window, cx);
    }

    /// Create the text controls the form owns, once.
    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.label_input.is_none() {
            let input = form_input(window, cx, "Desk feed", |state| &mut state.label);
            self.label_input = Some(input);
        }
        if self.url_input.is_none() {
            let input = form_input(window, cx, "wss://feed.example/stream", |state| {
                &mut state.url
            });
            self.url_input = Some(input);
        }
        if self.symbol_input.is_none() {
            let input = form_input(window, cx, "{symbol}", |state| &mut state.symbol);
            self.symbol_input = Some(input);
        }
        if self.dataset_input.is_none() {
            let input = form_input(window, cx, "GLBX.MDP3", |state| &mut state.dataset);
            self.dataset_input = Some(input);
        }
        if self.mapping_input.is_none() {
            let input = form_input_multiline(
                window,
                cx,
                "{\"rows\": \"data\", \"price\": \"last\", \"amount\": \"size\"}",
                |state| &mut state.mapping_json,
                4,
            );
            self.mapping_input = Some(input);
        }
        if self.poll_input.is_none() {
            let input = form_input(window, cx, "optional", |state| &mut state.poll_ms);
            self.poll_input = Some(input);
        }
        if self.backend_input.is_none() {
            let input = form_input(window, cx, "https://api.example.com", |state| {
                &mut state.backend_url
            });
            self.backend_input = Some(input);
        }
        for (index, sink) in REST_SINKS.into_iter().enumerate() {
            if self.rest_inputs[index].is_none() {
                let input = form_input(window, cx, "optional", sink);
                self.rest_inputs[index] = Some(input);
            }
        }
    }

    /// Push the editor state into the text controls.
    ///
    /// The controls carry their own copy of the value, so they are reset with the rest of
    /// the state: a cancelled draft must not reappear as visible text that the validators
    /// cannot see.
    fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rest: Vec<(
            Option<Entity<gpui_component::input::InputState>>,
            SharedString,
        )> = self
            .rest_inputs
            .iter()
            .enumerate()
            .map(|(index, input)| {
                (
                    input.as_ref().map(|input| input.input.clone()),
                    self.rest[index].clone(),
                )
            })
            .collect();
        let values = [
            (self.label_input.as_ref(), self.label.clone()),
            (self.url_input.as_ref(), self.url.clone()),
            (self.symbol_input.as_ref(), self.symbol.clone()),
            (self.dataset_input.as_ref(), self.dataset.clone()),
            (self.poll_input.as_ref(), self.poll_ms.clone()),
            (self.mapping_input.as_ref(), self.mapping_json.clone()),
            (self.backend_input.as_ref(), self.backend_url.clone()),
        ];
        for (input, value) in values
            .into_iter()
            .filter_map(|(input, value)| input.map(|input| (input.input.clone(), value)))
            .chain(
                rest.into_iter()
                    .filter_map(|(input, value)| input.map(|i| (i, value))),
            )
        {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    /// Clear the form back to its defaults, keeping `adding` as the caller set it.
    fn reset_form(&mut self) {
        self.add_kind = AddSourceKind::default();
        self.format = PayloadFormat::default();
        self.symbol = SharedString::default();
        self.mapping_json = SharedString::default();
        self.timeframe.clear();
        self.dataset = SharedString::default();
        self.editing = None;
        self.label = SharedString::default();
        self.url = SharedString::default();
        self.channels = [true; 4];
        self.poll_ms = SharedString::default();
        self.rest = std::array::from_fn(|_| SharedString::default());
        self.advanced = false;
        self.headers.clear();
        self.stored_headers.clear();
        self.error = None;
    }

    /// Channels the form has ticked, in the registry's order.
    fn selected_channels(&self) -> Vec<crate::data::feed_sources::FeedChannel> {
        use crate::data::feed_sources::FeedChannel;
        FeedChannel::ALL
            .iter()
            .enumerate()
            .filter(|(index, _)| self.channels[*index])
            .map(|(_, channel)| *channel)
            .collect()
    }

    /// The feed the form would write, or the first thing wrong with it.
    fn draft(&self, cx: &App) -> Result<crate::data::feed_sources::FeedDraft, String> {
        let kind = self.add_kind.feed_kind();
        let mut headers = self.stored_headers.clone();
        headers.extend(
            self.headers
                .iter()
                .map(|row| {
                    (
                        row.name.read(cx).value().trim().to_string(),
                        row.value.read(cx).value().to_string(),
                    )
                })
                .filter(|(name, _)| !name.is_empty()),
        );
        let rest = [
            self.rest[0].as_ref(),
            self.rest[1].as_ref(),
            self.rest[2].as_ref(),
            self.rest[3].as_ref(),
        ];
        feed_draft_from_form(FeedFormValues {
            label: self.label.as_ref(),
            kind,
            url: self.url.as_ref(),
            channels: self.selected_channels(),
            poll_ms: self.poll_ms.as_ref(),
            headers,
            rest,
            format: self.format,
            symbol: self.symbol.as_ref(),
            mapping_json: self.mapping_json.as_ref(),
            timeframe: self.timeframe.clone(),
            dataset: self.dataset.as_ref(),
        })
    }
}

/// Sinks for the per-channel override fields, in [`FeedChannel::ALL`] order.
const REST_SINKS: [fn(&mut MarketUiState) -> &mut SharedString; 4] = [
    |state| &mut state.rest[0],
    |state| &mut state.rest[1],
    |state| &mut state.rest[2],
    |state| &mut state.rest[3],
];

/// What the feed form holds, as plain values.
///
/// The form collects strings from GPUI; validation is a pure function over them so the
/// rules the user meets on screen are the rules the tests exercise.
struct FeedFormValues<'a> {
    label: &'a str,
    kind: crate::data::feed_sources::FeedKind,
    url: &'a str,
    channels: Vec<crate::data::feed_sources::FeedChannel>,
    poll_ms: &'a str,
    headers: Vec<(String, String)>,
    /// ticker, trades, orderbook, ohlcv, in that order.
    rest: [&'a str; 4],
    /// Wire format the endpoint speaks.
    format: PayloadFormat,
    /// Vendor-symbol template; empty keeps the format's own default.
    symbol: &'a str,
    /// The mapping document, as typed. Only read for [`PayloadFormat::Mapped`].
    mapping_json: &'a str,
    /// Carried through an edit unchanged.
    timeframe: BTreeMap<String, String>,
    /// The vendor dataset a subscribe frame names. Only read for
    /// [`PayloadFormat::Databento`], and carried through an edit for it.
    dataset: &'a str,
}

/// The feed a form filled with these values would write, or the first thing wrong.
fn feed_draft_from_form(
    form: FeedFormValues<'_>,
) -> Result<crate::data::feed_sources::FeedDraft, String> {
    use crate::data::feed_sources::{FeedChannel, FeedDraft, FeedKind, RestTemplates};

    let label = form.label.trim();
    if label.is_empty() {
        return Err("Give the feed a label so you can recognise it later.".to_string());
    }
    if form.channels.is_empty() {
        return Err("Select at least one channel: ticker, trades, orderbook or ohlcv.".to_string());
    }
    let poll_ms = match form.poll_ms.trim() {
        "" => None,
        raw => Some(raw.parse::<u64>().map_err(|_| {
            format!("Poll interval `{raw}` is not a whole number of milliseconds.")
        })?),
    };
    // An override is only meaningful for a channel the feed speaks; keeping one for an
    // unticked channel would write an endpoint nothing ever calls.
    let override_for = |channel: FeedChannel| -> Option<String> {
        if !form.channels.contains(&channel) {
            return None;
        }
        let index = FeedChannel::ALL
            .iter()
            .position(|candidate| *candidate == channel)?;
        let template = form.rest[index].trim();
        (!template.is_empty()).then(|| template.to_string())
    };
    let rest = RestTemplates {
        ticker: override_for(FeedChannel::Ticker),
        trades: override_for(FeedChannel::Trades),
        orderbook: override_for(FeedChannel::Orderbook),
        ohlcv: override_for(FeedChannel::Ohlcv),
    };
    // The single URL is a socket for a `ws` feed and an endpoint for a `rest` one, so the
    // scheme rules are stated here, before the file is touched.
    let url = form.url.trim();
    if url.is_empty() {
        return Err(match form.kind {
            FeedKind::Ws => "Give the feed a WebSocket URL (ws:// or wss://).".to_string(),
            FeedKind::Rest => "Give the feed an endpoint URL (http:// or https://).".to_string(),
        });
    }
    // A mapping is only read for `mapped`; for any other format it is a leftover from
    // a previous choice and is dropped rather than written back as dead config.
    let mapping = if form.format == PayloadFormat::Mapped {
        let raw = form.mapping_json.trim();
        if raw.is_empty() {
            return Err(
                "A `mapped` feed needs a mapping object: at least one path, e.g. \
                 {\"rows\": \"data\", \"price\": \"last\", \"amount\": \"size\"}."
                    .to_string(),
            );
        }
        let parsed: crate::data::normalize::Mapping = serde_json::from_str(raw)
            .map_err(|err| format!("That mapping is not a valid mapping object ({err})."))?;
        if parsed.is_empty() {
            return Err(
                "That mapping sets no path — give it at least one, e.g. {\"rows\": \"data\"}."
                    .to_string(),
            );
        }
        Some(parsed)
    } else {
        None
    };
    // The dataset belongs to `databento`, whose subscribe frame names one. On any other
    // format it is a leftover from a previous choice — the row is not even on screen —
    // so it is dropped like a stale mapping instead of written back as dead config.
    let dataset = if form.format == PayloadFormat::Databento {
        form.dataset.trim().to_string()
    } else {
        String::new()
    };
    Ok(FeedDraft {
        label: label.to_string(),
        kind: Some(form.kind),
        url: url.to_string(),
        channels: form.channels,
        poll_ms,
        headers: form.headers,
        rest,
        format: form.format,
        symbol: form.symbol.trim().to_string(),
        timeframe: form.timeframe.clone(),
        mapping,
        dataset,
    })
}

/// Width of the add-form's label column. Every control starts at the same offset, so
/// the form reads as a small table instead of a stack of paragraphs.
const FORM_LABEL_W: f32 = 104.;
/// Gap between that column and the control beside it.
const FORM_GAP: f32 = 12.;

/// Tone of a small status pill.
///
/// The surface is part of the tone because the page has two: the muted status panel and
/// the background-coloured row cards. One badge language, two legible fills.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MarketBadge {
    /// Quiet, on the muted status panel.
    Panel,
    /// Quiet, on a row card.
    Row,
    /// A stored choice.
    Choice,
    /// An environment override.
    Forced,
}

impl MarketBadge {
    /// The badge for a source origin, as shown on the status panel.
    fn for_origin(origin: crate::data::local_market::PrefOrigin) -> Self {
        use crate::data::local_market::PrefOrigin;
        match origin {
            PrefOrigin::Default => MarketBadge::Panel,
            PrefOrigin::Settings => MarketBadge::Choice,
            PrefOrigin::Environment => MarketBadge::Forced,
        }
    }
}

/// A small pill. Same shape as the badges on the AI Agent card, so the two settings
/// pages share one badge language; the word carries the meaning, the tone only ranks it.
fn market_pill(label: impl Into<SharedString>, tone: MarketBadge, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (foreground, background) = match tone {
        MarketBadge::Panel => (theme.muted_foreground, theme.background),
        MarketBadge::Row => (theme.muted_foreground, theme.muted),
        MarketBadge::Choice => (theme.primary, theme.primary.opacity(0.12)),
        MarketBadge::Forced => (theme.info, theme.info.opacity(0.12)),
    };
    div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(background)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(foreground)
        .child(label.into())
        .into_any_element()
}

/// One short line that explains a state — an override, a redacted value, a rule the
/// control obeys. Muted text with a glyph, so it never reads as an error.
fn market_note_line(note: String, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(6.))
        .child(
            Icon::new(IconName::Info)
                .size(px(12.))
                .flex_shrink_0()
                .text_color(cx.theme().info),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().info)
                .child(note),
        )
        .into_any_element()
}

/// Everything the status block shows, decided once when the group is built so the
/// render path only lays it out.
#[derive(Clone)]
struct MarketStatus {
    /// The active source, e.g. "Local ccxt".
    label: String,
    /// How it delivers data, e.g. "WebSocket · venue via ccxt".
    route: String,
    /// The one footnote sentence.
    hint: String,
    /// "Default", "Settings" or "Forced".
    state_label: &'static str,
    badge: MarketBadge,
    /// Environment overrides, each one line.
    notes: Vec<String>,
    /// `Some` when the stored choice is external: the block then offers the way back to
    /// the built-in source.
    default_action: Option<(Entity<AppSettings>, CloudSync)>,
}

/// The page's entry point: what serves the panes, how, and the single footnote that
/// explains it. Environment overrides are stated here once, instead of under every row
/// they affect.
fn market_status_block(status: MarketStatus, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let foreground = theme.foreground;
    let muted = theme.muted_foreground;
    let MarketStatus {
        label,
        route,
        hint,
        state_label,
        badge,
        notes,
        default_action,
    } = status;

    let mut block = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.))
        .p(px(14.))
        .rounded(px(6.))
        .bg(theme.muted)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(foreground)
                        .child(label),
                )
                .child(market_pill(state_label, badge, cx))
                .when_some(default_action, |row, (settings, cloud)| {
                    row.child(market_default_action(settings, cloud))
                }),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(muted)
                .child(route),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                .child(hint),
        );

    for note in notes {
        block = block.child(market_note_line(note, cx));
    }
    block.into_any_element()
}

/// The way back from an external source to the built-in one. Same write path the local
/// row's "Use" button had; the list now only holds sources that were added.
fn market_default_action(settings: Entity<AppSettings>, cloud: CloudSync) -> AnyElement {
    Button::new(SharedString::from("use-market-source-local"))
        .small()
        .outline()
        .label("Use venue default")
        .on_click(move |_, _, cx| {
            settings.update(cx, |s, _| s.market_source = MARKET_SOURCE_LOCAL.into());
            cloud.commit(cx);
            cx.refresh_windows();
        })
        .into_any_element()
}

/// The "Transport" control: two choices, written immediately. An environment override
/// is stated in the status block, so this row stays one line of controls.
fn market_transport_row(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    current: Option<crate::data::local_market::TransportChoice>,
) -> AnyElement {
    use crate::data::local_market::TransportChoice;

    let mut row = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_end()
        .gap(px(6.))
        .flex_wrap();
    for (value, label) in [
        // The socket is the default wherever the venue has one.
        (TransportChoice::Ws, "WebSocket"),
        (TransportChoice::Rest, "REST polling"),
    ] {
        let settings = settings.clone();
        let cloud = cloud.clone();
        let is_selected = current == Some(value);
        row = row.child(
            Button::new(SharedString::from(format!(
                "market-transport-{}",
                value.as_str()
            )))
            .label(label)
            .small()
            .when(is_selected, |button| button.primary())
            .when(!is_selected, |button| button.outline())
            .on_click(move |_, _, cx| {
                settings.update(cx, |s, _| {
                    s.market_transport = value.as_str().into();
                });
                cloud.commit(cx);
                cx.refresh_windows();
            }),
        );
    }
    row.into_any_element()
}

/// One feed in the data-source list.
struct SourceRow {
    label: String,
    /// The transport badge: "WebSocket feed" or "REST feed".
    kind: String,
    /// The payload badge: "native", "ccxt", "polygon", "databento" or "mapped".
    format: String,
    url: String,
    /// Id, channels, cadence and redacted headers, joined onto one line so every row is
    /// the same height.
    detail: String,
    /// The stored `marketSource` value this row selects.
    value: String,
    /// The feed this row edits, when it is one of `feeds.json`'s entries.
    feed_id: Option<String>,
}

fn market_source_entry(
    row: SourceRow,
    active: bool,
    settings: &Entity<AppSettings>,
    cloud: &CloudSync,
    state: &Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let card_bg = theme.background;
    let text_primary = theme.foreground;
    let text_muted = theme.muted_foreground;

    let mut details = v_flex().flex_1().min_w_0().gap(px(2.)).child(
        h_flex()
            .min_w_0()
            .gap(px(6.))
            .items_center()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_primary)
                    .child(row.label),
            )
            .child(market_pill(row.kind, MarketBadge::Row, cx))
            // The format decides whether the endpoint works at all, so it sits beside
            // the transport rather than at the end of the detail line — and every row
            // carries one, `native` included.
            .child(market_pill(row.format, MarketBadge::Row, cx))
            .when(active, |line| {
                line.child(market_pill("Active", MarketBadge::Choice, cx))
            }),
    );
    if !row.url.is_empty() {
        details = details.child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_family("monospace")
                .text_color(text_muted)
                .child(row.url),
        );
    }
    if !row.detail.is_empty() {
        details = details.child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(text_muted)
                .child(row.detail),
        );
    }

    let mut actions = h_flex().flex_shrink_0().gap(px(6.)).items_center();
    if !active {
        let select_settings = settings.clone();
        let select_cloud = cloud.clone();
        let value = row.value.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!(
                "use-market-source-{}",
                row.value
            )))
            .small()
            .outline()
            .label("Use")
            .on_click(move |_, _, cx| {
                select_settings.update(cx, |s, _| s.market_source = value.clone().into());
                select_cloud.commit(cx);
                cx.refresh_windows();
            }),
        );
    }
    if let Some(feed_id) = row.feed_id.clone() {
        let edit_state = state.clone();
        let edit_id = feed_id.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("edit-market-source-{feed_id}")))
                .small()
                .outline()
                .label("Edit")
                .on_click(move |_, window, cx| {
                    let id = edit_id.clone();
                    let spec = crate::data::feed_sources::registry().get(&id).cloned();
                    let Some(spec) = spec else {
                        edit_state.update(cx, |state, _| {
                            state.feedback =
                                Some((true, format!("Feed `{id}` is no longer in feeds.json.")));
                        });
                        cx.refresh_windows();
                        return;
                    };
                    edit_state.update(cx, |state, cx| state.open_edit(&spec, window, cx));
                    cx.refresh_windows();
                }),
        );
        let remove_settings = settings.clone();
        let remove_cloud = cloud.clone();
        let remove_state = state.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!(
                "remove-market-source-{}",
                row.value
            )))
            .small()
            .outline()
            .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
            .tooltip("Remove feed")
            .on_click(move |_, _, cx| {
                remove_market_feed(
                    &remove_settings,
                    &remove_state,
                    &remove_cloud,
                    feed_id.clone(),
                    cx,
                );
            }),
        );
    }

    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .flex_wrap()
        .p(px(10.))
        .rounded(px(6.))
        .bg(card_bg)
        .border_1()
        .border_color(border)
        .child(details)
        .child(actions)
        .into_any_element()
}

/// Nothing added yet: one quiet line. The Add button already sits in the section
/// header, so the empty state does not repeat the invitation, and it names the state as
/// normal rather than as a problem to fix.
fn market_empty_state(cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .py(px(18.))
        .rounded(px(6.))
        .bg(cx.theme().muted)
        .child(
            Icon::new(IconName::Inbox)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(muted),
        )
        .child(div().min_w_0().text_xs().text_color(muted).child(
            "No sources added — market data comes straight from the venues through \
                     ccxt.",
        ))
        .into_any_element()
}

/// Outcome of the last add/remove, said once above the list it happened in.
fn market_feedback_banner(is_error: bool, message: String, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (color, background) = if is_error {
        (theme.danger, theme.danger.opacity(0.15))
    } else {
        (theme.primary, theme.primary.opacity(0.12))
    };
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .items_start()
        .p(px(8.))
        .rounded(px(6.))
        .bg(background)
        .child(
            Icon::new(if is_error {
                IconName::TriangleAlert
            } else {
                IconName::Check
            })
            .size(px(14.))
            .flex_shrink_0()
            .text_color(color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(theme.foreground)
                .child(message),
        )
        .into_any_element()
}

/// One selectable chip: filled when chosen, outlined otherwise. The same idiom the rest
/// of the settings page uses for a small set of choices, so a choice looks the same
/// wherever it appears on this page.
fn market_choice(
    id: SharedString,
    label: &'static str,
    selected: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .small()
        .when(selected, |button| button.primary())
        .when(!selected, |button| button.outline())
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// A row of chips; wraps instead of overflowing on a narrow window.
fn market_choice_row(choices: Vec<Button>) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .flex_wrap()
        .children(choices)
        .into_any_element()
}

/// Trailing tick with a reserved slot, so ticking a channel never changes a chip's
/// width and the row never reflows under the cursor. Selection is never colour alone.
fn market_chip_tick(selected: bool, cx: &App) -> AnyElement {
    h_flex()
        .w(px(12.))
        .h(px(12.))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .when(selected, |slot| {
            slot.child(
                Icon::new(IconName::Check)
                    .size(px(11.))
                    .text_color(cx.theme().primary_foreground),
            )
        })
        .into_any_element()
}

/// One row of the inline form: a fixed label column, then the control.
fn market_form_row(label: &'static str, control: impl IntoElement, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(FORM_GAP))
        .flex_wrap()
        .child(
            div()
                .w(px(FORM_LABEL_W))
                .flex_shrink_0()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().flex_1().min_w(px(160.)).child(control))
        .into_any_element()
}

/// A one-line note inside the form, indented to the control column so it clearly
/// belongs to the control above it.
fn market_form_note(note: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .pl(px(FORM_LABEL_W + FORM_GAP))
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(note.into())
        .into_any_element()
}

/// Header rows for the new pairs the form is adding.
fn market_header_rows(state: Entity<MarketUiState>, cx: &mut App) -> AnyElement {
    let text_muted = cx.theme().muted_foreground;
    let rows: Vec<(
        Entity<gpui_component::input::InputState>,
        Entity<gpui_component::input::InputState>,
    )> = state
        .read(cx)
        .headers
        .iter()
        .map(|row| (row.name.clone(), row.value.clone()))
        .collect();

    let mut column = v_flex().w_full().min_w_0().gap(px(6.));
    for (index, (name, value)) in rows.iter().enumerate() {
        let remove_state = state.clone();
        column = column.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(gpui_component::input::Input::new(name).small()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(gpui_component::input::Input::new(value).small()),
                )
                .child(
                    Button::new(SharedString::from(format!("feed-header-remove-{index}")))
                        .small()
                        .outline()
                        .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                        .tooltip("Remove header")
                        .on_click(move |_, _, cx| {
                            remove_state.update(cx, |state, _| {
                                if index < state.headers.len() {
                                    state.headers.remove(index);
                                }
                            });
                            cx.refresh_windows();
                        }),
                ),
        );
    }

    let add_state = state.clone();
    column
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .when(rows.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(text_muted)
                            .child("No new headers."),
                    )
                })
                .child(
                    Button::new("feed-header-add")
                        .small()
                        .outline()
                        .icon(Icon::new(IconName::Plus))
                        .label("Add header")
                        .on_click(move |_, window, cx| {
                            let name = cx.new(|cx| {
                                gpui_component::input::InputState::new(window, cx)
                                    .placeholder("Authorization")
                            });
                            let value = cx.new(|cx| {
                                gpui_component::input::InputState::new(window, cx)
                                    .placeholder("Bearer …")
                            });
                            add_state.update(cx, |state, _| {
                                state.headers.push(HeaderRow { name, value });
                            });
                            cx.refresh_windows();
                        }),
                ),
        )
        .into_any_element()
}

/// Header rows an edited feed already carries.
///
/// Only the names are rendered: a stored value is a secret, so the row shows the
/// [`crate::data::feed_sources::REDACTED`] marker and offers to remove the pair. Keeping
/// the values out of the inputs is what makes editing safe without a "reveal" affordance.
fn market_stored_header_rows(state: Entity<MarketUiState>, cx: &App) -> AnyElement {
    use crate::data::feed_sources::REDACTED;

    let text_muted = cx.theme().muted_foreground;
    let names: Vec<String> = state
        .read(cx)
        .stored_headers
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let mut column = v_flex().w_full().min_w_0().gap(px(6.));
    for (index, name) in names.into_iter().enumerate() {
        let remove_state = state.clone();
        column = column.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_family("monospace")
                        .text_color(cx.theme().foreground)
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(text_muted)
                        .child(REDACTED),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "feed-header-stored-remove-{index}"
                    )))
                    .small()
                    .outline()
                    .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                    .tooltip("Remove header")
                    .on_click(move |_, _, cx| {
                        remove_state.update(cx, |state, _| {
                            if index < state.stored_headers.len() {
                                state.stored_headers.remove(index);
                            }
                        });
                        cx.refresh_windows();
                    }),
                ),
        );
    }
    column.into_any_element()
}

/// One per-channel REST endpoint field, labelled with the channel it feeds.
fn market_rest_rows(state: Entity<MarketUiState>, cx: &App) -> AnyElement {
    use crate::data::feed_sources::FeedChannel;

    let inputs: [Option<Entity<gpui_component::input::InputState>>; 4] =
        std::array::from_fn(|index| {
            state
                .read(cx)
                .rest_inputs
                .get(index)
                .and_then(|input| input.as_ref())
                .map(|input| input.input.clone())
        });
    let mut column = v_flex().w_full().min_w_0().gap(px(6.));
    for (index, channel) in FeedChannel::ALL.into_iter().enumerate() {
        let Some(input) = inputs[index].clone() else {
            continue;
        };
        column = column.child(market_form_row(
            match channel {
                FeedChannel::Ticker => "Ticker URL",
                FeedChannel::Trades => "Trades URL",
                FeedChannel::Orderbook => "Book URL",
                FeedChannel::Ohlcv => "Candles URL",
            },
            div()
                .w_full()
                .min_w_0()
                .child(gpui_component::input::Input::new(&input).small()),
            cx,
        ));
    }
    column.into_any_element()
}

/// True when the form offers the vendor dataset.
///
/// The dataset is what a Databento subscribe frame names; every other format's frames do
/// not carry one, so the row appears for that format alone rather than offering a value
/// nothing reads.
fn dataset_row_visible(format: PayloadFormat) -> bool {
    format == PayloadFormat::Databento
}

/// The inline "Add data source" form.
///
/// It sits inside the same section as the list, directly under the rows, so adding reads
/// as an action on that list rather than as a second card competing with it. The same form
/// edits an existing feed: the row's Edit button prefills it and the save writes back
/// through the registry instead of appending.
fn market_add_form(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    state: Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    let (kind, error, editing, advanced) = {
        let ui = state.read(cx);
        (
            ui.add_kind,
            ui.error.clone(),
            ui.editing.clone(),
            ui.advanced,
        )
    };
    let format = state.read(cx).format;

    // Colours are copied out of the theme: the header rows below need `&mut App`.
    let foreground = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let surface = cx.theme().muted;
    let danger = cx.theme().danger;

    let mut form = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .p(px(14.))
        .rounded(px(6.))
        .bg(surface)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(foreground)
                .child(match &editing {
                    Some(id) => format!("Edit feed `{id}`"),
                    None => "Add data source".to_string(),
                }),
        );

    if editing.is_some() {
        // A feed keeps its transport: the type decides which URL schemes are valid, so
        // changing it would be changing the source, not editing it.
        form = form.child(market_form_row(
            "Type",
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(market_pill(kind.label(), MarketBadge::Row, cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Transport is fixed while editing."),
                ),
            cx,
        ));
    } else {
        let kind_state = state.clone();
        let mut kind_chips = Vec::new();
        for value in AddSourceKind::ALL {
            let chip_state = kind_state.clone();
            kind_chips.push(market_choice(
                SharedString::from(format!("add-source-kind-{}", value.as_str())),
                value.label(),
                kind == value,
                move |_, cx| {
                    chip_state.update(cx, |state, _| {
                        state.add_kind = value;
                        state.error = None;
                    });
                    cx.refresh_windows();
                },
            ));
        }
        form = form.child(market_form_row("Type", market_choice_row(kind_chips), cx));
    }
    form = form.child(market_form_note(
        "Transport says how the feed is reached; the Format below says what it emits. \
         Saved to feeds.json, a file you own.",
        cx,
    ));

    // The format is what the endpoint *says*, an independent choice from how it is
    // reached: the same socket can carry native frames or a vendor's own protocol.
    let format_state = state.clone();
    let mut format_chips = Vec::new();
    for value in PayloadFormat::ALL {
        let chip_state = format_state.clone();
        format_chips.push(market_choice(
            SharedString::from(format!("add-feed-format-{}", value.as_str())),
            value.as_str(),
            format == value,
            move |_, cx| {
                chip_state.update(cx, |state, _| {
                    state.format = value;
                    state.error = None;
                });
                cx.refresh_windows();
            },
        ));
    }
    form = form.child(market_form_row(
        "Format",
        market_choice_row(format_chips),
        cx,
    ));
    form = form.child(market_form_note(format.description(), cx));

    let (label_input, url_input, poll_input, stored_headers) = {
        let ui = state.read(cx);
        (
            ui.label_input.as_ref().map(|input| input.input.clone()),
            ui.url_input.as_ref().map(|input| input.input.clone()),
            ui.poll_input.as_ref().map(|input| input.input.clone()),
            ui.stored_headers.len(),
        )
    };

    let (Some(label_input), Some(url_input), Some(poll_input)) =
        (label_input, url_input, poll_input)
    else {
        // The controls are created when the form is opened, so this cannot
        // normally happen; say so rather than rendering an empty box.
        return market_feedback_banner(
            true,
            "Reopen the data source form to continue editing.".to_string(),
            cx,
        );
    };

    form = form.child(market_form_row(
        "Label",
        div()
            .w_full()
            .min_w_0()
            .max_w(px(320.))
            .child(gpui_component::input::Input::new(&label_input).small()),
        cx,
    ));

    form = form.child(market_form_row(
        "URL",
        div()
            .w_full()
            .min_w_0()
            .child(gpui_component::input::Input::new(&url_input).small()),
        cx,
    ));
    form = form.child(market_form_note(
        match kind {
            AddSourceKind::RestFeed => {
                "Any http(s) endpoint. It is the template for every ticked channel \
                     unless Advanced names a different one; use {exchange}, {symbol}, \
                     {timeframe}, {limit} and {apikey}."
            }
            _ => "Any ws(s) socket. Every ticked channel arrives on it.",
        },
        cx,
    ));

    let symbol_input = state
        .read(cx)
        .symbol_input
        .as_ref()
        .map(|input| input.input.clone());
    if let Some(symbol_input) = symbol_input {
        form = form.child(market_form_row(
            "Vendor symbol",
            div()
                .w_full()
                .min_w_0()
                .max_w(px(320.))
                .child(gpui_component::input::Input::new(&symbol_input).small()),
            cx,
        ));
        form = form.child(market_form_note(
            "How this vendor spells the pair. `{symbol}` is the pane's pair \
                 (BTC/USDT); empty keeps the format's default — Polygon's X:BTC-USD, \
                 or the pair itself.",
            cx,
        ));
    }

    // Databento names a dataset in its subscribe frame; no other format reads one, so
    // the row is offered for that format alone instead of sitting empty on every feed.
    if dataset_row_visible(format) {
        let dataset_input = state
            .read(cx)
            .dataset_input
            .as_ref()
            .map(|input| input.input.clone());
        if let Some(dataset_input) = dataset_input {
            form = form.child(market_form_row(
                "Dataset",
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(320.))
                    .child(gpui_component::input::Input::new(&dataset_input).small()),
                cx,
            ));
            form = form.child(market_form_note(
                "The dataset this vendor's subscribe frame names, e.g. GLBX.MDP3. \
                     Empty leaves the key out of the frame.",
                cx,
            ));
        }
    }

    let flags = state.read(cx).channels;
    let channels_state = state.clone();
    let mut channel_chips = Vec::new();
    for (index, name) in ["Ticker", "Trades", "Orderbook", "Candles"]
        .into_iter()
        .enumerate()
    {
        let selected = flags[index];
        let chip_state = channels_state.clone();
        channel_chips.push(
            market_choice(
                SharedString::from(format!("add-feed-channel-{index}")),
                name,
                selected,
                move |_, cx| {
                    chip_state.update(cx, |state, _| {
                        state.channels[index] = !selected;
                    });
                    cx.refresh_windows();
                },
            )
            // The tick keeps selection readable without relying on colour; the
            // slot is always reserved so a toggle never reflows the row.
            .child(market_chip_tick(selected, cx)),
        );
    }
    form = form.child(market_form_row(
        "Channels",
        market_choice_row(channel_chips),
        cx,
    ));

    form = form.child(market_form_row(
        "Poll (ms)",
        div()
            .w(px(160.))
            .flex_shrink_0()
            .child(gpui_component::input::Input::new(&poll_input).small()),
        cx,
    ));
    form = form.child(market_form_note(
        "Empty keeps the per-channel cadence (2–4 s).",
        cx,
    ));

    if stored_headers > 0 {
        form = form.child(market_form_row(
            "Saved headers",
            market_stored_header_rows(state.clone(), cx),
            cx,
        ));
    }
    let headers_state = state.clone();
    form = form.child(market_form_row(
        "Headers",
        market_header_rows(headers_state, cx),
        cx,
    ));
    form = form.child(market_form_note(
        "Stored in feeds.json only, never logged, and shown here as <redacted>.",
        cx,
    ));

    // Advanced: a different endpoint per channel. Closed by default, because the
    // common feed is one socket or one host with a path per channel.
    let advanced_state = state.clone();
    form = form.child(market_form_row(
        "Advanced",
        market_choice_row(vec![
            market_choice(
                SharedString::from("feed-advanced-toggle"),
                match advanced {
                    true => "Per-channel URLs",
                    false => "Per-channel URLs (optional)",
                },
                advanced,
                move |_, cx| {
                    advanced_state.update(cx, |state, _| state.advanced = !state.advanced);
                    cx.refresh_windows();
                },
            )
            .child(market_chip_tick(advanced, cx)),
        ]),
        cx,
    ));
    if advanced {
        let rest_state = state.clone();
        form = form.child(market_rest_rows(rest_state, cx));
        form = form.child(market_form_note(
            "Leave a field empty to use the URL above. A REST feed fills one \
                 template per ticked channel; a socket feed still reads candles here \
                 for chart history. Use {apikey} for a key that belongs in the URL.",
            cx,
        ));
        if format == PayloadFormat::Mapped {
            let mapping_input = state
                .read(cx)
                .mapping_input
                .as_ref()
                .map(|input| input.input.clone());
            if let Some(mapping_input) = mapping_input {
                form = form.child(market_form_row(
                    "Mapping",
                    div()
                        .w_full()
                        .min_w_0()
                        .child(gpui_component::input::Input::new(&mapping_input).small()),
                    cx,
                ));
                form = form.child(market_form_note(
                    "JSON paths for this vendor: rows, envelope, o/h/l/c/v, \
                         price/amount/side/timestamp/trade_id, bids/asks and the level \
                         shape. Only what differs from the defaults needs to be here.",
                    cx,
                ));
            }
        }
    }

    if let Some(error) = error {
        form = form.child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(6.))
                .p(px(8.))
                .rounded(px(4.))
                .bg(danger.opacity(0.12))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(12.))
                        .flex_shrink_0()
                        .text_color(danger),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(danger)
                        .child(error),
                ),
        );
    }

    let save_state = state.clone();
    let save_settings = settings.clone();
    let save_cloud = cloud.clone();
    let cancel_state = state.clone();
    form.child(
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .flex_wrap()
            .child(
                Button::new("cancel-market-source")
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::Close))
                    .label("Cancel")
                    .on_click(move |_, _, cx| {
                        cancel_state.update(cx, |state, _| {
                            state.adding = false;
                            state.reset_form();
                        });
                        cx.refresh_windows();
                    }),
            )
            .child(
                Button::new("save-market-source")
                    .small()
                    .primary()
                    .icon(Icon::new(IconName::Check))
                    .label("Save")
                    .on_click(move |_, _, cx| {
                        save_source(&save_settings, &save_state, &save_cloud, cx);
                    }),
            ),
    )
    .into_any_element()
}

/// The external-source section: its header and Add action, the rows, the empty state,
/// and the inline form when it is open.
fn external_sources_section(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    state: Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    use crate::data::feed_sources;
    use crate::data::local_market::{self, MarketSource};

    let theme = cx.theme();
    let border = theme.border;
    let text_primary = theme.foreground;
    let text_muted = theme.muted_foreground;

    let (adding, feedback) = {
        let ui = state.read(cx);
        (ui.adding, ui.feedback.clone())
    };

    let effective = local_market::source_preference();
    let registry = feed_sources::registry();
    let active_feed = match &effective.value {
        MarketSource::Feed(id) => Some(id.clone()),
        _ => None,
    };

    let add_state = state.clone();
    let header = h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .flex_wrap()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_primary)
                        .child("Data sources"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(text_muted)
                        .child("Everything here was added by you. Empty is normal."),
                ),
        )
        .when(!adding, |row| {
            row.child(
                Button::new("add-market-source")
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::Plus))
                    .label("Add data source")
                    .on_click(move |_, window, cx| {
                        add_state.update(cx, |state, cx| state.open(window, cx));
                        cx.refresh_windows();
                    }),
            )
        });

    let mut section = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.))
        .pt(px(14.))
        .border_t_1()
        .border_color(border)
        .child(header);

    if let Some((is_error, message)) = feedback {
        section = section.child(market_feedback_banner(is_error, message, cx));
    }

    for feed in registry.feeds() {
        let mut detail = format!("`{}` · ", feed.id);
        let channels: Vec<&str> = feed
            .channels
            .iter()
            .map(|channel| channel.as_str())
            .collect();
        detail.push_str(&channels.join(", "));
        if let Some(ms) = feed.poll_ms {
            detail.push_str(&format!(" · {ms} ms poll"));
        }
        for (name, _) in feed.header_pairs() {
            // Header values are secrets: the list shows the name and the marker, never
            // the value, exactly like every log line.
            detail.push_str(&format!(" · {name}: {}", feed_sources::REDACTED));
        }
        section = section.child(market_source_entry(
            SourceRow {
                label: feed.label.clone(),
                kind: feed_kind_label(feed.kind).to_string(),
                format: feed.format.as_str().to_string(),
                url: feed.url.clone(),
                detail,
                value: feed_source_value(&feed.id),
                feed_id: Some(feed.id.clone()),
            },
            active_feed.as_deref() == Some(feed.id.as_str()),
            &settings,
            &cloud,
            &state,
            cx,
        ));
    }

    if registry.is_empty() && !adding {
        section = section.child(market_empty_state(cx));
    }

    // Said once for the whole list: a row's badge names the payload format it decodes,
    // and the five formats are what the link documents.
    section = section.child(market_format_note(cx));

    if adding {
        section = section.child(market_add_form(
            settings.clone(),
            cloud.clone(),
            state.clone(),
            cx,
        ));
    }

    section.into_any_element()
}

/// The one line under the list that says what a row's format is for.
fn market_format_note(cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child("Every source decodes one of five payload formats, named on its row —"),
        )
        .child(
            gpui_component::link::Link::new("feed-payload-format")
                .href("https://github.com/coin-watch/FinTer#custom-data-feeds")
                .text_xs()
                .child("README → Custom data feeds"),
        )
        .into_any_element()
}

/// The account backend as one row outside the Data sources list.
///
/// It has exactly one job: the API origin FinTer's account features use — sign-in,
/// credits, alerts and news. It carries no market data, and the row says so, because a
/// user re-pointing it must not expect candles to follow.
fn account_backend_entry(
    url: String,
    settings: &Entity<AppSettings>,
    cloud: &CloudSync,
    state: &Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let card_bg = theme.background;
    let text_primary = theme.foreground;
    let text_muted = theme.muted_foreground;

    let (editing, input) = {
        let ui = state.read(cx);
        (
            ui.editing_backend,
            ui.backend_input.as_ref().map(|input| input.input.clone()),
        )
    };

    let role = "Sign-in · credits · alerts · news · not a market-data source";

    let mut details = v_flex().flex_1().min_w_0().gap(px(2.)).child(
        h_flex()
            .min_w_0()
            .gap(px(6.))
            .items_center()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_primary)
                    .child("CoinWatch backend"),
            )
            .child(market_pill("Account", MarketBadge::Row, cx)),
    );

    if editing {
        if let Some(input) = input {
            details = details.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(gpui_component::input::Input::new(&input).small()),
                    ),
            );
        } else {
            details = details.child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_family("monospace")
                    .text_color(text_muted)
                    .child(url.clone()),
            );
        }
    } else {
        details = details.child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_family("monospace")
                .text_color(text_muted)
                .child(url.clone()),
        );
    }
    details = details.child(
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(text_muted)
            .child(role),
    );

    let mut actions = h_flex()
        .flex_shrink_0()
        .gap(px(6.))
        .items_center()
        .flex_wrap();

    if editing {
        let save_settings = settings.clone();
        let save_cloud = cloud.clone();
        let save_state = state.clone();
        actions = actions.child(
            Button::new("save-backend-url")
                .small()
                .primary()
                .label("Save")
                .on_click(move |_, _, cx| {
                    commit_backend_origin(&save_settings, &save_state, &save_cloud, cx);
                }),
        );
        let cancel_state = state.clone();
        actions = actions.child(
            Button::new("cancel-backend-url")
                .small()
                .ghost()
                .label("Cancel")
                .on_click(move |_, _, cx| {
                    cancel_state.update(cx, |state, _| state.editing_backend = false);
                    cx.refresh_windows();
                }),
        );
    } else {
        let edit_state = state.clone();
        let edit_url = url.clone();
        actions = actions.child(
            Button::new("edit-backend-url")
                .small()
                .outline()
                .label("Edit URL")
                .on_click(move |_, window, cx| {
                    let url = edit_url.clone();
                    edit_state.update(cx, |state, cx| {
                        state.editing_backend = true;
                        state.backend_url = url.clone().into();
                        state.backend_feedback = None;
                        state.ensure_inputs(window, cx);
                        state.sync_inputs(window, cx);
                    });
                    cx.refresh_windows();
                }),
        );
        let forget_settings = settings.clone();
        let forget_cloud = cloud.clone();
        let forget_state = state.clone();
        actions = actions.child(
            Button::new("forget-backend")
                .small()
                .outline()
                .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                .tooltip("Forget backend")
                .on_click(move |_, _, cx| {
                    // Clearing the origin leaves every other choice alone: it carried no
                    // market data, so no pane changes its source.
                    forget_settings.update(cx, |s, _| s.server_url = SharedString::default());
                    forget_cloud.commit(cx);
                    // The origin is gone, so the editor that was opened on it cannot
                    // stay on screen.
                    forget_state.update(cx, |state, _| {
                        state.editing_backend = false;
                        state.backend_feedback = Some((
                            false,
                            "Forgot the backend. Its URL is cleared from settings.".to_string(),
                        ));
                    });
                    cx.refresh_windows();
                }),
        );
    }

    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .flex_wrap()
        .p(px(10.))
        .rounded(px(6.))
        .bg(card_bg)
        .border_1()
        .border_color(border)
        .child(details)
        .child(actions)
        .into_any_element()
}

/// Whether the account backend gets a row.
///
/// It appears once an origin is stored and disappears when it is cleared — there is
/// nothing to edit or forget while there is no URL.
fn backend_row_visible(server_url: &str) -> bool {
    !server_url.trim().is_empty()
}

/// The account backend, in its own section of the page.
///
/// It is deliberately not one of the data sources: it carries sign-in, credits, alerts
/// and news, never a candle. A stored origin gets the editable row; an install with none
/// gets the button that opens the same editor, so the origin stays settable without
/// pretending to be a market-data choice.
fn account_backend_section(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    state: Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let text_primary = theme.foreground;
    let text_muted = theme.muted_foreground;

    let stored = settings.read(cx).server_url.trim().to_string();
    let (editing, feedback) = {
        let ui = state.read(cx);
        (ui.editing_backend, ui.backend_feedback.clone())
    };

    let mut section = v_flex().w_full().min_w_0().gap(px(8.)).child(
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_primary)
                    .child("Account backend"),
            )
            .child(div().text_xs().text_color(text_muted).child(
                "Sign-in, credits, alerts and news. It serves no market data — \
                             the data sources above own that.",
            )),
    );

    if let Some((is_error, message)) = feedback {
        section = section.child(market_feedback_banner(is_error, message, cx));
    }

    if backend_row_visible(&stored) || editing {
        section = section.child(account_backend_entry(stored, &settings, &cloud, &state, cx));
    } else {
        let add_state = state.clone();
        section = section.child(
            Button::new("set-backend-url")
                .small()
                .outline()
                .icon(Icon::new(IconName::Plus))
                .label("Set backend URL")
                .on_click(move |_, window, cx| {
                    add_state.update(cx, |state, cx| {
                        state.editing_backend = true;
                        state.backend_url = SharedString::default();
                        state.backend_feedback = None;
                        state.ensure_inputs(window, cx);
                        state.sync_inputs(window, cx);
                    });
                    cx.refresh_windows();
                }),
        );
    }

    section.into_any_element()
}

/// Delete a feed and reset the stored source if it was the selected one.
fn remove_market_feed(
    settings: &Entity<AppSettings>,
    state: &Entity<MarketUiState>,
    cloud: &CloudSync,
    id: String,
    cx: &mut App,
) {
    match crate::data::feed_sources::remove_feed(&id) {
        Ok(removed) => {
            let selected = settings.read(cx).market_source.to_string();
            let next = source_after_removing(&selected, &id);
            let reset = next != selected;
            if reset {
                settings.update(cx, |s, _| s.market_source = next.clone().into());
                cloud.commit(cx);
            }
            state.update(cx, |state, _| {
                state.feedback = Some((
                    false,
                    if reset {
                        format!(
                            "Removed feed `{id}`. Market data now comes from the venues through \
                             ccxt."
                        )
                    } else {
                        format!("Removed feed `{id}`.")
                    },
                ));
                if !removed {
                    state.feedback = Some((true, format!("Feed `{id}` was not in feeds.json.")));
                }
            });
        }
        Err(err) => state.update(cx, |state, _| {
            state.feedback = Some((true, format!("Could not remove feed `{id}`: {err}")));
        }),
    }
    cx.refresh_windows();
}

/// Validate and save whatever the inline form currently holds.
///
/// Three paths share one Save button because they share one form: an origin for the
/// backend, a new feed, or an edit of an existing one. Each one validates before it
/// touches a file or a setting, and reports its own outcome in the list above.
fn save_source(
    settings: &Entity<AppSettings>,
    state: &Entity<MarketUiState>,
    cloud: &CloudSync,
    cx: &mut App,
) {
    let editing = state.read(cx).editing.clone();
    let draft = match state.read(cx).draft(cx) {
        Ok(draft) => draft,
        Err(err) => {
            state.update(cx, |state, _| state.error = Some(err));
            cx.refresh_windows();
            return;
        }
    };
    let saved = match &editing {
        Some(id) => crate::data::feed_sources::update_feed(id, &draft)
            .map(|spec| (spec, format!("Saved feed `{id}`."))),
        None => crate::data::feed_sources::add_feed(&draft).map(|spec| {
            let message = format!("Added feed `{}` and selected it.", spec.label);
            (spec, message)
        }),
    };
    match saved {
        Ok((spec, message)) => {
            // A new feed becomes the source; an edit leaves the user's choice where it
            // was — editing a label is not a request to switch streams.
            if editing.is_none() {
                settings.update(cx, |s, _| {
                    s.market_source = feed_source_value(&spec.id).into();
                });
                cloud.commit(cx);
            }
            state.update(cx, |state, _| {
                state.adding = false;
                state.reset_form();
                state.feedback = Some((false, message));
            });
        }
        Err(err) => state.update(cx, |state, _| {
            state.error = Some(err);
        }),
    }
    cx.refresh_windows();
}

/// Write the account backend origin the row's editor holds.
///
/// The origin is validated like any other settings value, and saving it never touches
/// `market_source`: the backend carries sign-in, credits, alerts and news, and where
/// market data comes from is a separate choice made in the Data sources list.
fn commit_backend_origin(
    settings: &Entity<AppSettings>,
    state: &Entity<MarketUiState>,
    cloud: &CloudSync,
    cx: &mut App,
) {
    let raw = state.read(cx).backend_url.to_string();
    let Some(origin) = crate::data::client::normalize_api_origin(&raw) else {
        state.update(cx, |state, _| {
            state.backend_feedback = Some((
                true,
                "That is not an absolute http(s) origin — the backend needs a full URL like \
                 https://api.example.com."
                    .to_string(),
            ));
        });
        cx.refresh_windows();
        return;
    };
    settings.update(cx, |s, _| s.server_url = origin.clone().into());
    cloud.commit(cx);
    state.update(cx, |state, _| {
        state.editing_backend = false;
        state.backend_feedback = Some((false, format!("Backend URL set to `{origin}`.")));
    });
    cx.refresh_windows();
}

pub struct SettingsPage {
    settings: Entity<AppSettings>,
    committed: Entity<AppSettings>,
    cloud_sync_state: Entity<CloudSyncState>,
    on_change: OnChangeFn,
    on_channel_selected: OnChangeFn,
    api_management: Entity<ApiManagementView>,
    /// Edit/delete UI state for the connected AI provider.
    agent_provider: Entity<AgentProviderState>,
    /// Add-source form state for the Market Data rows.
    market: Entity<MarketUiState>,
    /// Live dashboard list used by the Tabs settings page.
    dashboards: Vec<(String, String)>,
}

impl SettingsPage {
    pub fn new(cx: &mut App) -> Self {
        Self {
            settings: cx.new(|_| AppSettings::default()),
            committed: cx.new(|_| AppSettings::default()),
            cloud_sync_state: cx.new(|_| CloudSyncState::default()),
            on_change: None,
            on_channel_selected: None,
            api_management: cx.new(|cx| ApiManagementView::new(cx)),
            agent_provider: cx.new(|_| AgentProviderState::default()),
            market: cx.new(|_| MarketUiState::default()),
            dashboards: Vec::new(),
        }
    }

    pub fn new_with_data(
        data: &SettingsData,
        profile: crate::data::tab_settings::TabProfile,
        cx: &mut App,
    ) -> Self {
        // The settings record is the source of truth for the market-data preference
        // until the page commits a change. Startup already applies it before any pane
        // is built; doing it again here keeps a page opened against a refreshed record
        // consistent with itself.
        apply_market_preference_from_record(data);
        Self {
            settings: cx.new(|_| AppSettings::from_settings_data(data, profile)),
            committed: cx.new(|_| AppSettings::from_settings_data(data, profile)),
            cloud_sync_state: cx.new(|_| CloudSyncState::default()),
            on_change: None,
            on_channel_selected: None,
            api_management: cx.new(|cx| ApiManagementView::new(cx)),
            agent_provider: cx.new(|_| AgentProviderState::default()),
            market: cx.new(|_| MarketUiState::default()),
            dashboards: Vec::new(),
        }
    }

    pub fn with_dashboards(mut self, dashboards: Vec<(String, String)>) -> Self {
        self.dashboards = dashboards;
        self
    }

    /// Refresh the dashboard list shown on the Tabs settings page.
    pub fn update_dashboards(&mut self, dashboards: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.dashboards = dashboards;
        cx.notify();
    }

    /// Read the local-only startup tab preference from the committed settings.
    pub fn tab_preferences(
        &self,
        cx: &App,
    ) -> (crate::data::tab_settings::StartupTabMode, Vec<String>) {
        let settings = self.committed.read(cx);
        (
            crate::data::tab_settings::StartupTabMode::from_value(&settings.startup_tabs_mode),
            settings.startup_tab_ids.clone(),
        )
    }

    pub fn with_on_change(mut self, callback: Arc<dyn Fn(&mut App) + Send + Sync>) -> Self {
        self.on_change = Some(callback);
        self
    }

    pub fn with_channel_selected(mut self, callback: Arc<dyn Fn(&mut App) + Send + Sync>) -> Self {
        self.on_channel_selected = Some(callback);
        self
    }

    pub fn settings(&self) -> &Entity<AppSettings> {
        &self.settings
    }

    pub fn get_settings_data(&self, cx: &App) -> SettingsData {
        self.committed.read(cx).to_settings_data()
    }

    fn build_settings(&self, cx: &App) -> Settings {
        let settings = self.settings.clone();
        let cloud = CloudSync {
            draft: self.settings.clone(),
            committed: self.committed.clone(),
            state: self.cloud_sync_state.clone(),
            on_change: self.on_change.clone(),
        };

        Settings::new("app-settings")
            .sidebar_width(px(260.))
            .page(self.build_appearance_page(settings.clone(), cloud.clone()))
            .page(self.build_network_page(settings.clone(), cloud.clone(), cx))
            .page(self.build_agent_page(settings.clone(), cx))
            .page(self.build_api_management_page(settings.clone()))
            .page(self.build_trading_page(settings.clone(), cloud.clone()))
            .page(self.build_alerts_page(settings.clone(), cloud.clone()))
            .page(self.build_performance_page(settings.clone(), cloud.clone()))
            .page(self.build_layout_page(settings.clone(), cloud.clone()))
            .page(self.build_tabs_page(settings.clone(), self.on_change.clone()))
            .page(self.build_updates_page(settings.clone(), cloud.clone()))
    }

    /// Save button for local-only settings: startup tab preferences are stored
    /// on this machine and never synced, so they still need an explicit save.
    fn save_tabs_section(&self, draft: Entity<AppSettings>, callback: OnChangeFn) -> SettingGroup {
        let committed = self.committed.clone();
        SettingGroup::new().item(SettingItem::render(move |_, _, _| {
            let draft = draft.clone();
            let committed = committed.clone();
            let callback = callback.clone();
            gpui_component::button::Button::new("save-tabs")
                .label("Save Section")
                .on_click(move |_, _, cx| {
                    let values = draft.read(cx).clone();
                    committed.update(cx, |saved, _| {
                        saved.startup_tabs_mode = values.startup_tabs_mode.clone();
                        saved.startup_tab_ids = values.startup_tab_ids.clone();
                    });
                    if let Some(cb) = &callback {
                        cb(cx);
                    }
                })
        }))
    }

    fn build_network_page(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
        cx: &App,
    ) -> SettingPage {
        SettingPage::new("Network & Server")
            .description(
                "Market data comes from the venue through ccxt, or from a feed you declare \
                 below. The CoinWatch backend is optional and carries no market data: it is \
                 there for sign-in, credits, alerts and news. Changes are saved \
                 automatically on this machine.",
            )
            .group(self.build_market_data_group(settings.clone(), cloud.clone(), cx))
            .group(self.build_account_backend_group(settings, cloud))
    }

    /// The "Account Backend" group: the one origin the account features call.
    ///
    /// It stays out of the Data sources list on purpose — that list is a list of market
    /// data, and an origin here never serves a candle.
    fn build_account_backend_group(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
    ) -> SettingGroup {
        let row_settings = settings;
        let row_cloud = cloud;
        let row_state = self.market.clone();
        SettingGroup::new()
            .title("Account Backend")
            .item(SettingItem::render(move |_, _, cx| {
                account_backend_section(
                    row_settings.clone(),
                    row_cloud.clone(),
                    row_state.clone(),
                    cx,
                )
            }))
    }

    /// The "Market Data" group: one status block, the transport choice, then the
    /// external sources that were added on top of the built-in venue source.
    fn build_market_data_group(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
        cx: &App,
    ) -> SettingGroup {
        use crate::data::feed_sources;
        use crate::data::local_market::{self, MarketSource};

        // What is in effect matters more than what is stored: a user who picked REST and
        // reads "WebSocket" must also be able to read why, so both the source and the
        // transport come from the market layer's resolved preference.
        let source = local_market::source_preference();
        let transport = local_market::transport_preference();
        let stored_source = normalise_market_source(Some(settings.read(cx).market_source.as_ref()));
        let registry = feed_sources::registry();
        let feed_spec = match &source.value {
            MarketSource::Feed(id) => registry.get(id),
            _ => None,
        };

        let source_label = market_source_label(&source.value);
        let route = market_route_summary(&source.value, transport.value, feed_spec);
        let hint = market_source_hint(&source.value, feed_spec);
        let state_label = market_source_state(source.origin);
        let badge = MarketBadge::for_origin(source.origin);

        // Every override is named once, in the status block. Repeating "the setting is
        // stored but not used" under each control is what made this page a mess.
        let mut notes = Vec::new();
        if let Some(note) = override_note(
            local_market::SOURCE_ENV,
            source.origin,
            source.env_value.as_deref(),
            "source",
        ) {
            notes.push(note);
        }
        if let Some(note) = override_note(
            crate::data::pro_stream::TRANSPORT_ENV,
            transport.origin,
            transport.env_value.as_deref(),
            "transport",
        ) {
            notes.push(note);
        }

        // The list only holds sources that were added, so the built-in one needs its own
        // way home; it lives on the status block that names the choice.
        let default_action =
            (stored_source != MARKET_SOURCE_LOCAL).then(|| (settings.clone(), cloud.clone()));

        let transport_note = match &source.value {
            MarketSource::Auto | MarketSource::Local => {
                "Applies to Local ccxt. A custom feed declares its own."
            }
            MarketSource::Feed(_) => "Stored, but unused while a declared feed serves market data.",
        };
        let effective_transport = Some(transport.value);

        let list_settings = settings.clone();
        let list_cloud = cloud.clone();
        let list_state = self.market.clone();
        let transport_settings = settings.clone();
        let transport_cloud = cloud.clone();

        let status = MarketStatus {
            label: source_label,
            route,
            hint,
            state_label,
            badge,
            notes,
            default_action,
        };

        SettingGroup::new()
            .title("Market Data")
            .item(SettingItem::render(move |_, _, cx| {
                market_status_block(status.clone(), cx)
            }))
            .item(
                SettingItem::new(
                    "Transport",
                    SettingField::render(move |_, _, _| {
                        market_transport_row(
                            transport_settings.clone(),
                            transport_cloud.clone(),
                            effective_transport,
                        )
                    }),
                )
                .description(transport_note),
            )
            .item(SettingItem::render(move |_, _, cx| {
                external_sources_section(
                    list_settings.clone(),
                    list_cloud.clone(),
                    list_state.clone(),
                    cx,
                )
            }))
    }

    fn build_agent_page(&self, settings: Entity<AppSettings>, cx: &App) -> SettingPage {
        let editing = self.agent_provider.read(cx).editing;

        let card_settings = settings.clone();
        let card_state = self.agent_provider.clone();
        let mut page = SettingPage::new("AI Agent")
            .description("Manage the AI provider connected to FinTer. Edit the endpoint or remove the connection. These values remain local and are never saved to the database.")
            .group(
                SettingGroup::new()
                    .title("Connected AI APIs")
                    .item(SettingItem::render(move |_, _, cx| {
                        connected_ai_providers(card_settings.clone(), card_state.clone(), cx)
                    })),
            );

        if editing {
            let url_settings = settings.clone();
            let key_settings = settings.clone();
            let save_settings = settings.clone();
            let save_state = self.agent_provider.clone();
            let cancel_settings = settings.clone();
            let cancel_state = self.agent_provider.clone();

            page = page.group(
                SettingGroup::new()
                    .title("Provider")
                    .item(SettingItem::new(
                        "Base URL",
                        SettingField::input(
                            {
                                let s = url_settings.clone();
                                move |cx| s.read(cx).agent_base_url.clone()
                            },
                            {
                                let s = url_settings.clone();
                                move |v, cx| s.update(cx, |x, _| x.agent_base_url = v)
                            },
                        ),
                    ))
                    .item(
                        SettingItem::new(
                            "API Key",
                            SettingField::input(
                                {
                                    let s = key_settings.clone();
                                    move |cx| s.read(cx).agent_api_key.clone()
                                },
                                {
                                    let s = key_settings.clone();
                                    move |v, cx| s.update(cx, |x, _| x.agent_api_key = v)
                                },
                            ),
                        )
                        .description(
                            "Saved only on this machine; never sent to the FinTer database.",
                        ),
                    )
                    .item(SettingItem::render(move |_, _, _cx| {
                        let save_settings = save_settings.clone();
                        let save_state = save_state.clone();
                        let cancel_settings = cancel_settings.clone();
                        let cancel_state = cancel_state.clone();

                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_end()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(
                                Button::new("cancel-agent-settings")
                                    .outline()
                                    .icon(Icon::new(IconName::Close))
                                    .tooltip("Cancel")
                                    .on_click(move |_, _, cx| {
                                        reload_agent_draft(&cancel_settings, cx);
                                        cancel_state.update(cx, |state, _| {
                                            state.editing = false;
                                            state.delete_confirm = false;
                                            state.feedback = None;
                                        });
                                        cx.refresh_windows();
                                    }),
                            )
                            .child(
                                Button::new("save-agent-settings")
                                    .primary()
                                    .icon(Icon::new(IconName::Check))
                                    .tooltip("Save AI provider")
                                    .on_click(move |_, _, cx| {
                                        let config = {
                                            let values = save_settings.read(cx);
                                            crate::data::agent::LocalConfig {
                                                base_url: values.agent_base_url.to_string(),
                                                api_key: values.agent_api_key.to_string(),
                                                // Preserve the model chosen in the Agent
                                                // panel; this page only edits the
                                                // endpoint and key.
                                                model: resolved_agent_config().model,
                                            }
                                        };

                                        match crate::data::agent::save_provider_config(&config) {
                                            Ok(()) => {
                                                // SAFETY: GPUI mutates this process
                                                // environment on its UI thread.
                                                unsafe {
                                                    std::env::set_var(
                                                        "FINTER_AI_BASE_URL",
                                                        &config.base_url,
                                                    );
                                                    std::env::set_var(
                                                        "FINTER_AI_API_KEY",
                                                        &config.api_key,
                                                    );
                                                }
                                                save_state.update(cx, |state, _| {
                                                    state.editing = false;
                                                    state.delete_confirm = false;
                                                    state.feedback = Some((
                                                        false,
                                                        "AI provider saved.".to_string(),
                                                    ));
                                                });
                                            }
                                            Err(error) => {
                                                tracing::error!(
                                                    ?error,
                                                    "Failed to save local Agent settings"
                                                );
                                                save_state.update(cx, |state, _| {
                                                    state.feedback = Some((
                                                        true,
                                                        format!(
                                                            "Could not save AI provider: {error}"
                                                        ),
                                                    ));
                                                });
                                            }
                                        }
                                        cx.refresh_windows();
                                    }),
                            )
                    })),
            );
        }

        page
    }

    fn build_api_management_page(&self, _settings: Entity<AppSettings>) -> SettingPage {
        let view = self.api_management.clone();
        // The API management view manages its own card layout, so it is rendered
        // as a single full-width custom item inside a plain (unpadded) group.
        // Keeping the group borderless avoids nesting the view's cards inside a
        // second frame, which wastes horizontal space on narrow panels.
        SettingPage::new("APIs Management")
            .description("Configure and manage local exchange API keys. Stored only on this machine with 0600 permissions.")
            .group(
                SettingGroup::new().item(SettingItem::render(move |_, _, _| {
                    gpui_component::v_flex().w_full().min_w_0().child(view.clone())
                })),
            )
    }

    fn build_appearance_page(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
    ) -> SettingPage {
        let settings_clone = settings.clone();
        let settings_clone2 = settings.clone();

        SettingPage::new("Theme & Appearance")
            .description("Customize the look and feel of your trading environment. Changes are saved automatically.")
            .default_open(true)
            .group(
                SettingGroup::new()
                    .title("Theme")
                    .item(
                        SettingItem::new(
                            "Theme",
                            SettingField::dropdown(
                                theme::get_theme_names()
                                    .iter()
                                    .map(|name| {
                                        let display_name =
                                            name.chars().next().unwrap().to_uppercase().to_string()
                                                + &name[1..];
                                        (
                                            SharedString::from(*name),
                                            SharedString::from(display_name),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).theme.clone()
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value: SharedString, cx| {
                                        let dark_mode = settings.read(cx).dark_mode;
                                        settings.update(cx, |s, _| s.theme = value.clone());
                                        // Preview the theme immediately; the
                                        // debounced sync persists it.
                                        crate::data::theme::apply_theme(&value, dark_mode, cx);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(SharedString::from("corporate")),
                        )
                        .description("Select your preferred color theme"),
                    )
                    .item(
                        SettingItem::new(
                            "Dark Mode",
                            SettingField::switch(
                                {
                                    let settings = settings_clone.clone();
                                    move |cx| settings.read(cx).dark_mode
                                },
                                {
                                    let settings = settings_clone.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        let theme_name = settings.read(cx).theme.clone();
                                        settings.update(cx, |s, _| s.dark_mode = value);
                                        crate::data::theme::apply_theme(&theme_name, value, cx);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Toggle between dark and light mode"),
                    )
                    .item(
                        SettingItem::new(
                            "Enable Animations",
                            SettingField::switch(
                                {
                                    let settings = settings_clone2.clone();
                                    move |cx| settings.read(cx).enable_animations
                                },
                                {
                                    let settings = settings_clone2.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.enable_animations = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Enable smooth UI animations"),
                    ),
            )
    }

    fn build_trading_page(&self, settings: Entity<AppSettings>, cloud: CloudSync) -> SettingPage {
        let settings_clone = settings.clone();
        let exchange_options: Vec<(SharedString, SharedString)> =
            crate::data::gateway_registry::GatewayRegistry::global()
                .exchange_infos()
                .into_iter()
                .map(|info| (info.id.into(), info.label.into()))
                .collect();

        SettingPage::new("Trading & Exchange")
            .description(
                "Configure your default trading preferences. Changes are saved automatically.",
            )
            .group(
                SettingGroup::new()
                    .title("Exchange Settings")
                    .item(
                        SettingItem::new(
                            "Default Exchange",
                            SettingField::dropdown(
                                exchange_options,
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).default_exchange.clone()
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value: SharedString, cx| {
                                        settings.update(cx, |s, _| s.default_exchange = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(SharedString::from("binance")),
                        )
                        .description("Select your primary trading exchange"),
                    )
                    .item(
                        SettingItem::new(
                            "Default Trading Pair",
                            SettingField::input(
                                {
                                    let settings = settings_clone.clone();
                                    move |cx| settings.read(cx).default_trading_pair.clone()
                                },
                                {
                                    let settings = settings_clone.clone();
                                    let cloud = cloud.clone();
                                    move |value: SharedString, cx| {
                                        settings.update(cx, |s, _| s.default_trading_pair = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(SharedString::from("BTC/USDT")),
                        )
                        .description("Default symbol to load on startup"),
                    ),
            )
    }

    fn build_alerts_page(&self, settings: Entity<AppSettings>, cloud: CloudSync) -> SettingPage {
        let settings_clone2 = settings.clone();
        let settings_clone3 = settings.clone();

        SettingPage::new("Alerts & Notifications")
            .description("Manage your trading alerts and notification preferences. Changes are saved automatically.")
            .group(
                SettingGroup::new()
                    .title("Price Alerts")
                    .item(
                        SettingItem::new(
                            "Enable Price Alerts",
                            SettingField::switch(
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).enable_price_alerts
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.enable_price_alerts = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Get notified when price targets are hit"),
                    )
                    .item(
                        SettingItem::new(
                            "Sound Alerts",
                            SettingField::switch(
                                {
                                    let settings = settings_clone2.clone();
                                    move |cx| settings.read(cx).enable_sound_alerts
                                },
                                {
                                    let settings = settings_clone2.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.enable_sound_alerts = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Play sound when alerts trigger"),
                    ),
            )
            .group(
                SettingGroup::new().title("System Notifications").item(
                    SettingItem::new(
                        "Desktop Notifications",
                        SettingField::switch(
                            {
                                let settings = settings_clone3.clone();
                                move |cx| settings.read(cx).enable_desktop_notifications
                            },
                            {
                                let settings = settings_clone3.clone();
                                let cloud = cloud.clone();
                                move |value, cx| {
                                    settings.update(cx, |s, _| {
                                        s.enable_desktop_notifications = value
                                    });
                                    cloud.commit(cx);
                                }
                            },
                        )
                        .default_value(true),
                    )
                    .description("Show system notifications for alerts"),
                ),
            )
    }

    fn build_performance_page(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
    ) -> SettingPage {
        let settings_clone = settings.clone();

        SettingPage::new("Performance")
            .description("Optimize performance for your system capabilities. Changes are saved automatically.")
            .group(
                SettingGroup::new()
                    .title("Rendering")
                    .item(
                        SettingItem::new(
                            "Max FPS",
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 30.0,
                                    max: 120.0,
                                    step: 10.0,
                                },
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).max_fps
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.max_fps = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(60.0),
                        )
                        .description("Maximum frames per second (30-120)"),
                    )
                    .item(
                        SettingItem::new(
                            "Data Update Frequency (ms)",
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 50.0,
                                    max: 1000.0,
                                    step: 50.0,
                                },
                                {
                                    let settings = settings_clone.clone();
                                    move |cx| settings.read(cx).data_update_frequency
                                },
                                {
                                    let settings = settings_clone.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.data_update_frequency = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(100.0),
                        )
                        .description("How often to refresh market data (50-1000ms)"),
                    ),
            )
    }

    fn build_layout_page(&self, settings: Entity<AppSettings>, cloud: CloudSync) -> SettingPage {
        SettingPage::new("Layout Management")
            .description("Save and restore your panel layouts. Changes are saved automatically.")
            .group(
                SettingGroup::new()
                    .title("Layout & Formatting")
                    .item(
                        SettingItem::new(
                            "Sync Dashboard Tabs",
                            SettingField::switch(
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).sync_dashboard_tabs
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.sync_dashboard_tabs = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Automatically sync layout changes across all open tabs"),
                    )
                    .item(
                        SettingItem::new(
                            "Default Timezone",
                            SettingField::combobox(
                                finter_timezones(),
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).default_timezone.clone()
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.default_timezone = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value("UTC"),
                        )
                        .description("Used for timestamp displays on charts"),
                    )
                    .item(
                        SettingItem::new(
                            "Auto-Save Dashboard",
                            SettingField::switch(
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).auto_save_dashboard
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.auto_save_dashboard = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Automatically save dashboard changes on exit"),
                    ),
            )
    }

    fn build_tabs_page(&self, settings: Entity<AppSettings>, on_change: OnChangeFn) -> SettingPage {
        let mode_settings = settings.clone();
        let dashboard_settings = settings.clone();
        let dashboards = self.dashboards.clone();

        SettingPage::new("Tabs")
            .description("Choose which dashboard tabs open when FinTer starts. These preferences are stored locally on this machine, are never synced to your account, and require Save Section to apply.")
            .group(
                SettingGroup::new()
                    .title("Startup behavior")
                    .item(
                        SettingItem::new(
                            "Tabs on startup",
                            SettingField::dropdown(
                                vec![
                                    ("restore".into(), "Restore last session".into()),
                                    ("all".into(), "Open all dashboards".into()),
                                    ("empty".into(), "Start as empty".into()),
                                    ("selected".into(), "Open selected dashboards".into()),
                                ],
                                {
                                    let settings = mode_settings.clone();
                                    move |cx| settings.read(cx).startup_tabs_mode.clone()
                                },
                                {
                                    let settings = mode_settings.clone();
                                    move |value: SharedString, cx| {
                                        settings.update(cx, |saved, _| {
                                            saved.startup_tabs_mode = value;
                                        });
                                        cx.refresh_windows();
                                    }
                                },
                            )
                            .default_value(SharedString::from("restore")),
                        )
                        .description("Restore reopens the tabs you had open last time. Open all shows every dashboard. Start as empty opens no tabs. Selected uses the dashboards chosen below."),
                    )
                    .item(
                        SettingItem::new(
                            "Dashboards to open",
                            SettingField::render(move |options, _, cx| {
                                dashboard_multi_select(
                                    dashboard_settings.clone(),
                                    dashboards.clone(),
                                    options,
                                    cx,
                                )
                            }),
                        )
                        .description("Choose multiple dashboards. Used when startup behavior is set to \"Open selected dashboards\"."),
                    ),
            )
            .group(self.save_tabs_section(settings.clone(), on_change.clone()))
    }

    fn build_updates_page(&self, settings: Entity<AppSettings>, cloud: CloudSync) -> SettingPage {
        SettingPage::new("Updates")
            .description("Configure automatic updates and version information. Changes are saved automatically.")
            .group(
                SettingGroup::new()
                    .title(format!(
                        "Current Version: v{}",
                        crate::data::version::APP_VERSION
                    ))
                    .item(
                        SettingItem::new(
                            "Update Channel",
                            SettingField::render({
                                let settings = settings.clone();
                                let committed = self.committed.clone();
                                let on_channel_selected = self.on_channel_selected.clone();
                                move |_options, _, cx| {
                                    update_channel_selector(
                                        settings.clone(),
                                        committed.clone(),
                                        on_channel_selected.clone(),
                                        cx,
                                    )
                                }
                            }),
                        )
                        .description("Selecting a channel immediately checks that channel and installs its current version. Switching channels can upgrade or downgrade the app."),
                    )
                    .item(
                        SettingItem::new(
                            "Auto-Check for Updates",
                            SettingField::switch(
                                {
                                    let settings = settings.clone();
                                    move |cx| settings.read(cx).auto_check_updates
                                },
                                {
                                    let settings = settings.clone();
                                    let cloud = cloud.clone();
                                    move |value, cx| {
                                        settings.update(cx, |s, _| s.auto_check_updates = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(true),
                        )
                        .description("Automatically check for new versions every 24 hours"),
                    ),
            )
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_widget = self.build_settings(cx);

        div()
            .size_full()
            .bg(cx.theme().background)
            .child(settings_widget)
    }
}

#[cfg(test)]
mod tests {
    // Avoid `use super::*`: it re-exports `gpui::test` and shadows `#[test]`.
    use super::AppSettings;
    use super::{
        AddSourceKind, MARKET_SOURCE_LOCAL, MARKET_TRANSPORT_REST, MARKET_TRANSPORT_WS,
        PayloadFormat, agent_provider_name, mask_agent_key, move_startup_id_step,
        normalise_market_source, normalise_market_transport, override_note, reorder_startup_id,
        source_after_removing,
    };
    use crate::data::local_market::{MarketSource, PrefOrigin};

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn reorders_selected_startup_tabs_by_drag() {
        let mut order = ids(&["a", "b", "c"]);
        reorder_startup_id(&mut order, "c", "a");
        assert_eq!(order, ids(&["c", "a", "b"]));
        reorder_startup_id(&mut order, "c", "b");
        assert_eq!(order, ids(&["a", "c", "b"]));
        // Unknown ids and no-ops leave the order untouched.
        reorder_startup_id(&mut order, "missing", "a");
        reorder_startup_id(&mut order, "a", "a");
        assert_eq!(order, ids(&["a", "c", "b"]));
    }

    #[test]
    fn moves_selected_startup_tabs_stepwise() {
        let mut order = ids(&["a", "b", "c"]);
        move_startup_id_step(&mut order, "a", 1);
        assert_eq!(order, ids(&["b", "a", "c"]));
        move_startup_id_step(&mut order, "a", -1);
        assert_eq!(order, ids(&["a", "b", "c"]));
        // Clamped at the ends.
        move_startup_id_step(&mut order, "a", -1);
        assert_eq!(order, ids(&["a", "b", "c"]));
        move_startup_id_step(&mut order, "c", 1);
        assert_eq!(order, ids(&["a", "b", "c"]));
    }

    #[test]
    fn names_known_agent_providers() {
        assert_eq!(agent_provider_name("https://api.openai.com/v1"), "OPENAI");
        assert_eq!(
            agent_provider_name("https://openrouter.ai/api/v1"),
            "OPENROUTER"
        );
        assert_eq!(
            agent_provider_name("http://localhost:11434/v1"),
            "OLLAMA / LOCAL"
        );
        assert_eq!(
            agent_provider_name("https://api.groq.com/openai/v1"),
            "GROQ"
        );
        assert_eq!(
            agent_provider_name("https://cw-router.example.net/v1"),
            "CUSTOM"
        );
        assert_eq!(agent_provider_name(""), "CUSTOM");
    }

    #[test]
    fn masks_agent_keys() {
        assert_eq!(mask_agent_key(""), "Not configured");
        assert_eq!(mask_agent_key("short"), "••••••••");
        assert_eq!(mask_agent_key("sk-1234567890"), "sk-1••••••••7890");
    }

    #[test]
    fn a_settings_record_without_market_keys_means_local_and_websocket() {
        // Absent = the built-in default, which is what a guest record looks like.
        assert_eq!(normalise_market_source(None), MARKET_SOURCE_LOCAL);
        assert_eq!(normalise_market_source(Some("   ")), MARKET_SOURCE_LOCAL);
        assert_eq!(normalise_market_transport(None), MARKET_TRANSPORT_WS);
        assert_eq!(normalise_market_transport(Some("")), MARKET_TRANSPORT_WS);
    }

    #[test]
    fn stored_market_values_are_normalised_to_the_offered_vocabulary() {
        assert_eq!(normalise_market_source(Some("local")), MARKET_SOURCE_LOCAL);
        // `auto` is how the environment words the same choice.
        assert_eq!(normalise_market_source(Some("AUTO")), MARKET_SOURCE_LOCAL);
        // The retired backend value is not a source any more: a record written by a
        // build where it was one folds onto the venue rather than reaching the market
        // layer.
        assert_eq!(
            normalise_market_source(Some("gateway")),
            MARKET_SOURCE_LOCAL
        );
        assert_eq!(
            normalise_market_source(Some("feed:My-Feed")),
            "feed:my-feed"
        );
        // A value from a newer build must not leave the terminal without data.
        assert_eq!(
            normalise_market_source(Some("carrier-pigeon")),
            MARKET_SOURCE_LOCAL
        );
        assert_eq!(normalise_market_source(Some("feed:")), MARKET_SOURCE_LOCAL);

        assert_eq!(
            normalise_market_transport(Some("REST")),
            MARKET_TRANSPORT_REST
        );
        assert_eq!(normalise_market_transport(Some("ws")), MARKET_TRANSPORT_WS);
        assert_eq!(
            normalise_market_transport(Some("smoke-signal")),
            MARKET_TRANSPORT_WS
        );
    }

    #[test]
    fn removing_the_selected_feed_resets_the_source_to_local() {
        // The selected feed goes: the stored source must follow, or every pane would
        // point at a feed the file no longer lists.
        assert_eq!(
            source_after_removing("feed:my-feed", "my-feed"),
            MARKET_SOURCE_LOCAL
        );
        assert_eq!(
            source_after_removing("feed:MY-FEED", "my-feed"),
            MARKET_SOURCE_LOCAL
        );
        // Removing some other feed leaves the selection alone.
        assert_eq!(source_after_removing("feed:other", "my-feed"), "feed:other");
        // The venue is never disturbed by a feed being removed.
        assert_eq!(
            source_after_removing(MARKET_SOURCE_LOCAL, "my-feed"),
            MARKET_SOURCE_LOCAL
        );
    }

    #[test]
    fn the_source_block_says_what_serves_the_panes_and_why() {
        use crate::data::local_market::TransportChoice;

        let local = MarketSource::Local;
        // The headline is a name; the state is the badge beside it and the delivery
        // method is the line under it, so nothing is said twice.
        assert_eq!(super::market_source_label(&local), "Local ccxt");
        assert!(super::market_source_hint(&local, None).contains("No backend, no account"));
        assert_eq!(
            super::market_source_label(&MarketSource::Feed("desk".to_string())),
            "Custom feed · desk"
        );

        // A feed is described by the format it decodes, in the same word the row badge,
        // the form's chips and `feeds.json` use — `native` included, because that is
        // what an entry without a `format` key is on.
        for format in PayloadFormat::ALL {
            let hint = super::feed_format_hint(format);
            assert!(
                hint.contains(&format!("`{}`", format.as_str())),
                "`{}` must be named in its own footnote, got `{hint}`",
                format.as_str()
            );
            assert!(hint.contains(format.description()));
        }
        // An id the file does not declare is named as such instead of by a format.
        let missing = super::market_source_hint(&MarketSource::Feed("gone".to_string()), None);
        assert!(missing.contains("not in feeds.json"), "got `{missing}`");
        for format in PayloadFormat::ALL {
            assert!(
                !missing.contains(format.as_str()),
                "a missing feed must not claim a format, got `{missing}`"
            );
        }

        // The badge names who chose the source that is in effect.
        assert_eq!(super::market_source_state(PrefOrigin::Default), "Default");
        assert_eq!(super::market_source_state(PrefOrigin::Settings), "Settings");
        assert_eq!(
            super::market_source_state(PrefOrigin::Environment),
            "Forced"
        );

        // The secondary line is the transport, in the same words as the control that
        // changes it, and a stale feed id is named rather than passed off as a socket.
        assert_eq!(
            super::market_route_summary(&local, TransportChoice::Ws, None),
            "WebSocket · venue via ccxt"
        );
        assert_eq!(
            super::market_route_summary(&local, TransportChoice::Rest, None),
            "REST polling · venue via ccxt"
        );
        assert_eq!(
            super::market_route_summary(
                &MarketSource::Feed("gone".to_string()),
                TransportChoice::Ws,
                None
            ),
            "Custom feed · not in feeds.json"
        );

        // An environment override is named, with the value that won.
        assert_eq!(
            override_note(
                "FINTER_MARKET_SOURCE",
                PrefOrigin::Environment,
                Some("local"),
                "source"
            ),
            Some(
                "Forced by FINTER_MARKET_SOURCE=local — the stored source is ignored.".to_string()
            )
        );
        // A stored or defaulted choice needs no excuse line.
        assert_eq!(
            override_note("FINTER_MARKET_SOURCE", PrefOrigin::Settings, None, "source"),
            None
        );
        assert_eq!(
            override_note("FINTER_MARKET_SOURCE", PrefOrigin::Default, None, "source"),
            None
        );
        // A bare variable is still named, with the field it outranks.
        assert_eq!(
            override_note(
                "FINTER_MARKET_TRANSPORT",
                PrefOrigin::Environment,
                None,
                "transport"
            ),
            Some(
                "Forced by FINTER_MARKET_TRANSPORT — the stored transport is ignored.".to_string()
            )
        );
    }

    #[test]
    fn market_settings_round_trip_through_the_shared_record_without_eating_keys() {
        use crate::data::models::SettingsData;

        // A record written by the web client: one shared key, one key this build has
        // never heard of.
        let raw = r#"{
            "marketSource": "feed:desk",
            "marketTransport": "rest",
            "theme": "gruvbox",
            "someFutureKey": {"nested": [1, 2, 3]}
        }"#;
        let data: SettingsData = serde_json::from_str(raw).expect("parse");
        assert_eq!(data.market_source.as_deref(), Some("feed:desk"));
        assert_eq!(data.market_transport.as_deref(), Some("rest"));
        assert!(data.additional.contains_key("someFutureKey"));

        let written = serde_json::to_value(&data).expect("serialise");
        assert_eq!(written["marketSource"], "feed:desk");
        assert_eq!(written["marketTransport"], "rest");
        assert_eq!(
            written["someFutureKey"]["nested"],
            serde_json::json!([1, 2, 3])
        );

        // A record from before this change has neither key, and a write adds them
        // without dropping anything else.
        let legacy: SettingsData = serde_json::from_str(r#"{"theme":"nord"}"#).expect("parse");
        assert_eq!(legacy.market_source, None);
        assert_eq!(legacy.market_transport, None);
        let written = serde_json::to_value(&legacy).expect("serialise");
        assert_eq!(written["theme"], "nord");
        assert!(written.get("marketSource").is_none() || written["marketSource"].is_null());
    }

    #[test]
    fn the_startup_path_applies_the_stored_market_preference() {
        use crate::data::feed_sources;
        use crate::data::local_market::{self, MarketRoute, TransportChoice};
        use crate::data::models::SettingsData;

        // The preference is process-wide, so this test serialises on the guard every
        // module shares (a private lock here would not exclude `local_market`'s own
        // preference test) and restores the default before returning.
        let _guard = crate::data::test_support::market_globals();
        if std::env::var(local_market::SOURCE_ENV).is_ok()
            || std::env::var(crate::data::pro_stream::TRANSPORT_ENV).is_ok()
        {
            // The environment outranks the record by design, and it is read once per
            // process; `local_market`'s precedence matrix covers that case purely.
            return;
        }

        // The exact call `MainView::start_restore` makes, and nothing else: no settings
        // page, no commit. Before this, the process would still be on the default and a
        // saved choice would be ignored until Settings was opened.
        local_market::apply_settings(None, None);
        assert_eq!(
            local_market::source_preference().value,
            MarketSource::Local,
            "the process starts on the built-in default"
        );

        // A record written where the CoinWatch backend served market data still names
        // it. The word is not a source any more: it folds onto the venue and the stored
        // transport is applied as usual, so an old record never leaves the panes with
        // nothing to read.
        let retired = SettingsData {
            market_source: Some("gateway".to_string()),
            market_transport: Some("rest".to_string()),
            ..SettingsData::default()
        };
        super::apply_market_preference_from_record(&retired);

        assert_eq!(local_market::source_preference().value, MarketSource::Local);
        assert_eq!(
            local_market::source_preference().origin,
            PrefOrigin::Settings
        );
        assert_eq!(local_market::route(), MarketRoute::Local);
        assert_eq!(
            local_market::transport_preference().value,
            TransportChoice::Rest
        );

        // A declared feed resolves to itself, so a pane built after startup streams the
        // feed the user added — not ccxt.
        feed_sources::with_test_feeds_file(|path| {
            std::fs::write(
                path,
                r#"{"feeds":[{"id":"desk","label":"Desk","kind":"ws",
                     "url":"wss://desk.example/stream","channels":["ticker"]}]}"#,
            )
            .expect("seed feed file");
            feed_sources::reload();

            let feed = SettingsData {
                market_source: Some("feed:desk".to_string()),
                ..SettingsData::default()
            };
            super::apply_market_preference_from_record(&feed);
            assert_eq!(
                local_market::source_preference().value,
                MarketSource::Feed("desk".to_string())
            );
            assert_eq!(local_market::route(), MarketRoute::Feed("desk".to_string()));

            // The next start where the file no longer lists it: the venue answers
            // rather than a source that cannot.
            std::fs::remove_file(path).expect("remove feed file");
            feed_sources::reload();
            super::apply_market_preference_from_record(&feed);
            assert_eq!(local_market::source_preference().value, MarketSource::Local);
        });

        // The editor state uses the same implementation: `apply_cloud_fields` on every
        // commit, and this method for anything that holds an `AppSettings`.
        let editor = AppSettings {
            market_source: "gateway".into(),
            market_transport: "rest".into(),
            ..AppSettings::default()
        };
        editor.apply_market_preference();
        assert_eq!(local_market::source_preference().value, MarketSource::Local);

        // A record written before this setting existed means the defaults — not
        // "whatever was applied last".
        super::apply_market_preference_from_record(&SettingsData::default());
        assert_eq!(local_market::source_preference().value, MarketSource::Local);
        assert_eq!(
            local_market::source_preference().origin,
            PrefOrigin::Default
        );
        assert_eq!(
            local_market::transport_preference().value,
            TransportChoice::Ws
        );
    }

    #[test]
    fn the_add_form_defaults_to_a_websocket_feed_and_every_channel() {
        use crate::data::feed_sources::FeedKind;

        let state = super::MarketUiState::default();
        // A socket feed leads the picker: it is what most declared feeds speak.
        assert_eq!(state.add_kind, AddSourceKind::WsFeed);
        assert_eq!(state.add_kind.feed_kind(), FeedKind::Ws);
        assert_eq!(state.channels, [true; 4]);
        assert_eq!(state.selected_channels().len(), 4);
        // Nothing is pre-filled, so an abandoned form cannot invent a feed.
        assert!(state.label.is_empty());
        assert!(state.url.is_empty());
        assert!(state.dataset.is_empty());
        assert!(
            state
                .rest
                .iter()
                .all(|override_url| override_url.is_empty())
        );
        assert!(!state.advanced);
        // The row is not an editor until the user opens one.
        assert!(!state.editing_backend);
        assert_eq!(state.editing, None);
    }

    #[test]
    fn the_type_picker_offers_both_feed_transports_and_nothing_else() {
        // The list is feeds only: the CoinWatch backend is not a market-data source, so
        // there is no third chip that would put candles on the account origin.
        let labels: Vec<&str> = AddSourceKind::ALL.iter().map(|kind| kind.label()).collect();
        assert_eq!(labels, vec!["WebSocket feed", "REST feed"]);
        // Every choice round-trips to the transport it builds and back, so editing a
        // feed reopens the form on the chip that wrote it.
        for kind in AddSourceKind::ALL {
            assert_eq!(AddSourceKind::for_feed_kind(kind.feed_kind()), kind);
        }
        // Element ids are distinct, or two chips would share a click target.
        let ids: Vec<&str> = AddSourceKind::ALL
            .iter()
            .map(|kind| kind.as_str())
            .collect();
        assert_eq!(ids, vec!["ws", "rest"]);
    }

    #[test]
    fn the_backend_row_exists_only_while_an_origin_is_stored() {
        assert!(!super::backend_row_visible(""));
        // Whitespace is not an origin: an empty field must not leave a dead row behind.
        assert!(!super::backend_row_visible("   "));
        assert!(super::backend_row_visible("https://api.example.com"));
        assert!(super::backend_row_visible(" http://127.0.0.1:8080 "));
    }

    #[test]
    fn the_account_backend_never_becomes_a_market_source() {
        // There is no market-source value that names the backend any more: the only
        // stored values this page writes are the venue and `feed:<id>`, so clearing the
        // account origin cannot leave a pane without a source.
        assert_eq!(super::feed_source_value("Desk"), "feed:Desk");
        assert_eq!(MARKET_SOURCE_LOCAL, "local");
        for stored in [
            "",
            "  ",
            "local",
            "auto",
            "gateway",
            "carrier-pigeon",
            "feed:",
        ] {
            let normalised = normalise_market_source(Some(stored));
            assert!(
                normalised == MARKET_SOURCE_LOCAL || normalised.starts_with("feed:"),
                "`{stored}` must normalise to the venue or a declared feed, got `{normalised}`"
            );
        }
        // The row that edits the account origin is the only thing gated on it.
        assert!(!super::backend_row_visible(""));
        assert!(super::backend_row_visible("https://api.example.com"));
    }

    #[test]
    fn a_feed_form_rejects_what_the_registry_would_reject() {
        use super::FeedFormValues;
        use crate::data::feed_sources::{FeedChannel, FeedKind};

        let form = |label: &'static str,
                    kind: FeedKind,
                    url: &'static str,
                    channels: Vec<FeedChannel>,
                    poll_ms: &'static str|
         -> FeedFormValues<'static> {
            FeedFormValues {
                label,
                kind,
                url,
                channels,
                poll_ms,
                headers: Vec::new(),
                rest: [""; 4],
                format: crate::data::normalize::PayloadFormat::Native,
                symbol: "",
                mapping_json: "",
                timeframe: std::collections::BTreeMap::new(),
                dataset: "",
            }
        };
        // `FeedDraft` has no `Debug` on purpose (it carries header secrets), so a rejected
        // form is unwrapped by hand.
        fn rejection(form: FeedFormValues<'_>) -> String {
            match super::feed_draft_from_form(form) {
                Ok(_) => panic!("the form should have been rejected"),
                Err(err) => err,
            }
        }

        assert_eq!(
            rejection(form(
                "   ",
                FeedKind::Ws,
                "wss://feed.example/stream",
                vec![FeedChannel::Ticker],
                "",
            )),
            "Give the feed a label so you can recognise it later."
        );
        assert_eq!(
            rejection(form(
                "Desk",
                FeedKind::Ws,
                "wss://feed.example/stream",
                Vec::new(),
                "",
            )),
            "Select at least one channel: ticker, trades, orderbook or ohlcv."
        );
        assert_eq!(
            rejection(form(
                "Desk",
                FeedKind::Ws,
                "wss://feed.example/stream",
                vec![FeedChannel::Ticker],
                "soon",
            )),
            "Poll interval `soon` is not a whole number of milliseconds."
        );
        // The transport decides which scheme is valid, and says so before a file is
        // touched: a socket URL is not a REST endpoint and vice versa.
        assert_eq!(
            rejection(form(
                "Desk",
                FeedKind::Ws,
                "  ",
                vec![FeedChannel::Ticker],
                ""
            )),
            "Give the feed a WebSocket URL (ws:// or wss://)."
        );
        assert_eq!(
            rejection(form(
                "Desk",
                FeedKind::Rest,
                "",
                vec![FeedChannel::Ticker],
                ""
            )),
            "Give the feed an endpoint URL (http:// or https://)."
        );
    }

    #[test]
    fn the_dataset_row_only_appears_for_databento() {
        // The row is gated on the format chip, not on whether some feed happens to have a
        // dataset: it is the Databento subscribe frame that names one.
        assert!(super::dataset_row_visible(PayloadFormat::Databento));
        let offered: Vec<&str> = PayloadFormat::ALL
            .iter()
            .filter(|format| super::dataset_row_visible(**format))
            .map(|format| format.as_str())
            .collect();
        assert_eq!(offered, vec!["databento"]);
    }

    #[test]
    fn a_feed_form_carries_per_channel_overrides_only_for_ticked_channels() {
        use super::{FeedFormValues, feed_draft_from_form};
        use crate::data::feed_sources::{FeedChannel, FeedKind};

        let draft = feed_draft_from_form(FeedFormValues {
            label: "Desk",
            kind: FeedKind::Rest,
            url: "https://feed.example/all?ex={exchange}",
            // Candles is not ticked, so its override is dropped rather than written for a
            // channel nothing will ever poll.
            channels: vec![
                FeedChannel::Ticker,
                FeedChannel::Trades,
                FeedChannel::Orderbook,
            ],
            poll_ms: "1000",
            headers: vec![("Authorization".to_string(), "Bearer t".to_string())],
            rest: [
                " https://ticker.example/one?sym={symbol} ",
                "",
                "https://book.example/depth",
                "https://candles.example/history",
            ],
            format: crate::data::normalize::PayloadFormat::Native,
            symbol: "",
            mapping_json: "",
            timeframe: std::collections::BTreeMap::new(),
            dataset: "",
        })
        .expect("valid form");

        assert_eq!(draft.kind, Some(FeedKind::Rest));
        assert_eq!(draft.poll_ms, Some(1000));
        assert_eq!(
            draft.rest.ticker.as_deref(),
            Some("https://ticker.example/one?sym={symbol}")
        );
        // Empty stays empty: the save falls back to the single URL for this channel.
        assert_eq!(draft.rest.trades, None);
        assert_eq!(
            draft.rest.orderbook.as_deref(),
            Some("https://book.example/depth")
        );
        assert_eq!(draft.rest.ohlcv, None);
        assert_eq!(draft.headers.len(), 1);
    }

    #[test]
    fn a_feed_form_carries_a_dataset_only_for_databento() {
        use super::{FeedFormValues, feed_draft_from_form};
        use crate::data::feed_sources::{FeedChannel, FeedKind};

        let form = |format: PayloadFormat,
                    dataset: &'static str,
                    mapping_json: &'static str|
         -> FeedFormValues<'static> {
            FeedFormValues {
                label: "Desk",
                kind: FeedKind::Ws,
                url: "wss://feed.example/stream",
                channels: vec![FeedChannel::Ticker],
                poll_ms: "",
                headers: Vec::new(),
                rest: ["", "", "", ""],
                format,
                symbol: "",
                mapping_json,
                timeframe: std::collections::BTreeMap::new(),
                dataset,
            }
        };

        // What the operator typed is trimmed and written, so a Databento feed's subscribe
        // frame names the dataset it asks for.
        let databento = feed_draft_from_form(form(PayloadFormat::Databento, " GLBX.MDP3 ", ""))
            .expect("valid form");
        assert_eq!(databento.dataset, "GLBX.MDP3");
        // An empty field keeps the key out of the entry: the frame is valid without one.
        let bare =
            feed_draft_from_form(form(PayloadFormat::Databento, "   ", "")).expect("valid form");
        assert!(bare.dataset.is_empty());
        // A value left behind by a format change is dropped, exactly like a stale
        // mapping: the row was not even on screen when the feed was saved.
        for format in [
            PayloadFormat::Native,
            PayloadFormat::Ccxt,
            PayloadFormat::Polygon,
        ] {
            let draft = feed_draft_from_form(form(format, "GLBX.MDP3", "")).expect("valid form");
            assert!(
                draft.dataset.is_empty(),
                "`{}` must not carry a dataset, got `{}`",
                format.as_str(),
                draft.dataset
            );
        }
        // `mapped` is the other format the form configures further down, and it drops a
        // stale dataset just the same.
        let mapped = feed_draft_from_form(form(
            PayloadFormat::Mapped,
            "GLBX.MDP3",
            "{\"rows\":\"data\"}",
        ))
        .expect("valid form");
        assert!(mapped.dataset.is_empty());
        assert!(mapped.mapping.is_some(), "the mapping is still carried");
    }

    #[test]
    fn apply_cloud_fields_keeps_local_settings() {
        // `apply_cloud_fields` also re-applies the market preference, which is
        // process-global, so this test takes the shared guard like the others.
        let _guard = crate::data::test_support::market_globals();
        let mut committed = AppSettings::default();
        committed.agent_api_key = "local-agent-key".into();
        committed.api_key = "local-api-key".into();
        committed.startup_tabs_mode = "selected".into();
        committed.startup_tab_ids = vec!["local-tab".to_string()];

        let mut draft = AppSettings::default();
        draft.theme = "nord".into();
        draft.dark_mode = true;
        draft.server_url = "https://example.test".into();
        draft.default_trading_pair = "ETH/USDT".into();
        draft.agent_api_key = "draft-agent-key".into();
        draft.api_key = "draft-api-key".into();
        draft.startup_tabs_mode = "all".into();
        draft.startup_tab_ids = vec!["draft-tab".to_string()];

        committed.apply_cloud_fields(&draft);

        // Cloud-synced fields follow the draft.
        assert_eq!(committed.theme.as_ref(), "nord");
        assert!(committed.dark_mode);
        assert_eq!(committed.server_url.as_ref(), "https://example.test");
        assert_eq!(committed.default_trading_pair.as_ref(), "ETH/USDT");

        // Local-only fields are never overwritten by a cloud sync.
        assert_eq!(committed.agent_api_key.as_ref(), "local-agent-key");
        assert_eq!(committed.api_key.as_ref(), "local-api-key");
        assert_eq!(committed.startup_tabs_mode.as_ref(), "selected");
        assert_eq!(committed.startup_tab_ids, vec!["local-tab".to_string()]);
    }
}
