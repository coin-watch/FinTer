use crate::data::update_manager::UpdateManager;
use crate::data::version::UpdateState;
use gpui::{
    Context, EventEmitter, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::theme::ActiveTheme;
use gpui_component::{Sizable, h_flex, v_flex};
use std::sync::Arc;

/// Event emitted by the update banner/toast content.
pub enum UpdateBannerEvent {
    /// User clicked "Download" — MainView should start the download.
    DownloadRequested,
    /// User clicked "Install" — MainView should install the downloaded update.
    InstallRequested(String),
    /// User clicked "Restart Now" after update installation.
    RestartRequested,
    /// User dismissed the banner.
    Dismissed,
    /// User clicked "Check Now" (from idle/failed state).
    CheckRequested,
}

impl EventEmitter<UpdateBannerEvent> for UpdateBanner {}

/// Compact update control embedded as the `content` of a persistent toast.
///
/// The notification shell already provides the card, border and close button,
/// so this renders only the state-specific body and actions. `MainView` keeps
/// the entity alive and notifies it from the existing download-progress poll so
/// the bar updates without re-pushing the notification.
pub struct UpdateBanner {
    update_manager: Arc<UpdateManager>,
}

impl UpdateBanner {
    pub fn new(update_manager: Arc<UpdateManager>) -> Self {
        Self { update_manager }
    }
}

impl Render for UpdateBanner {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.update_manager.state();
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;

        match state {
            UpdateState::Idle | UpdateState::Checking => div().id("update-toast-idle"),
            UpdateState::Available(info) => {
                let version = info.version.clone();
                let changelog_preview = info
                    .changelog
                    .as_deref()
                    .unwrap_or("Bug fixes and improvements")
                    .lines()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ");

                v_flex()
                    .id("update-toast")
                    .w_full()
                    .min_w_0()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("Update v{version} available")),
                    )
                    .child(div().text_xs().text_color(muted).child(changelog_preview))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new("download-update")
                                    .label("Download")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|_this, _event, _window, cx| {
                                        cx.emit(UpdateBannerEvent::DownloadRequested);
                                    })),
                            )
                            .child(
                                Button::new("dismiss-update")
                                    .label("Later")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|_this, _event, _window, cx| {
                                        cx.emit(UpdateBannerEvent::Dismissed);
                                    })),
                            ),
                    )
            }
            UpdateState::Downloading { version, progress } => {
                let pct = (progress * 100.0) as u32;

                v_flex()
                    .id("update-toast")
                    .w_full()
                    .min_w_0()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("Downloading v{version}...")),
                            )
                            .child(div().text_xs().text_color(muted).child(format!("{pct}%"))),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(4.0))
                            .bg(muted.opacity(0.2))
                            .rounded(px(2.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .bg(cx.theme().primary)
                                    .w(gpui::relative(progress as f32)),
                            ),
                    )
            }
            UpdateState::ReadyToInstall { version, path } => {
                if let Some(progress) = self.update_manager.install_progress() {
                    let pct = (progress * 100.0).round() as u32;
                    return v_flex()
                        .id("update-toast")
                        .w_full()
                        .min_w_0()
                        .gap(px(6.0))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(format!("Installing v{version}…")),
                                )
                                .child(div().text_xs().text_color(muted).child(format!("{pct}%"))),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(4.0))
                                .bg(muted.opacity(0.2))
                                .rounded(px(2.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .bg(cx.theme().primary)
                                        .w(gpui::relative(progress as f32)),
                                ),
                        );
                }

                let install_path = path.clone();

                v_flex()
                    .id("update-toast")
                    .w_full()
                    .min_w_0()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("v{version} ready to install")),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new("install-update")
                                    .label("Install Now")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(move |_this, _event, _window, cx| {
                                        cx.emit(UpdateBannerEvent::InstallRequested(
                                            install_path.clone(),
                                        ));
                                    })),
                            )
                            .child(
                                Button::new("dismiss-install")
                                    .label("Later")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|_this, _event, _window, cx| {
                                        cx.emit(UpdateBannerEvent::Dismissed);
                                    })),
                            ),
                    )
            }
            UpdateState::RestartRequired { version } => v_flex()
                .id("update-toast")
                .w_full()
                .min_w_0()
                .gap(px(6.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("v{version} installed")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Restart FinTer to apply the update."),
                )
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("restart-app")
                                .label("Restart Now")
                                .small()
                                .primary()
                                .on_click(cx.listener(|_this, _event, _window, cx| {
                                    cx.emit(UpdateBannerEvent::RestartRequested);
                                })),
                        )
                        .child(
                            Button::new("dismiss-restart")
                                .label("Later")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|_this, _event, _window, cx| {
                                    cx.emit(UpdateBannerEvent::Dismissed);
                                })),
                        ),
                ),
            UpdateState::Failed(msg) => v_flex()
                .id("update-toast")
                .w_full()
                .min_w_0()
                .gap(px(6.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Update failed"),
                )
                .child(div().text_xs().text_color(danger).child(msg))
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("retry-update")
                                .label("Retry")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|_this, _event, _window, cx| {
                                    cx.emit(UpdateBannerEvent::CheckRequested);
                                })),
                        )
                        .child(
                            Button::new("dismiss-error")
                                .label("Dismiss")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|_this, _event, _window, cx| {
                                    cx.emit(UpdateBannerEvent::Dismissed);
                                })),
                        ),
                ),
        }
    }
}
