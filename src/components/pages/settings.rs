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
        self.market_transport = other.market_transport.clone();
        // The transport preference is read at every bridge start, so it is pushed
        // here — the one place settings are committed — instead of requiring a
        // restart. Which *source* a pane uses is the pane's own `source` key; there
        // is no app-wide market source left to push.
        self.apply_market_transport();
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

    /// Push this editor state's transport preference into the market layer.
    ///
    /// Built as a record so the normalisation happens once, in
    /// [`apply_market_transport_from_record`], however the value got here.
    pub fn apply_market_transport(&self) {
        apply_market_transport_from_record(&SettingsData {
            market_transport: Some(self.market_transport.to_string()),
            ..Default::default()
        });
    }

    pub fn to_settings_data(&self) -> SettingsData {
        SettingsData {
            server_url: crate::data::client::normalize_api_origin(&self.server_url),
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

/// The source sentence: one static line describing the model this page implements.
///
/// `ccxt` is the built-in provider for every exchange and the default for every pane;
/// a declared feed is just another source a pane may choose, and panes on different
/// sources run side by side. Nothing here selects a source for the whole app any more,
/// so the line explains rather than reports.
const MARKET_STATUS_LINE: &str =
    "Prices come from ccxt by default — each pane can pick a declared feed of its own.";
/// Stored value for the socket transport.
///
/// The connection screen has no transport control — a declared feed names its own
/// transport, and the venue prefers a socket — but `FINTER_MARKET_TRANSPORT` is still
/// honoured and the value is still stored, so the vocabulary stays here.
const MARKET_TRANSPORT_WS: &str = "ws";
/// Stored value for the REST pollers. See [`MARKET_TRANSPORT_WS`].
const MARKET_TRANSPORT_REST: &str = "rest";
/// The built-in source's row: its label and the word that says it cannot be removed.
///
/// The label is the provider's own name. It is one row for the whole venue matrix,
/// because ccxt is the provider behind every exchange and the pane's `exchange` key
/// already names which venue it reads.
const VENUE_ROW_LABEL: &str = "ccxt";
const VENUE_ROW_BADGE: &str = "built in";
/// What the account backend is for, in the words the bottom line uses.
const BACKEND_ROLE: &str = "sign-in, credits, alerts, news — no market data";

/// Normalise a stored `marketTransport`; an absent or unknown value means the socket.
fn normalise_market_transport(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case(MARKET_TRANSPORT_REST) => {
            MARKET_TRANSPORT_REST.to_string()
        }
        _ => MARKET_TRANSPORT_WS.to_string(),
    }
}

/// Apply the transport preference stored in a settings record.
///
/// The one implementation behind every seeding point: the startup loader (which has a
/// [`SettingsData`] in hand and must run this **before** any pane or bridge is built),
/// [`SettingsPage::new_with_data`], and `AppSettings::apply_cloud_fields` (the live
/// commit path). The *source* is not here any more: each pane carries its own `source`
/// key, so there is no app-wide value to apply.
pub(crate) fn apply_market_transport_from_record(data: &SettingsData) {
    // An absent key stays absent: the market layer then reports the built-in default,
    // which is the truth for a record written before these settings existed.
    let transport = data
        .market_transport
        .as_deref()
        .map(|raw| normalise_market_transport(Some(raw)));
    crate::data::local_market::apply_settings(transport.as_deref());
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

    /// True when the form shows the API-key field.
    ///
    /// Every type shows it: a `Custom` endpoint may sit behind a key too, and a row that
    /// says "needs a key" with no control to set one is a dead end.
    const fn has_key_field(self) -> bool {
        true
    }

    /// True when the vendor refuses an unauthenticated connection.
    ///
    /// Only the two presets do. A `Custom` endpoint may be public, so a custom feed is
    /// selected the moment it is added.
    const fn requires_key(self) -> bool {
        matches!(self, FeedPreset::Polygon | FeedPreset::Databento)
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
    /// The venue this feed serves. Empty keeps the pane's `exchange`.
    venue: &'a str,
    /// The product family it carries. `None` keeps the venue's matrix.
    product: Option<crate::data::products::MarketType>,
    /// The instruments it can serve, as typed (comma or space separated). Empty keeps the
    /// venue's catalog.
    symbols: &'a str,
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
    // The declared universe. Venue and symbols are free text here and validated by the
    // registry, which is where the file's rules live: a duplicate symbol or an unusable
    // venue id comes back as the registry's own reason, shown inline, rather than as a
    // second opinion this form invented.
    let symbols = parse_symbol_list(form.symbols);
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
        venue: form.venue.trim().to_string(),
        product: form.product,
        // A file-only key: the form has no control for it, so an added feed carries the
        // vendor's default and a hand-written class keeps working untouched.
        asset_class: None,
        symbols,
    })
}

