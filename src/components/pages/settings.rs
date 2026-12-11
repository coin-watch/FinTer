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
// Market data: one status line, one row per source, one tiny form
// ---------------------------------------------------------------------------

/// Stored value for "read market data from the venue through ccxt": the default.
const MARKET_SOURCE_LOCAL: &str = "local";
/// The one sentence for the venue, used by the status line and by nothing else.
const MARKET_STATUS_VENUE: &str = "Prices come from the venue through ccxt.";
/// Stored value for the socket transport.
///
/// The connection screen has no transport control — a declared feed names its own
/// transport, and the venue prefers a socket — but `FINTER_MARKET_TRANSPORT` is still
/// honoured and the value is still stored, so the vocabulary stays here.
const MARKET_TRANSPORT_WS: &str = "ws";
/// Stored value for the REST pollers. See [`MARKET_TRANSPORT_WS`].
const MARKET_TRANSPORT_REST: &str = "rest";
/// The built-in source's row: its label and the word that says it cannot be removed.
const VENUE_ROW_LABEL: &str = "Exchange venue";
const VENUE_ROW_BADGE: &str = "built in";
/// What the account backend is for, in the words the bottom line uses.
const BACKEND_ROLE: &str = "sign-in, credits, alerts, news — no market data";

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

/// The status line: one sentence saying where prices come from.
///
/// A declared feed is named with the format it decodes, in the same word the row and
/// `feeds.json` use. A feed id the file no longer declares resolves to the venue, so it
/// gets the venue sentence instead of a feed that is not there.
fn market_status_line(
    source: &crate::data::local_market::MarketSource,
    feed: Option<&crate::data::feed_sources::FeedSpec>,
) -> String {
    use crate::data::local_market::MarketSource;
    match (source, feed) {
        (MarketSource::Feed(_), Some(spec)) => {
            format!("{} ({}).", spec.label, spec.format.as_str())
        }
        _ => MARKET_STATUS_VENUE.to_string(),
    }
}

/// What a feed row says about its handshake credential.
///
/// A key the file still carries as a plaintext `apikey` header counts as saved: the
/// handshake uses it, and it moves into the store the next time the feed is saved.
fn feed_key_state(has_stored_key: bool, has_plaintext_header: bool) -> &'static str {
    if has_stored_key || has_plaintext_header {
        "key saved"
    } else {
        "needs a key"
    }
}

/// Which vendor a new feed is set up for.
///
/// Reaching a vendor needs a key, so a preset answers the two questions the form would
/// otherwise ask — endpoint and dialect — and leaves one field to fill. Custom answers
/// neither and asks for the rest instead, behind one disclosure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FeedPreset {
    #[default]
    Polygon,
    Databento,
    Custom,
}

impl FeedPreset {
    /// The chips, in the order the form offers them: the two vendors, then the way out.
    const ALL: [FeedPreset; 3] = [
        FeedPreset::Polygon,
        FeedPreset::Databento,
        FeedPreset::Custom,
    ];

    const fn as_str(self) -> &'static str {
        match self {
            FeedPreset::Polygon => "polygon",
            FeedPreset::Databento => "databento",
            FeedPreset::Custom => "custom",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            FeedPreset::Polygon => "Polygon",
            FeedPreset::Databento => "Databento",
            FeedPreset::Custom => "Custom",
        }
    }

    /// True for the vendors: everything but the key is already decided.
    const fn is_preset(self) -> bool {
        !matches!(self, FeedPreset::Custom)
    }

    /// True when the form shows the one API-key field.
    const fn has_key_field(self) -> bool {
        self.is_preset()
    }

    /// True when the fields a preset would answer are edited by hand.
    const fn advanced_visible(self) -> bool {
        !self.is_preset()
    }

    /// The label the feed is filed under. A preset has no label field: the vendor's name
    /// is the label, and the file derives the feed id from it.
    const fn default_label(self) -> &'static str {
        match self {
            FeedPreset::Polygon => "Polygon",
            FeedPreset::Databento => "Databento",
            FeedPreset::Custom => "",
        }
    }

    /// The endpoint the preset talks to.
    const fn url(self) -> &'static str {
        match self {
            FeedPreset::Polygon => "wss://socket.polygon.io/crypto",
            FeedPreset::Databento => "wss://live.databento.com",
            FeedPreset::Custom => "",
        }
    }

    /// The dialect the endpoint speaks.
    const fn format(self) -> PayloadFormat {
        match self {
            FeedPreset::Polygon => PayloadFormat::Polygon,
            FeedPreset::Databento => PayloadFormat::Databento,
            // What the file means when an entry has no `format` key at all.
            FeedPreset::Custom => PayloadFormat::Native,
        }
    }

    /// Channels the preset subscribes to, in the registry's order: ticker, trades,
    /// orderbook, ohlcv.
    const fn channels(self) -> [bool; 4] {
        match self {
            // Every channel the decoder handles.
            FeedPreset::Polygon => [true, true, true, true],
            // Databento's live gateway serves these three.
            FeedPreset::Databento => [false, true, true, true],
            FeedPreset::Custom => [true, true, true, true],
        }
    }

    /// The dataset a subscribe frame names, for the vendor that needs one.
    const fn dataset(self) -> &'static str {
        match self {
            FeedPreset::Databento => "GLBX.MDP3",
            _ => "",
        }
    }
}

/// Channels ticked in `flags`, in the registry's order.
fn ticked_channels(flags: &[bool; 4]) -> Vec<crate::data::feed_sources::FeedChannel> {
    use crate::data::feed_sources::FeedChannel;
    FeedChannel::ALL
        .iter()
        .enumerate()
        .filter(|(index, _)| flags[*index])
        .map(|(_, channel)| *channel)
        .collect()
}

/// The transport a hand-entered URL needs.
///
/// The form asks for one URL and no transport: the scheme already says how the endpoint
/// is reached, and asking twice invites the pair that cannot work.
fn feed_kind_for_url(url: &str) -> crate::data::feed_sources::FeedKind {
    use crate::data::feed_sources::FeedKind;
    let url = url.trim().to_ascii_lowercase();
    if url.starts_with("http://") || url.starts_with("https://") {
        FeedKind::Rest
    } else {
        FeedKind::Ws
    }
}

