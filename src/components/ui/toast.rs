//! Central toast/notification pipeline.
//!
//! Every transient notice in FinTer goes through this module so call sites do
//! not construct `gpui_component::notification::Notification` directly. It
//! adds:
//!
//! - semantic categories (`Alert`, `Order`, `Trade`, `System`) that map to the
//!   user's notification preferences,
//! - singleton helpers backed by `Notification::id::<Marker>()`, so repeated
//!   pushes replace instead of stacking,
//! - render-safe scheduling (`defer`) and non-render pushes (`push`/`push_ctx`).
//!
//! The actual notification layer is mounted by the vendored
//! `gpui_component::Root` (see `gpui-component-patched/FINTER-PATCHES.md`).

use gpui::{AnyElement, AnyWindowHandle, App, Context, ElementId, SharedString, Window};
use gpui_component::WindowExt as _;
use gpui_component::button::Button;
use gpui_component::notification::{Notification, NotificationType};

use crate::data::notification_history;

/// What a toast is about. The three preference-gated categories map directly
/// to the user's `enable_*_notifications` settings; `Alert` is gated per alert
/// by the alert's own `show_toast` flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Alert,
    Order,
    Trade,
    System,
}

impl Category {
    fn enabled(self, cx: &App) -> bool {
        let prefs = cx.try_global::<ToastPrefs>().copied().unwrap_or_default();
        match self {
            Category::Alert => true,
            Category::Order => prefs.order,
            Category::Trade => prefs.trade,
            Category::System => prefs.system,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Category::Alert => "alert",
            Category::Order => "order",
            Category::Trade => "trade",
            Category::System => "system",
        }
    }
}

fn kind_str(kind: NotificationType) -> &'static str {
    match kind {
        NotificationType::Info => "info",
        NotificationType::Success => "success",
        NotificationType::Warning => "warning",
        NotificationType::Error => "error",
    }
}

/// User notification preferences. Defaults to all enabled, matching the
/// backend's `unwrap_or(true)` semantics when a field is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToastPrefs {
    pub order: bool,
    pub trade: bool,
    pub system: bool,
}

impl Default for ToastPrefs {
    fn default() -> Self {
        Self {
            order: true,
            trade: true,
            system: true,
        }
    }
}

impl gpui::Global for ToastPrefs {}

/// Install the current preferences. Uses cheap change detection so it is safe
/// to sync after every settings load/save.
pub fn set_prefs(cx: &mut App, prefs: ToastPrefs) {
    if cx.try_global::<ToastPrefs>() != Some(&prefs) {
        cx.set_global(prefs);
    }
}

/// Read the currently installed preferences (defaults to all enabled).
pub fn prefs(cx: &App) -> ToastPrefs {
    cx.try_global::<ToastPrefs>().copied().unwrap_or_default()
}

/// Returns whether a category would be shown under the current preferences.
pub fn enabled(category: Category, cx: &App) -> bool {
    category.enabled(cx)
}

/// A notification plus the routing metadata needed to gate it and to write a
/// readable local-history entry.
pub struct Toast {
    category: Category,
    force: bool,
    notification: Notification,
    kind: NotificationType,
    title: Option<SharedString>,
    message: Option<SharedString>,
    history_message: Option<SharedString>,
    history_key: Option<SharedString>,
}

impl Toast {
    /// Wrap a fully configured notification. Prefer the semantic helpers below
    /// for ordinary messages; use this for custom `Notification::content`
    /// entities.
    pub fn custom(category: Category, notification: Notification) -> Self {
        Self {
            category,
            force: false,
            notification,
            kind: NotificationType::Info,
            title: None,
            message: None,
            history_message: None,
            history_key: None,
        }
    }

