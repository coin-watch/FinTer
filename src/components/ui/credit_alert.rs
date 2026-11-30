use crate::data::credits::{CreditExhaustedInfo, CreditStore};
use gpui::*;
use gpui_component::Sizable;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Icon, IconName};

/// Renders a full-pane empty state when a module cannot display data because credits have run out.
pub fn render_credits_exhausted_empty(
    module_name: &str,
    info: Option<&CreditExhaustedInfo>,
    compact: bool,
    theme: &gpui_component::theme::Theme,
) -> Div {
    let billing_url = info.map(|i| i.billing_url.clone()).unwrap_or_else(|| {
        format!(
            "{}/account/credits",
            crate::data::client::service_base_url().trim_end_matches('/')
        )
    });
    let url_clone = billing_url.clone();
    let detail_msg = info.map(|i| i.message.clone()).unwrap_or_else(|| {
        "Market data requests on this module require credits. Your balance has run out.".to_string()
    });

    if compact {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(8.0))
            .gap(px(4.0))
            .bg(theme.colors.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.colors.danger)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(12.0))
                            .text_color(theme.colors.danger),
                    )
                    .child("CREDITS RUN OUT"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(format!("{module_name} paused")),
            )
            .child(
                Button::new(ElementId::Name(
                    format!("credit-manage-compact-{}", module_name).into(),
                ))
                .label("Manage Credits")
                .xsmall()
                .primary()
                .on_click(move |_, _, _| {
                    CreditStore::open_billing_page(Some(&url_clone));
                }),
            )
    } else {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .gap(px(10.0))
            .bg(theme.colors.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(theme.colors.danger.opacity(0.12))
                    .border_1()
                    .border_color(theme.colors.danger.opacity(0.3))
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(13.0))
                            .text_color(theme.colors.danger),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.colors.danger)
                            .child("CREDITS RUN OUT"),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(format!("{module_name} Market Data Paused")),
            )
            .child(
                div()
                    .max_w(px(280.0))
                    .text_xs()
                    .text_align(TextAlign::Center)
                    .text_color(theme.colors.muted_foreground)
                    .child(detail_msg),
            )
            .child(
                Button::new(ElementId::Name(
                    format!("credit-manage-btn-{}", module_name).into(),
                ))
                .label("Manage Credits")
                .small()
                .primary()
                .on_click(move |_, _, _| {
                    CreditStore::open_billing_page(Some(&url_clone));
                }),
            )
    }
}