/// What the feed form holds, as plain values.
///
/// The form collects strings from GPUI; validation is a pure function over them so the
/// rules the user meets on screen are the rules the tests exercise.
struct FeedFormValues<'a> {
    label: &'a str,
    kind: crate::data::feed_sources::FeedKind,
    url: &'a str,
    channels: Vec<crate::data::feed_sources::FeedChannel>,
    /// Wire format the endpoint speaks.
    format: PayloadFormat,
    /// Vendor-symbol template; empty keeps the format's own default.
    symbol: &'a str,
    /// The mapping document, as typed. Only read for [`PayloadFormat::Mapped`].
    mapping_json: &'a str,
    /// The vendor dataset a subscribe frame names. Only read for
    /// [`PayloadFormat::Databento`].
    dataset: &'a str,
}

/// The feed a form filled with these values would write, or the first thing wrong.
///
/// Everything the form no longer asks — poll cadence, per-channel REST templates, the
/// pane-timeframe map, header pairs — is left at its default, which is what the file
/// means when the key is absent: the per-channel cadence, one endpoint for every
/// channel, the pane's own timeframe. A key belongs in the credential store, so the form
/// never writes one into `feeds.json`.
fn feed_draft_from_form(
    form: FeedFormValues<'_>,
) -> Result<crate::data::feed_sources::FeedDraft, String> {
    use crate::data::feed_sources::{FeedDraft, FeedKind, RestTemplates};

    let label = form.label.trim();
    if label.is_empty() {
        return Err("Give the feed a label so you can recognise it later.".to_string());
    }
    if form.channels.is_empty() {
        return Err("Select at least one channel: ticker, trades, orderbook or ohlcv.".to_string());
    }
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
    // format it is a leftover from a previous choice, so it is dropped like a stale
    // mapping instead of written back as dead config.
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
        poll_ms: None,
        headers: Vec::new(),
        rest: RestTemplates::default(),
        format: form.format,
        symbol: form.symbol.trim().to_string(),
        timeframe: BTreeMap::new(),
        mapping,
        dataset,
    })
}

/// A text control the inline form owns.
///
/// Created when the form opens, because a half-typed feed is not a setting: nothing
/// reaches the file until Save validates it. The subscription mirrors every keystroke
/// back into the plain editor state the validators already read, so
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

/// Build the API-key input: masked, because a vendor key must not sit on screen in clear
/// while somebody is pasting theirs.
fn form_input_secret(
    window: &mut Window,
    cx: &mut Context<MarketUiState>,
    placeholder: &'static str,
    sink: fn(&mut MarketUiState) -> &mut SharedString,
) -> FormInput {
    let input = cx.new(|cx| {
        gpui_component::input::InputState::new(window, cx)
            .placeholder(placeholder)
            .masked(true)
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

/// Local editor state for the connection screen.
///
/// Kept out of [`AppSettings`] because a half-typed feed is not a setting: nothing is
/// persisted until Save validates and writes it, so an abandoned form cannot leave a
/// broken entry in `feeds.json`.
struct MarketUiState {
    /// Which vendor the add form is set up for.
    preset: FeedPreset,
    /// Whether the form is on screen.
    adding: bool,
    /// The Custom preset's disclosure. Closed until somebody wants a feed that is not
    /// one of the vendors, because those two answer every field themselves.
    advanced: bool,
    /// The vendor key, for the presets. Never rendered back and never logged.
    api_key: SharedString,
    label: SharedString,
    url: SharedString,
    /// The wire format the endpoint speaks.
    format: PayloadFormat,
    /// ticker, trades, orderbook, ohlcv — every channel on by default.
    channels: [bool; 4],
    /// Vendor-symbol template, e.g. `X:{symbol}`. Empty keeps the decoder's default.
    symbol: SharedString,
    /// Vendor dataset (Databento), e.g. `GLBX.MDP3`.
    dataset: SharedString,
    /// The mapping JSON, as the user typed it. Parsed on Save only.
    mapping_json: SharedString,
    /// The account backend line's inline origin editor.
    editing_backend: bool,
    backend_url: SharedString,
    /// `(is_error, message)` for the account-backend line. Kept apart from
    /// [`MarketUiState::feedback`] because the line sits at the bottom of the page: a
    /// forgotten origin must not print a message above the source list, and a saved feed
    /// must not print one under the backend.
    backend_feedback: Option<(bool, String)>,
    /// The form's text controls, created on the first open and reset on every open.
    api_key_input: Option<FormInput>,
    label_input: Option<FormInput>,
    url_input: Option<FormInput>,
    symbol_input: Option<FormInput>,
    /// The Dataset control. Only shown for [`PayloadFormat::Databento`], created with
    /// the rest so switching formats cannot leave a half-built row behind.
    dataset_input: Option<FormInput>,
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
            preset: FeedPreset::default(),
            adding: false,
            advanced: false,
            api_key: SharedString::default(),
            label: SharedString::default(),
            url: SharedString::default(),
            format: PayloadFormat::default(),
            channels: [true; 4],
            symbol: SharedString::default(),
            dataset: SharedString::default(),
            mapping_json: SharedString::default(),
            editing_backend: false,
            backend_url: SharedString::default(),
            backend_feedback: None,
            api_key_input: None,
            label_input: None,
            url_input: None,
            symbol_input: None,
            dataset_input: None,
            mapping_input: None,
            backend_input: None,
            error: None,
            feedback: None,
        }
    }
}

impl MarketUiState {
    /// Open the form on a clean slate: the first preset, nothing typed.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_form();
        self.adding = true;
        self.feedback = None;
        self.ensure_inputs(window, cx);
        self.sync_inputs(window, cx);
    }

    /// Create the text controls the form owns, once.
    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api_key_input.is_none() {
            self.api_key_input = Some(form_input_secret(window, cx, "vendor API key", |state| {
                &mut state.api_key
            }));
        }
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
        if self.backend_input.is_none() {
            let input = form_input(window, cx, "https://api.example.com", |state| {
                &mut state.backend_url
            });
            self.backend_input = Some(input);
        }
    }

    /// Push the editor state into the text controls.
    ///
    /// The controls carry their own copy of the value, so they are reset with the rest of
    /// the state: a cancelled draft must not reappear as visible text that the validators
    /// cannot see.
    fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = [
            (self.api_key_input.as_ref(), self.api_key.clone()),
            (self.label_input.as_ref(), self.label.clone()),
            (self.url_input.as_ref(), self.url.clone()),
            (self.symbol_input.as_ref(), self.symbol.clone()),
            (self.dataset_input.as_ref(), self.dataset.clone()),
            (self.mapping_input.as_ref(), self.mapping_json.clone()),
            (self.backend_input.as_ref(), self.backend_url.clone()),
        ];
        for (input, value) in values
            .into_iter()
            .filter_map(|(input, value)| input.map(|input| (input.input.clone(), value)))
        {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    /// Clear the form back to its defaults, keeping `adding` as the caller set it.
    fn reset_form(&mut self) {
        self.preset = FeedPreset::default();
        self.advanced = false;
        self.api_key = SharedString::default();
        self.label = SharedString::default();
        self.url = SharedString::default();
        self.format = PayloadFormat::default();
        self.channels = [true; 4];
        self.symbol = SharedString::default();
        self.dataset = SharedString::default();
        self.mapping_json = SharedString::default();
        self.error = None;
    }

    /// The feed the form would add, or the first thing wrong with it.
    ///
    /// A preset answers everything but the key, so its values come from [`FeedPreset`]
    /// and the typed fields are ignored: a hidden field must never reach the file. The
    /// Custom preset is the other way round — nothing is decided for it.
    fn draft(&self) -> Result<crate::data::feed_sources::FeedDraft, String> {
        use crate::data::feed_sources::FeedKind;

        let preset = self.preset;
        let typed_channels = self.channels;
        let preset_channels = preset.channels();
        let url = if preset.is_preset() {
            preset.url()
        } else {
            self.url.as_ref()
        };
        feed_draft_from_form(FeedFormValues {
            label: if preset.is_preset() {
                preset.default_label()
            } else {
                self.label.as_ref()
            },
            kind: if preset.is_preset() {
                FeedKind::Ws
            } else {
                feed_kind_for_url(url)
            },
            url,
            channels: ticked_channels(if preset.is_preset() {
                &preset_channels
            } else {
                &typed_channels
            }),
            format: if preset.is_preset() {
                preset.format()
            } else {
                self.format
            },
            symbol: if preset.is_preset() {
                ""
            } else {
                self.symbol.as_ref()
            },
            mapping_json: if preset.is_preset() {
                ""
            } else {
                self.mapping_json.as_ref()
            },
            dataset: if preset.is_preset() {
                preset.dataset()
            } else {
                self.dataset.as_ref()
            },
        })
    }
}