/// Split the Symbols field into instruments.
///
/// Commas or whitespace, both accepted, because a pair never contains either; a trailing
/// comma is not an error. Duplicates are left for the registry to refuse, so the operator
/// reads one rule instead of two.
fn parse_symbol_list(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .map(str::to_string)
        .collect()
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
    /// The venue this feed serves, empty to keep the pane's `exchange`.
    venue: SharedString,
    /// The product family it carries; `None` keeps the venue's matrix.
    product: Option<crate::data::products::MarketType>,
    /// The instruments it can serve, comma or space separated.
    symbols: SharedString,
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
    /// The Venue and Symbols controls, created with the rest for the same reason.
    venue_input: Option<FormInput>,
    symbols_input: Option<FormInput>,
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
            venue: SharedString::default(),
            product: None,
            symbols: SharedString::default(),
            mapping_json: SharedString::default(),
            editing_backend: false,
            backend_url: SharedString::default(),
            backend_feedback: None,
            api_key_input: None,
            label_input: None,
            url_input: None,
            symbol_input: None,
            dataset_input: None,
            venue_input: None,
            symbols_input: None,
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
        if self.venue_input.is_none() {
            let input = form_input(window, cx, "binance", |state| &mut state.venue);
            self.venue_input = Some(input);
        }
        if self.symbols_input.is_none() {
            let input = form_input(window, cx, "BTC/USDT, ETH/USDT", |state| &mut state.symbols);
            self.symbols_input = Some(input);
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
            (self.venue_input.as_ref(), self.venue.clone()),
            (self.symbols_input.as_ref(), self.symbols.clone()),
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
        self.venue = SharedString::default();
        self.product = None;
        self.symbols = SharedString::default();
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
            // A preset is one vendor's endpoint, not a universe: it leaves these three
            // keys to the file, so a hidden field can never reach `feeds.json`.
            venue: if preset.is_preset() {
                ""
            } else {
                self.venue.as_ref()
            },
            product: if preset.is_preset() {
                None
            } else {
                self.product
            },
            symbols: if preset.is_preset() {
                ""
            } else {
                self.symbols.as_ref()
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
/// The built-in provider and every declared feed are laid out the same way. There is no
/// selection to show: the rows describe what is available, and a pane picks from them.
fn market_row(
    label: String,
    badges: Vec<AnyElement>,
    actions: Vec<AnyElement>,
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

/// The market-data section: one status line, the built-in provider, and every declared
/// feed.
///
/// Nothing here selects a source for the whole app. `ccxt` is the provider behind every
/// exchange and the default source of every pane; a declared feed is one more source a
/// pane may point at, and panes on different sources run side by side. The rows are
/// therefore informational — what a feed is called, what it decodes, whether its
/// handshake key is stored — plus the two actions that belong to the *file*: add and
/// remove. Which source a module actually uses is the pane's own `source` key, set from
/// that module's settings popup.
fn market_data_section(state: Entity<MarketUiState>, cx: &mut App) -> AnyElement {
    use crate::data::feed_sources;

    let registry = feed_sources::registry();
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
            .child(MARKET_STATUS_LINE),
    );

    if let Some((is_error, message)) = feedback {
        section = section.child(market_feedback_banner(is_error, message, cx));
    }

    // The built-in provider: read-only. It cannot be removed and it is not something the
    // user added, so it carries a badge and no buttons at all.
    section = section.child(market_row(
        VENUE_ROW_LABEL.to_string(),
        vec![market_pill(VENUE_ROW_BADGE, MarketBadge::Row, cx)],
        Vec::new(),
        cx,
    ));

    for feed in registry.feeds() {
        let mut badges = vec![market_pill(feed.format.as_str(), MarketBadge::Row, cx)];
        // Only a vendor that authenticates has a key state worth reporting; a key the file
        // still carries as a plaintext header counts as saved, because the handshake
        // reads it.
        if format_requires_key(feed.format) {
            let key_state = feed_key_state(
                crate::data::feed_keys::has(&feed.id),
                feed.apikey().is_some(),
            );
            badges.push(market_pill(
                key_state,
                match key_state {
                    "key saved" => MarketBadge::Choice,
                    _ => MarketBadge::Row,
                },
                cx,
            ));
        }
        // The id is the value a pane's `source` key stores, so the row spells it out:
        // that is how a user connects this row to the popup's Source section.
        let value = crate::data::source_catalog::MarketSourceId::Feed(feed.id.clone()).as_str();
        let mut actions = Vec::new();
        let remove_state = state.clone();
        let remove_id = feed.id.clone();
        actions.push(
            Button::new(SharedString::from(format!("remove-market-source-{value}")))
                .small()
                .outline()
                .icon(Icon::default().path(crate::components::ui::TRASH_ICON))
                .tooltip("Remove feed")
                .on_click(move |_, _, cx| {
                    remove_market_feed(&remove_state, remove_id.clone(), cx);
                })
                .into_any_element(),
        );
        section = section.child(market_row(
            format!("{} ({value})", feed.label),
            badges,
            actions,
            cx,
        ));
    }

    if adding {
        section = section.child(market_add_form(state.clone(), cx));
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
fn market_add_form(state: Entity<MarketUiState>, cx: &mut App) -> AnyElement {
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

        // The declared universe. All three are optional and all three mean the same
        // thing when empty: the pane's `exchange` and the venue's catalog decide, which
        // is what every feed written before these keys did.
        let (venue_input, symbols_input) = {
            let ui = state.read(cx);
            (
                ui.venue_input.as_ref().map(|input| input.input.clone()),
                ui.symbols_input.as_ref().map(|input| input.input.clone()),
            )
        };
        if let (Some(venue_input), Some(symbols_input)) = (venue_input, symbols_input) {
            form = form.child(market_form_row(
                "Venue",
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(320.))
                    .child(gpui_component::input::Input::new(&venue_input).small()),
                cx,
            ));
            form = form.child(market_form_note(
                "The venue this feed serves, e.g. `binance` or a vendor venue such as \
                 `databento-glbx`. Empty keeps the pane's exchange, so the feed is a \
                 transport only; set it and the pane, its header and its `{exchange}` \
                 templates read this venue instead.",
                cx,
            ));

            let product = state.read(cx).product;
            let product_state = state.clone();
            let mut product_chips = vec![market_choice(
                SharedString::from("add-feed-product-any"),
                "Any",
                product.is_none(),
                move |_, cx| {
                    product_state.update(cx, |state, _| state.product = None);
                    cx.refresh_windows();
                },
            )];
            for value in crate::data::products::MarketType::ALL {
                let chip_state = state.clone();
                product_chips.push(market_choice(
                    SharedString::from(format!("add-feed-product-{}", value.as_str())),
                    value.as_str(),
                    product == Some(value),
                    move |_, cx| {
                        chip_state.update(cx, |state, _| state.product = Some(value));
                        cx.refresh_windows();
                    },
                ));
            }
            form = form.child(market_form_row(
                "Product",
                market_choice_row(product_chips),
                cx,
            ));
            form = form.child(market_form_note(
                "The product family this feed carries: spot, swap or future. Empty keeps \
                 the venue's matrix. Set it and the pane's Type section offers this one \
                 family instead of the venue's products.",
                cx,
            ));

            form = form.child(market_form_row(
                "Symbols",
                div()
                    .w_full()
                    .min_w_0()
                    .child(gpui_component::input::Input::new(&symbols_input).small()),
                cx,
            ));
            form = form.child(market_form_note(
                "The instruments this feed serves, comma or space separated \
                 (BTC/USDT, ETH/USDT). Empty keeps the venue's catalog. Set them and a \
                 pane can only pick one of these; one outside the list says so instead of \
                 showing another instrument's data.",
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
                        save_source(&save_state, cx);
                    }),
            ),
    )
    .into_any_element()
}

/// Validate and save whatever the inline form currently holds.
///
/// The feed is written first and the key second: a key without a feed would be a secret
/// nothing can reach. A preset saved without a key is allowed — its row then says
/// "needs a key" — but the vendor will refuse the handshake until one is saved.
fn save_source(state: &Entity<MarketUiState>, cx: &mut App) {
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
    // Adding a feed does not point anything at it: there is no app-wide source, and a
    // pane's `source` is the pane's own key. The row says where to pick it instead.
    let ready = !preset.requires_key() || crate::data::feed_keys::has(&spec.id);
    let value = crate::data::source_catalog::MarketSourceId::Feed(spec.id.clone()).as_str();

    state.update(cx, |state, _| {
        state.feedback = Some(match &key_error {
            Some(err) => (true, err.clone()),
            None => (
                false,
                match ready {
                    true => format!(
                        "Added feed `{}`. Pick `{value}` in a pane's settings to use it.",
                        spec.label
                    ),
                    false => format!(
                        "Added feed `{}`. It needs a key before it can serve market data; \
                         until then its panes will say so.",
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

/// True when a feed on this format cannot handshake without a key, so its row reports the
/// key state. Other formats say nothing: a missing key is not a problem for them.
fn format_requires_key(format: PayloadFormat) -> bool {
    matches!(format, PayloadFormat::Polygon | PayloadFormat::Databento)
}

/// Delete a feed and its stored key.
///
/// The credential belongs to that feed alone, so it goes with it: a key nothing can reach
/// is a secret left behind. Panes still naming the removed feed are not rewritten here —
/// a layout is a user file, so the fallback happens at read time and the pane says so.
fn remove_market_feed(state: &Entity<MarketUiState>, id: String, cx: &mut App) {
    match crate::data::feed_sources::remove_feed(&id) {
        Ok(removed) => {
            if removed {
                let _ = crate::data::feed_keys::remove(&id);
            }
            state.update(cx, |state, _| {
                state.feedback = Some(if !removed {
                    (true, format!("Feed `{id}` was not in feeds.json."))
                } else {
                    // Any pane still naming it falls back to ccxt and says why; the
                    // layout itself is left alone because it is the user's file.
                    (
                        false,
                        format!(
                            "Removed feed `{id}`. Panes that used it now read from ccxt and \
                             say so in their settings."
                        ),
                    )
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
/// The origin is validated like any other settings value, and saving it never touches a
/// pane's source: the backend carries sign-in, credits, alerts and news, and where market
/// data comes from is each pane's own `source` key.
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
        // The settings record is the source of truth for the transport preference
        // until the page commits a change. Startup already applies it before any pane
        // is built; doing it again here keeps a page opened against a refreshed record
        // consistent with itself. The market *source* is not in that record any more:
        // it lives in each pane's own `source` key.
        apply_market_transport_from_record(data);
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
    fn build_market_data_group(&self) -> SettingGroup {
        let row_state = self.market.clone();
        SettingGroup::new()
            .title("Market data")
            .item(SettingItem::render(move |_, _, cx| {
                market_data_section(row_state.clone(), cx)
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

        let backend_settings = settings;
        let backend_cloud = cloud;
        let backend_state = self.market.clone();

        SettingPage::new("APIs Management")
            .description(
                "Connections, smallest first: the venue, a feed and its key, your exchange \
                 keys, and the account backend. Everything here stays on this machine.",
            )
            .group(self.build_market_data_group())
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
        FeedPreset, MARKET_TRANSPORT_REST, MARKET_TRANSPORT_WS, PayloadFormat, agent_provider_name,
        mask_agent_key, move_startup_id_step, normalise_market_transport, reorder_startup_id,
    };
    use crate::data::local_market::PrefOrigin;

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
    fn a_settings_record_without_a_transport_means_the_socket() {
        // Absent = the built-in default, which is what a guest record looks like. There
        // is no market-source key to normalise: the source is per pane now.
        assert_eq!(normalise_market_transport(None), MARKET_TRANSPORT_WS);
        assert_eq!(normalise_market_transport(Some("")), MARKET_TRANSPORT_WS);
        assert_eq!(normalise_market_transport(Some("   ")), MARKET_TRANSPORT_WS);
    }

    #[test]
    fn stored_market_values_are_normalised_to_the_offered_vocabulary() {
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
    fn the_status_line_describes_the_provider_model() {
        use crate::data::source_catalog::{self, MarketSourceId};

        // One static sentence, and it says the three things the page's rows now mean:
        // ccxt is the default, the choice is per pane, and a declared feed is the
        // alternative. No app-wide selection is claimed, because there is none.
        let line = super::MARKET_STATUS_LINE;
        assert!(line.contains("ccxt"), "the default is named: {line}");
        assert!(
            line.contains("pane"),
            "the choice belongs to a pane, not the app: {line}"
        );
        assert!(
            line.contains("feed"),
            "a declared feed is the alternative source: {line}"
        );

        // The rows the line describes come from the catalog, so the page and the pane
        // popup cannot disagree about what a source is called.
        assert_eq!(super::VENUE_ROW_LABEL, MarketSourceId::Ccxt.as_str());
        assert_eq!(
            source_catalog::sources()
                .first()
                .map(|entry| entry.id.as_str()),
            Some(MarketSourceId::Ccxt.as_str())
        );
    }

    #[test]
    fn the_list_starts_with_the_venue_and_a_feed_row_says_whether_it_has_a_key() {
        // The first row is the built-in provider, and the word on it says it is not
        // something the user added. One row covers every exchange: ccxt is the provider
        // behind all of them, and the pane's `exchange` names the venue.
        assert_eq!(super::VENUE_ROW_LABEL, "ccxt");
        assert_eq!(super::VENUE_ROW_BADGE, "built in");

        // Every other row carries the state of its handshake credential, and nothing
        // more: a key the file still holds as a plaintext header is a saved key too,
        // because the handshake reads it. Only a format that authenticates shows the
        // badge at all.
        assert_eq!(super::feed_key_state(true, false), "key saved");
        assert_eq!(super::feed_key_state(false, false), "needs a key");
        assert_eq!(super::feed_key_state(false, true), "key saved");
    }

    #[test]
    fn a_plaintext_apikey_header_is_still_a_working_key() {
        use crate::data::feed_sources;

        // A feed written by hand may carry its vendor key in the header map. That keeps
        // working — the handshake reads the header the file declares — and the row reports
        // it as a saved key rather than nagging for one.
        let registry = feed_sources::parse_registry(
            r#"{"feeds":[{"id":"desk","label":"Desk","kind":"ws",
                 "url":"wss://desk.example/stream","channels":["ticker"],
                 "format":"polygon","symbol":"X:{symbol}","poll_ms":1500,
                 "rest":{"ticker":"https://desk.example/tick"},
                 "headers":{"apikey":"secret-key","X-Team":"desk"}}]}"#,
        );
        let desk = registry.get("desk").expect("the feed parses");
        assert_eq!(desk.apikey(), Some("secret-key"));
        assert_eq!(
            super::feed_key_state(false, desk.apikey().is_some()),
            "key saved"
        );

        // Only a format that authenticates reports a key state; a public endpoint has none
        // to report.
        assert!(super::format_requires_key(PayloadFormat::Polygon));
        assert!(super::format_requires_key(PayloadFormat::Databento));
        assert!(!super::format_requires_key(PayloadFormat::Native));
        assert!(!super::format_requires_key(PayloadFormat::Mapped));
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
    fn a_retired_market_source_loads_and_is_never_written_again() {
        use crate::data::models::SettingsData;

        // A record written by a build that still had an app-wide market source: the
        // value must load without error, must not reach any part of the app, and must
        // stop being written. The transport beside it is still real.
        let raw = r#"{
            "marketSource": "feed:desk",
            "marketTransport": "rest",
            "theme": "gruvbox",
            "someFutureKey": {"nested": [1, 2, 3]}
        }"#;
        let data: SettingsData = serde_json::from_str(raw).expect("an old record must load");
        assert_eq!(data.market_transport.as_deref(), Some("rest"));
        // The retired key lands in the pass-through map, which is where every unknown key
        // goes — nothing reads it as a preference.
        assert!(data.additional.contains_key("someFutureKey"));

        let written = serde_json::to_value(&data).expect("serialise");
        assert_eq!(written["marketTransport"], "rest");
        assert_eq!(
            written["someFutureKey"]["nested"],
            serde_json::json!([1, 2, 3])
        );
        // The page's own write path is what drops the retired key: it is built from the
        // settings the editor holds, which has no source field at all.
        let editor = AppSettings::default();
        let fresh = serde_json::to_value(editor.to_settings_data()).expect("serialise");
        assert!(
            fresh.get("marketSource").is_none(),
            "the settings record no longer carries a market source: {fresh}"
        );

        // A record from before the key existed has neither, and a write adds only what
        // this build owns.
        let legacy: SettingsData = serde_json::from_str(r#"{"theme":"nord"}"#).expect("parse");
        assert_eq!(legacy.market_transport, None);
        let written = serde_json::to_value(&legacy).expect("serialise");
        assert_eq!(written["theme"], "nord");
        assert!(written.get("marketSource").is_none() || written["marketSource"].is_null());
    }

    #[test]
    fn the_startup_path_applies_the_stored_transport() {
        use crate::data::local_market::{self, TransportChoice};
        use crate::data::models::SettingsData;

        // The preference is process-wide, so this test serialises on the guard every
        // module shares (a private lock here would not exclude `local_market`'s own
        // preference test) and restores the default before returning.
        let _guard = crate::data::test_support::market_globals();
        if std::env::var(crate::data::pro_stream::TRANSPORT_ENV).is_ok() {
            // The environment outranks the record by design, and it is read once per
            // process; `local_market`'s precedence matrix covers that case purely.
            return;
        }

        // The exact call `MainView::start_restore` makes, and nothing else: no settings
        // page, no commit. A record written by an older build still carries
        // `marketSource`; it must load, be ignored, and leave no trace in the market
        // layer — the transport beside it is the only field still applied.
        let old: SettingsData =
            serde_json::from_str(r#"{"marketSource":"feed:desk","marketTransport":"rest"}"#)
                .expect("a record with the retired key must still load");
        super::apply_market_transport_from_record(&old);
        assert_eq!(
            local_market::transport_preference().value,
            TransportChoice::Rest
        );
        assert_eq!(
            local_market::transport_preference().origin,
            PrefOrigin::Settings
        );

        // A record from before this setting existed means the defaults — not "whatever
        // was applied last".
        super::apply_market_transport_from_record(&SettingsData::default());
        assert_eq!(
            local_market::transport_preference().value,
            TransportChoice::Ws
        );
        assert_eq!(
            local_market::transport_preference().origin,
            PrefOrigin::Default
        );

        // The editor state uses the same implementation: `apply_cloud_fields` on every
        // commit, and this method for anything that holds an `AppSettings`.
        let editor = AppSettings {
            market_transport: "rest".into(),
            ..AppSettings::default()
        };
        editor.apply_market_transport();
        assert_eq!(
            local_market::transport_preference().value,
            TransportChoice::Rest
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

        // Every type can be given a key; only Custom asks for the rest.
        for preset in [FeedPreset::Polygon, FeedPreset::Databento] {
            assert!(preset.is_preset());
            assert!(preset.has_key_field());
            assert!(preset.requires_key());
            assert!(!preset.advanced_visible());
        }
        assert!(!FeedPreset::Custom.is_preset());
        assert!(FeedPreset::Custom.has_key_field());
        assert!(!FeedPreset::Custom.requires_key());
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

    /// Source of this file before its test module, compiled in so the checks below need
    /// no filesystem.
    fn production_source() -> &'static str {
        const SETTINGS_SOURCE: &str = include_str!("settings.rs");
        let end = SETTINGS_SOURCE
            .find("#[cfg(test)]")
            .expect("the test module is where the production source ends");
        &SETTINGS_SOURCE[..end]
    }

    #[test]
    fn the_page_has_no_app_wide_source_switch() {
        // The source is per pane, so this page must not offer a global one: no `Use`
        // button, no stored field, no process-wide preference. A source scan is the only
        // way to hold a UI builder to that — the buttons are anonymous elements with no
        // handle to assert against.
        let source = production_source();
        for retired in [
            "use-market-source",
            "market_source",
            "MARKET_SOURCE_LOCAL",
            "source_preference",
            "feed_source_value",
            "normalise_market_source",
            "source_after_removing",
            "select_after_saving",
            "in use",
        ] {
            assert!(
                !source.contains(retired),
                "settings.rs still carries the retired app-wide source (`{retired}`)"
            );
        }

        // What the page still owns: the feed file (add, save, remove) and the badges that
        // describe a row. Only the buttons changed.
        for kept in [
            "add-market-source",
            "save-market-source",
            "cancel-market-source",
            "remove-market-source-",
            "feed_key_state",
        ] {
            assert!(source.contains(kept), "the feed list still needs `{kept}`");
        }
        // No button writes a source: the only source value on the page is the read-only
        // provider label and the `feed:<id>` a row prints.
        assert!(!source.contains(".market_source"), "no field left to write");
    }

    #[test]
    fn the_account_backend_never_becomes_a_market_source() {
        use crate::data::source_catalog::{self, MarketSourceId};

        // There is no market-source value that names the account backend: the catalog
        // offers the provider and the declared feeds, and a pane's `source` is only ever
        // one of those. Pointing the account origin somewhere else therefore cannot
        // leave a pane without a market-data source.
        for entry in source_catalog::sources() {
            assert!(
                matches!(entry.id, MarketSourceId::Ccxt | MarketSourceId::Feed(_)),
                "`{}` is not a market-data source",
                entry.id.as_str()
            );
        }
        // Every spelling a settings file or a layout might carry, and what each means:
        // the provider's own names (and the retired settings spellings) read as ccxt,
        // everything else names nothing and the pane keeps the provider by default.
        for (stored, expected) in [
            ("", None),
            ("  ", None),
            ("ccxt", Some(MarketSourceId::Ccxt)),
            ("local", Some(MarketSourceId::Ccxt)),
            ("auto", Some(MarketSourceId::Ccxt)),
            ("venue:binance", Some(MarketSourceId::Ccxt)),
            ("feed:desk", Some(MarketSourceId::feed("desk"))),
            ("feed:", None),
            ("gateway", None),
            ("carrier-pigeon", None),
        ] {
            assert_eq!(
                MarketSourceId::parse(stored),
                expected,
                "`{stored}` must never name anything but the provider or a feed"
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
                venue: "",
                product: None,
                symbols: "",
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
    fn a_feed_form_carries_the_declared_universe() {
        use super::{FeedFormValues, feed_draft_from_form, parse_symbol_list};
        use crate::data::feed_sources::{FeedChannel, FeedKind};
        use crate::data::products::MarketType;

        let form = |venue: &'static str,
                    product: Option<MarketType>,
                    symbols: &'static str|
         -> FeedFormValues<'static> {
            FeedFormValues {
                label: "Vendor",
                kind: FeedKind::Ws,
                url: "wss://feed.example/stream",
                channels: vec![FeedChannel::Ticker],
                format: PayloadFormat::Native,
                symbol: "",
                mapping_json: "",
                dataset: "",
                venue,
                product,
                symbols,
            }
        };

        // Venue and product are trimmed and written; the symbol list accepts commas or
        // whitespace, so both of the ways an operator writes it work.
        let draft = feed_draft_from_form(form(
            " Databento-glbx ",
            Some(MarketType::Future),
            "ES/USD, NQ/USD  CL/USD",
        ))
        .expect("valid form");
        assert_eq!(draft.venue, "Databento-glbx", "lowercased on write");
        assert_eq!(draft.product, Some(MarketType::Future));
        assert_eq!(
            draft.symbols,
            vec!["ES/USD", "NQ/USD", "CL/USD"],
            "a pair never contains a comma or a space"
        );
        // The file-only asset class is never invented by the form.
        assert_eq!(draft.asset_class, None);

        // Empty means "the pane and the venue decide", which is the older behaviour.
        let bare = feed_draft_from_form(form("", None, "  ,  ")).expect("valid form");
        assert!(bare.venue.is_empty());
        assert_eq!(bare.product, None);
        assert!(bare.symbols.is_empty());

        // The splitter alone, so a stray comma is not an instrument.
        assert_eq!(
            parse_symbol_list("BTC/USDT,,ETH/USDT,"),
            ["BTC/USDT", "ETH/USDT"]
        );
        assert!(parse_symbol_list("").is_empty());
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
                venue: "",
                product: None,
                symbols: "",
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