    /// Always show, regardless of the user's category preferences. Use only for
    /// direct-action validation (invalid price, missing API key, …).
    pub fn always(mut self) -> Self {
        self.force = true;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        let title = title.into();
        self.title = Some(title.clone());
        self.notification = self.notification.title(title);
        self
    }

    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        let message = message.into();
        self.message = Some(message.clone());
        self.notification = self.notification.message(message);
        self
    }

    pub fn kind(mut self, kind: NotificationType) -> Self {
        self.kind = kind;
        self.notification = self.notification.with_type(kind);
        self
    }

    /// Override the text written to local history. Useful for content-only
    /// toasts (for example update progress) that render an entity without a
    /// plain `message`.
    pub fn history_message(mut self, message: impl Into<SharedString>) -> Self {
        self.history_message = Some(message.into());
        self
    }

    /// Key used to deduplicate local history entries, e.g. an alert log id.
    pub fn history_key(mut self, key: impl Into<SharedString>) -> Self {
        self.history_key = Some(key.into());
        self
    }

    pub fn info(self) -> Self {
        self.kind(NotificationType::Info)
    }

    pub fn success(self) -> Self {
        self.kind(NotificationType::Success)
    }

    pub fn warning(self) -> Self {
        self.kind(NotificationType::Warning)
    }

    pub fn error(self) -> Self {
        self.kind(NotificationType::Error)
    }

    pub fn autohide(mut self, autohide: bool) -> Self {
        self.notification = self.notification.autohide(autohide);
        self
    }

    /// Make this a singleton keyed only by its marker type. Repeated pushes
    /// replace the previous toast.
    pub fn singleton<M: Sized + 'static>(mut self) -> Self {
        self.notification = self.notification.id::<M>();
        self
    }

    /// Make this a persistent singleton (never auto-hides).
    pub fn persistent<M: Sized + 'static>(mut self) -> Self {
        self.notification = self.notification.id::<M>().autohide(false);
        self
    }

    /// Key a toast by both marker type and a per-item id, e.g. one alert log.
    pub fn keyed<M: Sized + 'static>(mut self, key: impl Into<ElementId>) -> Self {
        self.notification = self.notification.id1::<M>(key);
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.notification = self.notification.on_click(on_click);
        self
    }

    pub fn action<F>(mut self, action: F) -> Self
    where
        F: Fn(&mut Notification, &mut Window, &mut Context<Notification>) -> Button + 'static,
    {
        self.notification = self.notification.action(action);
        self
    }

    pub fn content<F>(mut self, content: F) -> Self
    where
        F: Fn(&mut Notification, &mut Window, &mut Context<Notification>) -> AnyElement + 'static,
    {
        self.notification = self.notification.content(content);
        self
    }

    /// Push immediately. Returns false when the category is disabled or no
    /// window is available. Local history is written even when the user muted
    /// the category (the history is an audit log).
    pub fn push(self, window: &mut Window, cx: &mut App) -> bool {
        let enabled = self.force || self.category.enabled(cx);
        let history = self.history_record();
        if !enabled {
            history.write();
            return false;
        }
        window.push_notification(self.notification, cx);
        history.write();
        true
    }

    /// Push from an entity `Context` that has no `Window`, e.g. an async
    /// callback or a click handler. Never call from `Render`.
    pub fn push_ctx<T: 'static>(self, cx: &mut Context<T>) -> bool {
        let Some(handle) = best_window(cx) else {
            return false;
        };
        let enabled = self.force || self.category.enabled(cx);
        let history = self.history_record();
        if !enabled {
            history.write();
            return false;
        }
        let notification = self.notification;
        handle
            .update(cx, |_view, window, cx| {
                window.push_notification(notification, cx);
                history.write();
            })
            .is_ok()
    }

    /// Schedule the push after the current frame. Use from `Render`; returns
    /// false when the category is disabled.
    pub fn defer(self, window: &Window, cx: &mut App) -> bool {
        let enabled = self.force || self.category.enabled(cx);
        let history = self.history_record();
        if !enabled {
            history.write();
            return false;
        }
        let notification = self.notification;
        window.defer(cx, move |window, cx| {
            window.push_notification(notification, cx);
            history.write();
        });
        true
    }

    fn history_record(&self) -> HistoryRecord {
        HistoryRecord {
            category: self.category,
            kind: self.kind,
            title: self.title.clone(),
            message: self
                .history_message
                .clone()
                .or_else(|| self.message.clone())
                .unwrap_or_default(),
            key: self.history_key.clone(),
        }
    }
}

/// Owned snapshot used to write history from a deferred/async callback.
struct HistoryRecord {
    category: Category,
    kind: NotificationType,
    title: Option<SharedString>,
    message: SharedString,
    key: Option<SharedString>,
}

impl HistoryRecord {
    fn write(self) {
        notification_history::record(
            self.category.as_str(),
            kind_str(self.kind),
            self.title.as_ref().map(SharedString::as_str),
            &self.message,
            self.key.as_ref().map(SharedString::as_str),
        );
    }
}

/// Category helpers. Start with the category, then choose the kind:
///
/// ```text
/// toast::alert(message).warning().title("Price alert").push(window, cx);
/// toast::system(message).error().push_ctx(cx);
/// ```
pub fn alert(message: impl Into<SharedString>) -> Toast {
    Toast::custom(Category::Alert, Notification::new()).message(message)
}

pub fn order(message: impl Into<SharedString>) -> Toast {
    Toast::custom(Category::Order, Notification::new()).message(message)
}

pub fn trade(message: impl Into<SharedString>) -> Toast {
    Toast::custom(Category::Trade, Notification::new()).message(message)
}

pub fn system(message: impl Into<SharedString>) -> Toast {
    Toast::custom(Category::System, Notification::new()).message(message)
}

/// A direct-action validation warning/error. Always shown, even when the
/// matching category is disabled.
pub fn validation(message: impl Into<SharedString>) -> Toast {
    Toast::custom(Category::System, Notification::new())
        .message(message)
        .always()
}

pub fn success(message: impl Into<SharedString>) -> Toast {
    system(message).success()
}

pub fn warning(message: impl Into<SharedString>) -> Toast {
    system(message).warning()
}

pub fn error(message: impl Into<SharedString>) -> Toast {
    system(message).error()
}

pub fn info(message: impl Into<SharedString>) -> Toast {
    system(message).info()
}

/// Start a toast with an explicit category and kind. Finish with
/// `.singleton::<M>()` / `.persistent::<M>()` / `.keyed::<M>(key)` or with
/// `.content(...)` for an embedded entity.
pub fn singleton(category: Category, kind: NotificationType) -> Toast {
    Toast::custom(category, Notification::new()).kind(kind)
}

/// Push a persistent singleton toast with the given marker.
pub fn push_persistent<M: Sized + 'static>(
    window: &mut Window,
    cx: &mut App,
    toast: Toast,
) -> bool {
    toast.persistent::<M>().push(window, cx)
}

/// Remove a singleton toast immediately.
pub fn clear<M: Sized + 'static>(window: &mut Window, cx: &mut App) {
    window.remove_notification::<M>(cx);
}

/// Remove a singleton toast after the current frame. Safe to call from
/// `Render`.
pub fn defer_clear<M: Sized + 'static>(window: &Window, cx: &mut App) {
    window.defer(cx, |window, cx| window.remove_notification::<M>(cx));
}

/// Returns true when a singleton toast is still mounted.
pub fn is_present<M: Sized + 'static>(window: &mut Window, cx: &mut App) -> bool {
    window.has_notification::<M>(cx)
}

fn best_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.active_window().or_else(|| cx.windows().first().copied())
}