/// Width of the add-form's label column. Every control starts at the same offset, so
/// the form reads as a small table instead of a stack of paragraphs.
const FORM_LABEL_W: f32 = 104.;
/// Gap between that column and the control beside it.
const FORM_GAP: f32 = 12.;

/// Tone of a small status pill.
///
/// The surface is part of the tone because the page has two: the muted form panel and
/// the background-coloured row cards. One badge language, two legible fills.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MarketBadge {
    /// Quiet, on a row card.
    Row,
    /// A stored choice.
    Choice,
}

/// A small pill. Same shape as the badges on the AI Agent card, so the two settings
/// pages share one badge language; the word carries the meaning, the tone only ranks it.
fn market_pill(label: impl Into<SharedString>, tone: MarketBadge, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (foreground, background) = match tone {
        MarketBadge::Row => (theme.muted_foreground, theme.muted),
        MarketBadge::Choice => (theme.primary, theme.primary.opacity(0.12)),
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

/// Outcome of the last add or remove, said once, above the action that caused it.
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

/// Whether the form offers a Dataset field for this format.
///
/// It is the Databento subscribe frame that names one; no other format reads it, so the
/// row is offered there alone instead of sitting empty on every feed.
fn dataset_row_visible(format: PayloadFormat) -> bool {
    format == PayloadFormat::Databento
}

/// One row of the source list: a label, the words that describe it, and its actions.
///
/// The venue and every declared feed are laid out the same way, so "Use" means one thing
/// wherever it appears.
fn market_row(
    label: String,
    badges: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    active: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let mut line = h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .items_center()
        .flex_wrap()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(label),
        );
    for badge in badges {
        line = line.child(badge);
    }
    if active {
        line = line.child(market_pill("in use", MarketBadge::Choice, cx));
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
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .child(line)
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(6.))
                .items_center()
                .children(actions),
        )
        .into_any_element()
}

