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
use std::sync::Arc;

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

    pub fn to_settings_data(&self) -> SettingsData {
        SettingsData {
            server_url: crate::data::client::normalize_api_origin(&self.server_url),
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

pub struct SettingsPage {
    settings: Entity<AppSettings>,
    committed: Entity<AppSettings>,
    cloud_sync_state: Entity<CloudSyncState>,
    on_change: OnChangeFn,
    on_channel_selected: OnChangeFn,
    api_management: Entity<ApiManagementView>,
    /// Edit/delete UI state for the connected AI provider.
    agent_provider: Entity<AgentProviderState>,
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
            dashboards: Vec::new(),
        }
    }

    pub fn new_with_data(
        data: &SettingsData,
        profile: crate::data::tab_settings::TabProfile,
        cx: &mut App,
    ) -> Self {
        Self {
            settings: cx.new(|_| AppSettings::from_settings_data(data, profile)),
            committed: cx.new(|_| AppSettings::from_settings_data(data, profile)),
            cloud_sync_state: cx.new(|_| CloudSyncState::default()),
            on_change: None,
            on_channel_selected: None,
            api_management: cx.new(|cx| ApiManagementView::new(cx)),
            agent_provider: cx.new(|_| AgentProviderState::default()),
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

    #[allow(dead_code)]
    fn trigger_on_change(&self, cx: &mut App) {
        if let Some(ref callback) = self.on_change {
            callback(cx);
        }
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
            .page(self.build_network_page(settings.clone(), cloud.clone()))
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

    fn build_network_page(&self, settings: Entity<AppSettings>, cloud: CloudSync) -> SettingPage {
        let settings_clone = settings.clone();

        SettingPage::new("Network & Server")
            .description("Configure backend server API endpoint for cloud sync and account features. Changes are saved automatically.")
            .group(
                SettingGroup::new()
                    .title("Backend Service")
                    .item(
                        SettingItem::new(
                            "API Server URL",
                            SettingField::input(
                                {
                                    let settings = settings_clone.clone();
                                    move |cx| settings.read(cx).server_url.clone()
                                },
                                {
                                    let settings = settings_clone.clone();
                                    let cloud = cloud.clone();
                                    move |value: SharedString, cx| {
                                        settings.update(cx, |s, _| s.server_url = value);
                                        cloud.commit(cx);
                                    }
                                },
                            )
                            .default_value(SharedString::from(crate::data::client::default_api_url())),
                        )
                        .description("URL of your API backend. Configure an endpoint for market data streaming and account synchronization."),
                    ),
            )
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
                                vec![
                                    ("binance".into(), "Binance".into()),
                                    ("coinbase".into(), "Coinbase".into()),
                                    ("kraken".into(), "Kraken".into()),
                                    ("ftx".into(), "FTX".into()),
                                    ("bybit".into(), "Bybit".into()),
                                    ("okx".into(), "OKX".into()),
                                ],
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
    use super::{agent_provider_name, mask_agent_key, move_startup_id_step, reorder_startup_id};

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
    fn apply_cloud_fields_keeps_local_settings() {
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
