//! Notification History secondary sidebar.
//!
//! A compact, scrollable audit log of every toast FinTer has raised. Entries
//! come from the local-only [`crate::data::notification_history`] store and are
//! shown newest first.

use chrono::{Local, TimeZone};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::theme::{ActiveTheme, ThemeColor};
use gpui_component::{Icon, Sizable, h_flex, v_flex};

use crate::components::mainview::MainView;
use crate::data::notification_history::{self, NotificationEntry};

pub fn build_notification_history_content(cx: &mut Context<MainView>) -> impl IntoElement {
    let entries = notification_history::entries();
    let colors = cx.theme().colors;
    let count = entries.len();

    let header = h_flex()
        .w_full()
        .h(px(32.0))
        .flex_shrink_0()
        .px(px(12.0))
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(colors.border.opacity(0.5))
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(colors.muted_foreground)
                        .child("RECENT"),
                )
                .when(count > 0, |this| {
                    this.child(
                        div()
                            .text_size(px(9.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(colors.muted_foreground.opacity(0.7))
                            .child(count.to_string()),
                    )
                }),
        )
        .when(count > 0, |this| {
            this.child(
                Button::new("notification-history-clear")
                    .ghost()
                    .xsmall()
                    .label("Clear")
                    .on_click(cx.listener(|_this, _event, _window, cx| {
                        notification_history::clear();
                        cx.notify();
                    })),
            )
        });

    let body = if entries.is_empty() {
        render_empty(colors).into_any_element()
    } else {
        let mut list = v_flex()
            .id("notification-history-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();

        for entry in &entries {
            list = list.child(render_row(entry, &colors));
        }
        list.into_any_element()
    };

    v_flex().h_full().min_h_0().child(header).child(body).child(
        h_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(12.0))
            .py(px(8.0))
            .gap(px(6.0))
            .items_center()
            .border_t_1()
            .border_color(colors.border.opacity(0.4))
            .child(
                Icon::default()
                    .path("icons/hard-drive.svg")
                    .size_3()
                    .text_color(colors.muted_foreground.opacity(0.7)),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(colors.muted_foreground.opacity(0.8))
                    .child("Stored locally on this device."),
            ),
    )
}

fn render_empty(colors: ThemeColor) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .px(px(20.0))
        .child(
            div()
                .w(px(34.0))
                .h(px(34.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(colors.sidebar_accent)
                .child(
                    Icon::default()
                        .path("icons/bell.svg")
                        .size_5()
                        .text_color(colors.muted_foreground),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.foreground)
                .child("No notifications yet."),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(colors.muted_foreground)
                .child("Alerts, orders, and system updates will appear here."),
        )
}

fn render_row(entry: &NotificationEntry, colors: &ThemeColor) -> impl IntoElement {
    let (icon_path, accent) = kind_style(&entry.kind, colors);
    let heading = entry
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| category_label(&entry.category));
    let time = format_time(entry.timestamp_ms);
    let tag = format!(
        "{} · {}",
        category_label(&entry.category),
        kind_label(&entry.kind)
    );

    h_flex()
        .w_full()
        .items_start()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(colors.border.opacity(0.25))
        .hover(|style| style.bg(colors.list_hover))
        .child(
            div()
                .w(px(18.0))
                .h(px(18.0))
                .mt(px(1.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(accent.opacity(0.12))
                .child(Icon::default().path(icon_path).size_3().text_color(accent)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_baseline()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.foreground)
                                .child(heading),
                        )
                        .when(!time.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(9.0))
                                    .text_color(colors.muted_foreground.opacity(0.75))
                                    .child(time),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(colors.muted_foreground)
                        .child(entry.message.clone()),
                )
                .child(
                    div()
                        .text_size(px(8.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.muted_foreground.opacity(0.6))
                        .child(tag),
                ),
        )
}

fn kind_style(kind: &str, colors: &ThemeColor) -> (&'static str, Hsla) {
    match kind {
        "success" => ("icons/circle-check.svg", colors.success),
        "warning" => ("icons/triangle-alert.svg", colors.warning),
        "error" => ("icons/circle-x.svg", colors.danger),
        _ => ("icons/info.svg", colors.info),
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "success" => "Success",
        "warning" => "Warning",
        "error" => "Error",
        _ => "Info",
    }
}

fn category_label(category: &str) -> String {
    let mut chars = category.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Notification".to_string(),
    }
}

fn format_time(timestamp_ms: i64) -> String {
    let Some(dt) = Local.timestamp_millis_opt(timestamp_ms).single() else {
        return String::new();
    };
    if dt.date_naive() == Local::now().date_naive() {
        dt.format("%H:%M:%S").to_string()
    } else {
        dt.format("%b %d %H:%M").to_string()
    }
}