/// The market-data section: one status line, the venue, every declared feed, and the
/// form when it is open.
fn market_data_section(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    state: Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    use crate::data::feed_sources;
    use crate::data::local_market::{self, MarketSource};

    let effective = local_market::source_preference();
    let registry = feed_sources::registry();
    let active_feed = match &effective.value {
        MarketSource::Feed(id) => Some(id.clone()),
        _ => None,
    };
    let feed_spec = active_feed.as_deref().and_then(|id| registry.get(id));
    let status = market_status_line(&effective.value, feed_spec);
    let (adding, feedback) = {
        let ui = state.read(cx);
        (ui.adding, ui.feedback.clone())
    };

    let mut section = v_flex().w_full().min_w_0().gap(px(8.)).child(
        div()
            .w_full()
            .min_w_0()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(status),
    );

    if let Some((is_error, message)) = feedback {
        section = section.child(market_feedback_banner(is_error, message, cx));
    }

    // A feed id the file no longer declares resolves to the venue, so the venue row is
    // the one in use whenever no declared feed serves the panes.
    let venue_active = active_feed.is_none();
    let mut venue_actions = Vec::new();
    if !venue_active {
        let select_settings = settings.clone();
        let select_cloud = cloud.clone();
        venue_actions.push(
            Button::new("use-market-source-local")
                .small()
                .outline()
                .label("Use")
                .on_click(move |_, _, cx| {
                    select_settings.update(cx, |s, _| s.market_source = MARKET_SOURCE_LOCAL.into());
                    select_cloud.commit(cx);
                    cx.refresh_windows();
                })
                .into_any_element(),
        );
    }
    section = section.child(market_row(
        VENUE_ROW_LABEL.to_string(),
        vec![market_pill(VENUE_ROW_BADGE, MarketBadge::Row, cx)],
        venue_actions,
        venue_active,
        cx,
    ));

    for feed in registry.feeds() {
        // A key the file still carries as a plaintext header is a saved key: the
        // handshake uses it, and a save moves it into the store.
        let key_state = feed_key_state(
            crate::data::feed_keys::has(&feed.id),
            feed.apikey().is_some(),
        );
        let badges = vec![
            market_pill(feed.format.as_str(), MarketBadge::Row, cx),
            market_pill(
                key_state,
                match key_state {
                    "key saved" => MarketBadge::Choice,
                    _ => MarketBadge::Row,
                },
                cx,
            ),
        ];
        let row_active = active_feed.as_deref() == Some(feed.id.as_str());
        let value = feed_source_value(&feed.id);
        let mut actions = Vec::new();
        if !row_active {
            let select_settings = settings.clone();
            let select_cloud = cloud.clone();
            let select_value = value.clone();
            actions.push(
                Button::new(SharedString::from(format!("use-market-source-{value}")))
                    .small()
                    .outline()
                    .label("Use")
                    .on_click(move |_, _, cx| {
                        select_settings
                            .update(cx, |s, _| s.market_source = select_value.clone().into());
                        select_cloud.commit(cx);
                        cx.refresh_windows();
                    })
                    .into_any_element(),
            );
        }
        let remove_settings = settings.clone();
        let remove_cloud = cloud.clone();
        let remove_state = state.clone();
        let remove_id = feed.id.clone();
        actions.push(
            Button::new(SharedString::from(format!("remove-market-source-{value}")))
                .small()
                .outline()
                .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                .tooltip("Remove feed")
                .on_click(move |_, _, cx| {
                    remove_market_feed(
                        &remove_settings,
                        &remove_state,
                        &remove_cloud,
                        remove_id.clone(),
                        cx,
                    );
                })
                .into_any_element(),
        );
        section = section.child(market_row(
            feed.label.clone(),
            badges,
            actions,
            row_active,
            cx,
        ));
    }

    if adding {
        section = section.child(market_add_form(
            settings.clone(),
            cloud.clone(),
            state.clone(),
            cx,
        ));
    } else {
        let add_state = state.clone();
        section = section.child(
            h_flex().w_full().min_w_0().child(
                Button::new("add-market-source")
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::Plus))
                    .label("Add feed")
                    .on_click(move |_, window, cx| {
                        add_state.update(cx, |state, cx| state.open(window, cx));
                        cx.refresh_windows();
                    }),
            ),
        );
    }

    section.into_any_element()
}

/// The add form: the vendor, then the one field that vendor cannot answer for itself.
///
/// A preset supplies the endpoint, the dialect and the channels, leaving the API key —
/// the only thing reaching a vendor needs. Custom hands all of it back, behind one
/// disclosure, because nothing about that feed is knowable in advance.
fn market_add_form(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    state: Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    let (preset, advanced, format, error) = {
        let ui = state.read(cx);
        (ui.preset, ui.advanced, ui.format, ui.error.clone())
    };
    let foreground = cx.theme().foreground;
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
                .child("Add feed"),
        );

    let mut preset_chips = Vec::new();
    for value in FeedPreset::ALL {
        let chip_state = state.clone();
        preset_chips.push(market_choice(
            SharedString::from(format!("add-feed-preset-{}", value.as_str())),
            value.label(),
            preset == value,
            move |_, cx| {
                chip_state.update(cx, |state, _| {
                    state.preset = value;
                    // A different provider asks a different question: the previous
                    // answer would otherwise be saved against the wrong feed.
                    state.advanced = false;
                    state.error = None;
                });
                cx.refresh_windows();
            },
        ));
    }
    form = form.child(market_form_row(
        "Provider",
        market_choice_row(preset_chips),
        cx,
    ));

    if preset.has_key_field() {
        let input = state
            .read(cx)
            .api_key_input
            .as_ref()
            .map(|input| input.input.clone());
        let Some(input) = input else {
            // The controls are created when the form is opened, so this cannot normally
            // happen; say so rather than rendering an empty box.
            return market_feedback_banner(
                true,
                "Reopen the feed form to continue editing.".to_string(),
                cx,
            );
        };
        form = form.child(market_form_row(
            "API key",
            div()
                .w_full()
                .min_w_0()
                .max_w(px(320.))
                .child(gpui_component::input::Input::new(&input).small()),
            cx,
        ));
        form = form.child(market_form_note(
            format!(
                "Stored in the encrypted credential store, never in feeds.json. {} answers \
                 the rest: {} · {}.",
                preset.label(),
                preset.url(),
                ticked_channels(&preset.channels())
                    .iter()
                    .map(|channel| channel.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            cx,
        ));
    } else {
        let advanced_state = state.clone();
        form = form.child(market_form_row(
            "Advanced",
            market_choice_row(vec![
                market_choice(
                    SharedString::from("add-feed-advanced"),
                    "Label, URL, format, channels",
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
    }

    if preset.advanced_visible() && advanced {
        let (label_input, url_input) = {
            let ui = state.read(cx);
            (
                ui.label_input.as_ref().map(|input| input.input.clone()),
                ui.url_input.as_ref().map(|input| input.input.clone()),
            )
        };
        let (Some(label_input), Some(url_input)) = (label_input, url_input) else {
            return market_feedback_banner(
                true,
                "Reopen the feed form to continue editing.".to_string(),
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
            "Any ws(s) socket or http(s) endpoint — the scheme decides which. A socket \
             carries every ticked channel; an endpoint is polled per channel, with \
             {exchange}, {symbol}, {timeframe} and {limit} available.",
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
                 (BTC/USDT); empty keeps the format's default — Polygon's X:BTC-USD, or \
                 the pair itself.",
                cx,
            ));
        }

        // Databento names a dataset in its subscribe frame; no other format reads one.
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

        // Only `mapped` decodes through a mapping; the field appears with the chip that
        // reads it instead of sitting on every feed.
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
                     price/amount/side/timestamp/trade_id, bids/asks and the level shape. \
                     Only what differs from the defaults needs to be here.",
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

/// True for the header whose value is the vendor key.
fn is_apikey_header(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("apikey")
}

/// The draft that writes a feed back exactly as it is, minus its `apikey` header.
///
/// Everything the file holds is carried through — cadence, REST templates, the timeframe
/// map, a mapping on any format, the dataset — because the only thing this save is
/// allowed to change is where the key lives.
fn draft_without_apikey(
    spec: &crate::data::feed_sources::FeedSpec,
) -> crate::data::feed_sources::FeedDraft {
    crate::data::feed_sources::FeedDraft {
        label: spec.label.clone(),
        kind: Some(spec.kind),
        url: spec.url.clone(),
        channels: spec.channels.clone(),
        poll_ms: spec.poll_ms,
        headers: spec
            .header_pairs()
            .iter()
            .filter(|(name, _)| !is_apikey_header(name))
            .cloned()
            .collect(),
        rest: spec.rest.clone(),
        format: spec.format,
        symbol: spec.symbol.clone().unwrap_or_default(),
        timeframe: spec.timeframe.clone(),
        mapping: spec.mapping.clone(),
        dataset: spec.dataset.clone().unwrap_or_default(),
    }
}

/// Move a plaintext `apikey` header out of `feeds.json` and into the credential store.
///
/// A feed written by an older build carries its vendor key in the header map, where it
/// sits in the clear. The key belongs in the encrypted store now, so the next save of
/// that feed lifts it out and drops the header — logged once for the feed, without the
/// value — and the feed keeps working because the store answers the handshake first. The
/// header is only removed once the key is safely stored: a failed write must leave a
/// working feed rather than a keyless one.
fn migrate_plaintext_key(spec: &crate::data::feed_sources::FeedSpec) -> Option<String> {
    let key = spec.apikey()?.to_string();
    if !crate::data::feed_keys::has(&spec.id)
        && let Err(err) =
            crate::data::feed_keys::save(&spec.id, &spec.label, spec.format, key.as_str())
    {
        tracing::warn!(
            "feeds: could not move the plaintext apikey of `{}` into the credential store: {err}",
            spec.id
        );
        return None;
    }
    match crate::data::feed_sources::update_feed(&spec.id, &draft_without_apikey(spec)) {
        Ok(_) => {
            tracing::info!(
                "feeds: moved the plaintext apikey of `{}` into the credential store",
                spec.id
            );
            Some(key)
        }
        Err(err) => {
            // The key is stored, so the header is only redundant; say why it is still
            // there instead of failing a save that did what it promised.
            tracing::warn!(
                "feeds: stored the apikey of `{}` but could not remove its header: {err}",
                spec.id
            );
            None
        }
    }
}

/// Validate and save whatever the inline form currently holds.
///
/// The feed is written first and the key second: a key without a feed would be a secret
/// nothing can reach. A preset saved without a key is allowed — its row then says
/// "needs a key" — but the vendor will refuse the handshake until one is saved.
fn save_source(
    settings: &Entity<AppSettings>,
    state: &Entity<MarketUiState>,
    cloud: &CloudSync,
    cx: &mut App,
) {
    let (preset, key) = {
        let ui = state.read(cx);
        (ui.preset, ui.api_key.trim().to_string())
    };
    let draft = match state.read(cx).draft() {
        Ok(draft) => draft,
        Err(err) => {
            state.update(cx, |state, _| state.error = Some(err));
            cx.refresh_windows();
            return;
        }
    };
    let spec = match crate::data::feed_sources::add_feed(&draft) {
        Ok(spec) => spec,
        Err(err) => {
            state.update(cx, |state, _| state.error = Some(err));
            cx.refresh_windows();
            return;
        }
    };

    let mut key_error = None;
    if preset.has_key_field()
        && !key.is_empty()
        && let Err(err) =
            crate::data::feed_keys::save(&spec.id, &spec.label, spec.format, key.as_str())
    {
        key_error = Some(format!(
            "Feed `{}` was saved, but its key was not: {err}",
            spec.id
        ));
    }
    // A feed that comes back with a plaintext `apikey` header (a hand-edited file) moves
    // that key into the store here, so the header can go.
    let moved = migrate_plaintext_key(&spec);

    // A feed is added to be used, so it becomes the source — unless it is a vendor preset
    // with no key stored: that feed cannot handshake yet, and pointing every pane at it
    // would replace working data with nothing. It is saved and listed instead.
    let select = select_after_saving(preset, crate::data::feed_keys::has(&spec.id));
    if select {
        let value = feed_source_value(&spec.id);
        settings.update(cx, |s, _| s.market_source = value.clone().into());
        cloud.commit(cx);
    }

    state.update(cx, |state, _| {
        state.feedback = Some(match &key_error {
            Some(err) => (true, err.clone()),
            None => (
                false,
                match (moved, select) {
                    (Some(_), _) => format!(
                        "Added feed `{}` and moved its API key into the credential store.",
                        spec.label
                    ),
                    (None, true) => format!("Added feed `{}` and selected it.", spec.label),
                    (None, false) => format!(
                        "Added feed `{}`. It needs a key before it can serve market data, so \
                         prices still come from the venue.",
                        spec.label
                    ),
                },
            ),
        });
        state.adding = false;
        state.reset_form();
    });
    cx.refresh_windows();
}

/// Whether a feed that was just saved should become the source.
///
/// A custom endpoint may be public, so it is selected the moment it is added. A vendor
/// preset signs every connection with its key: without one the feed cannot handshake, so
/// it is saved and listed — and left for the user to `Use` once the key is stored.
fn select_after_saving(preset: FeedPreset, has_stored_key: bool) -> bool {
    !preset.has_key_field() || has_stored_key
}

/// Delete a feed, its stored key, and reset the stored source if it was the selected one.
///
/// The credential belongs to that feed alone, so it goes with it: a key nothing can reach
/// is a secret left behind.
fn remove_market_feed(
    settings: &Entity<AppSettings>,
    state: &Entity<MarketUiState>,
    cloud: &CloudSync,
    id: String,
    cx: &mut App,
) {
    match crate::data::feed_sources::remove_feed(&id) {
        Ok(removed) => {
            if removed {
                let _ = crate::data::feed_keys::remove(&id);
            }
            let selected = settings.read(cx).market_source.to_string();
            let next = source_after_removing(&selected, &id);
            let reset = next != selected;
            if reset {
                settings.update(cx, |s, _| s.market_source = next.clone().into());
                cloud.commit(cx);
            }
            state.update(cx, |state, _| {
                state.feedback = Some(if !removed {
                    (true, format!("Feed `{id}` was not in feeds.json."))
                } else if reset {
                    // The selection pointed at the removed feed: say where it went.
                    (false, format!("Removed feed `{id}`. {MARKET_STATUS_VENUE}"))
                } else {
                    (false, format!("Removed feed `{id}`."))
                });
            });
        }
        Err(err) => state.update(cx, |state, _| {
            state.feedback = Some((true, format!("Could not remove feed `{id}`: {err}")));
        }),
    }
    cx.refresh_windows();
}

/// Whether the account backend line offers Forget: there is nothing to forget while no
/// origin is stored.
fn backend_forget_visible(server_url: &str) -> bool {
    !server_url.trim().is_empty()
}

/// The origin as the line prints it, or the word for an install that has none.
fn backend_origin_label(server_url: &str) -> String {
    let origin = server_url.trim();
    if origin.is_empty() {
        "Not set".to_string()
    } else {
        origin.to_string()
    }
}

/// The account backend, in one line at the bottom of the page.
///
/// It has exactly one job: the API origin FinTer's account features use. It carries no
/// market data, and the line says so, because somebody re-pointing it must not expect
/// candles to follow.
fn account_backend_line(
    settings: Entity<AppSettings>,
    cloud: CloudSync,
    state: Entity<MarketUiState>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let text_primary = theme.foreground;
    let text_muted = theme.muted_foreground;

    let stored = settings.read(cx).server_url.trim().to_string();
    let (editing, input, feedback) = {
        let ui = state.read(cx);
        (
            ui.editing_backend,
            ui.backend_input.as_ref().map(|input| input.input.clone()),
            ui.backend_feedback.clone(),
        )
    };

    let mut details = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(8.))
        .flex_wrap()
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(text_muted)
                .child("Account backend"),
        );
    if editing {
        if let Some(input) = input {
            details = details.child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .child(gpui_component::input::Input::new(&input).small()),
            );
        }
    } else {
        details = details.child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_family("monospace")
                .text_color(text_primary)
                .child(backend_origin_label(&stored)),
        );
    }
    details = details.child(
        div()
            .min_w_0()
            .text_xs()
            .text_color(text_muted)
            .child(BACKEND_ROLE),
    );

    let mut actions = h_flex().flex_shrink_0().gap(px(6.)).items_center();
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
        let edit_url = stored.clone();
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
        if backend_forget_visible(&stored) {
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
                        // Clearing the origin leaves every other choice alone: it carried
                        // no market data, so no pane changes its source.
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
    }

    let mut section = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .pt(px(12.))
        .border_t_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .flex_wrap()
                .child(details)
                .child(actions),
        );
    if let Some((is_error, message)) = feedback {
        section = section.child(market_feedback_banner(is_error, message, cx));
    }
    section.into_any_element()
}

/// Write the account backend origin the line's editor holds.
///
/// The origin is validated like any other settings value, and saving it never touches
/// `market_source`: the backend carries sign-in, credits, alerts and news, and where
/// market data comes from is a separate choice made above.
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
            .page(self.build_agent_page(settings.clone(), cx))
            .page(self.build_api_management_page(settings.clone(), cloud.clone()))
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

    /// The market-data group: one status line, the venue, every declared feed, and the
    /// add form directly under them.
    ///
    /// One group because that is one decision — where prices come from — and the rows it
    /// offers for it stay on the same surface as the form that adds another.
    fn build_market_data_group(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
    ) -> SettingGroup {
        let row_settings = settings;
        let row_cloud = cloud;
        let row_state = self.market.clone();
        SettingGroup::new()
            .title("Market data")
            .item(SettingItem::render(move |_, _, cx| {
                market_data_section(
                    row_settings.clone(),
                    row_cloud.clone(),
                    row_state.clone(),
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

    /// The only connection screen: market data, the keys that reach it, and the backend
    /// that carries none of it.
    ///
    /// Three groups in the order the questions get asked — where prices come from, which
    /// exchange account signs an order, which origin the account features call — because
    /// reaching any vendor needs a key and one screen is where keys live. The exchange
    /// vault keeps its own card layout, so it is rendered as a single full-width item in
    /// a borderless group: nesting its cards in a second frame wastes horizontal space on
    /// narrow panels.
    fn build_api_management_page(
        &self,
        settings: Entity<AppSettings>,
        cloud: CloudSync,
    ) -> SettingPage {
        let view = self.api_management.clone();

        let market_settings = settings.clone();
        let market_cloud = cloud.clone();

        let backend_settings = settings;
        let backend_cloud = cloud;
        let backend_state = self.market.clone();

        SettingPage::new("APIs Management")
            .description(
                "Connections, smallest first: the venue, a feed and its key, your exchange \
                 keys, and the account backend. Everything here stays on this machine.",
            )
            .group(self.build_market_data_group(market_settings, market_cloud))
            .group(
                SettingGroup::new().item(SettingItem::render(move |_, _, _| {
                    gpui_component::v_flex()
                        .w_full()
                        .min_w_0()
                        .child(view.clone())
                })),
            )
            .group(
                SettingGroup::new().item(SettingItem::render(move |_, _, cx| {
                    account_backend_line(
                        backend_settings.clone(),
                        backend_cloud.clone(),
                        backend_state.clone(),
                        cx,
                    )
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
        FeedPreset, MARKET_SOURCE_LOCAL, MARKET_TRANSPORT_REST, MARKET_TRANSPORT_WS, PayloadFormat,
        agent_provider_name, mask_agent_key, move_startup_id_step, normalise_market_source,
        normalise_market_transport, reorder_startup_id, source_after_removing,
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
    fn the_status_line_says_where_prices_come_from() {
        use crate::data::feed_sources;

        // The venue, in one sentence, with no transport and no origin in it: the
        // connection screen has no control for either.
        assert_eq!(
            super::market_status_line(&MarketSource::Local, None),
            "Prices come from the venue through ccxt."
        );
        assert_eq!(
            super::market_status_line(&MarketSource::Auto, None),
            super::MARKET_STATUS_VENUE
        );

        // A declared feed is named with the format it decodes, in the words the row and
        // `feeds.json` use.
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"desk","label":"Desk","kind":"ws",
                 "url":"wss://desk.example/stream","channels":["ticker"],
                 "format":"polygon"}]}"#,
        );
        let desk = registry.get("desk").expect("the feed parses");
        assert_eq!(
            super::market_status_line(&MarketSource::Feed("desk".to_string()), Some(desk)),
            "Desk (polygon)."
        );

        // An id the file does not declare resolves to the venue, so the line says so
        // instead of claiming a feed that is not there.
        assert_eq!(
            super::market_status_line(&MarketSource::Feed("gone".to_string()), None),
            super::MARKET_STATUS_VENUE
        );
    }

    #[test]
    fn the_list_starts_with_the_venue_and_a_feed_row_says_whether_it_has_a_key() {
        // The first row is the built-in source, and the word on it says it is not
        // something the user added.
        assert_eq!(super::VENUE_ROW_LABEL, "Exchange venue");
        assert_eq!(super::VENUE_ROW_BADGE, "built in");

        // Every other row carries the state of its handshake credential, and nothing
        // more: a key the file still holds as a plaintext header is a saved key too,
        // because the handshake uses it until a save moves it into the store.
        assert_eq!(super::feed_key_state(true, false), "key saved");
        assert_eq!(super::feed_key_state(false, false), "needs a key");
        assert_eq!(super::feed_key_state(false, true), "key saved");
    }

    #[test]
    fn a_plaintext_apikey_header_moves_out_of_the_file() {
        use crate::data::feed_sources;

        assert!(super::is_apikey_header("apikey"));
        assert!(super::is_apikey_header("  APIKey "));
        assert!(!super::is_apikey_header("Authorization"));

        // A feed written by an older build: its vendor key sits in the header map, in
        // the clear, beside a header that is not a key at all.
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"desk","label":"Desk","kind":"ws",
                 "url":"wss://desk.example/stream","channels":["ticker"],
                 "format":"polygon","symbol":"X:{symbol}","poll_ms":1500,
                 "rest":{"ticker":"https://desk.example/tick"},
                 "headers":{"apikey":"secret-key","X-Team":"desk"}}]}"#,
        );
        let desk = registry.get("desk").expect("the feed parses");
        assert_eq!(desk.apikey(), Some("secret-key"));

        // The draft a migration writes carries every other key through and drops the one
        // that moves, so nothing else about the feed changes.
        let draft = super::draft_without_apikey(desk);
        assert_eq!(
            draft.headers,
            vec![("X-Team".to_string(), "desk".to_string())]
        );
        assert_eq!(draft.label, "Desk");
        assert_eq!(draft.url, "wss://desk.example/stream");
        assert_eq!(draft.poll_ms, Some(1500));
        assert_eq!(draft.symbol, "X:{symbol}");
        assert_eq!(
            draft.rest.ticker.as_deref(),
            Some("https://desk.example/tick")
        );
        assert_eq!(draft.format, PayloadFormat::Polygon);
        assert_eq!(draft.kind, Some(crate::data::feed_sources::FeedKind::Ws));
    }

    #[test]
    fn the_backend_line_names_the_origin_or_says_it_is_unset() {
        // One line at the bottom: the origin, what it is for, and the two actions.
        assert_eq!(
            super::BACKEND_ROLE,
            "sign-in, credits, alerts, news — no market data"
        );
        assert_eq!(super::backend_origin_label(""), "Not set");
        // Whitespace is not an origin: an empty field must not leave a dead value behind.
        assert_eq!(super::backend_origin_label("   "), "Not set");
        assert_eq!(
            super::backend_origin_label(" https://api.example.com/ "),
            "https://api.example.com/"
        );
        // Forget is offered only while there is an origin to forget.
        assert!(!super::backend_forget_visible(""));
        assert!(!super::backend_forget_visible("  "));
        assert!(super::backend_forget_visible("http://127.0.0.1:8080"));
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
    fn a_preset_answers_everything_but_the_key() {
        use crate::data::feed_sources::FeedKind;

        // Polygon: the crypto socket, every channel it serves, decoded as `polygon`, and
        // no symbol template — the decoder's own `X:` spelling is right.
        assert_eq!(FeedPreset::Polygon.url(), "wss://socket.polygon.io/crypto");
        assert_eq!(FeedPreset::Polygon.format(), PayloadFormat::Polygon);
        assert_eq!(FeedPreset::Polygon.channels(), [true; 4]);
        assert!(FeedPreset::Polygon.dataset().is_empty());
        assert_eq!(FeedPreset::Polygon.default_label(), "Polygon");

        // Databento: its live gateway, the three channels that gateway carries, decoded
        // as `databento`, with the dataset its subscribe frame names.
        assert_eq!(FeedPreset::Databento.url(), "wss://live.databento.com");
        assert_eq!(FeedPreset::Databento.format(), PayloadFormat::Databento);
        assert_eq!(
            FeedPreset::Databento.channels(),
            [false, true, true, true],
            "the live gateway serves trades, orderbook and ohlcv"
        );
        assert_eq!(FeedPreset::Databento.dataset(), "GLBX.MDP3");
        assert_eq!(FeedPreset::Databento.default_label(), "Databento");

        // Only the presets ask for a key; only Custom asks for the rest.
        for preset in [FeedPreset::Polygon, FeedPreset::Databento] {
            assert!(preset.is_preset());
            assert!(preset.has_key_field());
            assert!(!preset.advanced_visible());
        }
        assert!(!FeedPreset::Custom.is_preset());
        assert!(!FeedPreset::Custom.has_key_field());
        assert!(FeedPreset::Custom.advanced_visible());

        // The chips are the two vendors and the way out, in that order.
        let labels: Vec<&str> = FeedPreset::ALL
            .iter()
            .map(|preset| preset.label())
            .collect();
        assert_eq!(labels, vec!["Polygon", "Databento", "Custom"]);
        let ids: Vec<&str> = FeedPreset::ALL
            .iter()
            .map(|preset| preset.as_str())
            .collect();
        assert_eq!(ids, vec!["polygon", "databento", "custom"]);

        // An untouched form already describes a valid Polygon feed: the preset answers
        // the fields, so a save needs nothing but the key.
        let state = super::MarketUiState::default();
        assert_eq!(state.preset, FeedPreset::Polygon);
        assert!(!state.adding, "the form is closed until it is opened");
        assert!(!state.advanced);
        assert!(state.api_key.is_empty());
        let draft = match state.draft() {
            Ok(draft) => draft,
            Err(err) => panic!("the preset should be complete on its own, got `{err}`"),
        };
        assert_eq!(draft.label, "Polygon");
        assert_eq!(draft.url, "wss://socket.polygon.io/crypto");
        assert_eq!(draft.format, PayloadFormat::Polygon);
        assert_eq!(draft.kind, Some(FeedKind::Ws));
        assert_eq!(draft.channels.len(), 4);
        assert!(draft.symbol.is_empty(), "the decoder's own spelling");
        assert!(draft.dataset.is_empty());
        // The key never becomes a header: it belongs in the credential store, and
        // `feeds.json` is a file the user shares.
        assert!(draft.headers.is_empty());
    }

    #[test]
    fn a_saved_feed_becomes_the_source_only_when_it_can_handshake() {
        // A vendor answers a handshake with its key: without one the feed is saved and
        // listed as "needs a key", and the panes keep the data they have.
        assert!(!super::select_after_saving(FeedPreset::Polygon, false));
        assert!(!super::select_after_saving(FeedPreset::Databento, false));
        assert!(super::select_after_saving(FeedPreset::Polygon, true));
        assert!(super::select_after_saving(FeedPreset::Databento, true));
        // A custom endpoint may be public, so it is used as soon as it is added.
        assert!(super::select_after_saving(FeedPreset::Custom, false));
        assert!(super::select_after_saving(FeedPreset::Custom, true));
    }

    #[test]
    fn the_custom_preset_takes_its_transport_from_the_url() {
        use crate::data::feed_sources::{FeedChannel, FeedKind};

        // One URL and no transport chip: the scheme already says how the endpoint is
        // reached, so asking twice would invite the pair that cannot work.
        assert_eq!(
            super::feed_kind_for_url("wss://desk.example/stream"),
            FeedKind::Ws
        );
        assert_eq!(
            super::feed_kind_for_url("ws://127.0.0.1:9000"),
            FeedKind::Ws
        );
        assert_eq!(
            super::feed_kind_for_url("https://desk.example/candles"),
            FeedKind::Rest
        );
        assert_eq!(
            super::feed_kind_for_url("HTTP://desk.example"),
            FeedKind::Rest
        );
        // Anything else is a socket until the validator says otherwise, with the scheme
        // rule in its message.
        assert_eq!(super::feed_kind_for_url("desk.example"), FeedKind::Ws);

        // Nothing is decided for Custom, so a half-filled form is refused rather than
        // saved as a feed with no endpoint.
        let mut state = super::MarketUiState {
            preset: FeedPreset::Custom,
            label: "Desk".into(),
            ..super::MarketUiState::default()
        };
        assert_eq!(
            match state.draft() {
                Ok(_) => panic!("a custom feed needs a URL"),
                Err(err) => err,
            },
            "Give the feed a WebSocket URL (ws:// or wss://)."
        );

        // The advanced fields are what reaches the file.
        state.url = "https://desk.example/candles".into();
        state.format = PayloadFormat::Ccxt;
        state.channels = [true, false, false, false];
        state.symbol = "{exchange}:{symbol}".into();
        // Left behind by a format change: only `databento` reads one.
        state.dataset = "GLBX.MDP3".into();
        let draft = match state.draft() {
            Ok(draft) => draft,
            Err(err) => panic!("a filled custom form should validate, got `{err}`"),
        };
        assert_eq!(draft.label, "Desk");
        assert_eq!(draft.kind, Some(FeedKind::Rest));
        assert_eq!(draft.url, "https://desk.example/candles");
        assert_eq!(draft.format, PayloadFormat::Ccxt);
        assert_eq!(draft.channels, vec![FeedChannel::Ticker]);
        assert_eq!(draft.symbol, "{exchange}:{symbol}");
        assert!(
            draft.dataset.is_empty(),
            "a stale dataset must not be written back"
        );
        assert!(draft.mapping.is_none());
    }
    #[test]
    fn the_account_backend_never_becomes_a_market_source() {
        // There is no market-source value that names the backend: the only values this
        // page writes are the venue and `feed:<id>`, so pointing the account origin
        // somewhere else cannot leave a pane without a market-data source.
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
    }
    #[test]
    fn a_feed_form_rejects_what_the_registry_would_reject() {
        use super::FeedFormValues;
        use crate::data::feed_sources::{FeedChannel, FeedKind};

        let form = |label: &'static str,
                    kind: FeedKind,
                    url: &'static str,
                    channels: Vec<FeedChannel>|
         -> FeedFormValues<'static> {
            FeedFormValues {
                label,
                kind,
                url,
                channels,
                format: crate::data::normalize::PayloadFormat::Native,
                symbol: "",
                mapping_json: "",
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
            )),
            "Give the feed a label so you can recognise it later."
        );
        assert_eq!(
            rejection(form(
                "Desk",
                FeedKind::Ws,
                "wss://feed.example/stream",
                Vec::new(),
            )),
            "Select at least one channel: ticker, trades, orderbook or ohlcv."
        );
        // The transport decides which scheme is valid, and says so before a file is
        // touched: a socket URL is not a REST endpoint and vice versa.
        assert_eq!(
            rejection(form("Desk", FeedKind::Ws, "  ", vec![FeedChannel::Ticker],)),
            "Give the feed a WebSocket URL (ws:// or wss://)."
        );
        assert_eq!(
            rejection(form("Desk", FeedKind::Rest, "", vec![FeedChannel::Ticker],)),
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
                format,
                symbol: "",
                mapping_json,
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
