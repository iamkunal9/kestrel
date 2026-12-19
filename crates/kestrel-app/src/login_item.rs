//! "Launch Kestrel at login" row for the General pane (SMAppService, ADR-0037).
//! The OS is the source of truth; `settings.launch_at_login` only mirrors it.
//!
//! `SMAppService.status` is an XPC call (~60 ms cold, ~1 ms warm), so the row reads a
//! cached status, refreshed off the main thread when the settings window opens or
//! regains focus, and right after a toggle (ADR-0048).

use gpui::{
    App, AppContext, Global, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder,
};
use kestrel_module_api::update_settings;
use kestrel_platform::{LoginItemStatus, login_item};
use kestrel_ui::components::{ButtonKind, button, checkbox, list_row, muted};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

/// Error from the last register/unregister attempt, shown under the row.
#[derive(Default)]
struct LastError(Option<String>);
impl Global for LastError {}

/// Last known status (`None` until the first check lands).
#[derive(Default)]
struct CachedStatus {
    status: Option<LoginItemStatus>,
    refreshing: Option<Task<()>>,
}
impl Global for CachedStatus {}

/// Re-read the status on a background thread; re-render if it changed.
pub fn refresh(cx: &mut App) {
    if cx
        .try_global::<CachedStatus>()
        .is_some_and(|c| c.refreshing.is_some())
    {
        return;
    }
    let task = cx.spawn(async move |cx| {
        let status = cx.background_spawn(async { login_item::status() }).await;
        cx.update(|cx| {
            let cache = cx.default_global::<CachedStatus>();
            cache.refreshing = None;
            if cache.status != Some(status) {
                cache.status = Some(status);
                cx.refresh_windows();
            }
        });
    });
    cx.default_global::<CachedStatus>().refreshing = Some(task);
}

pub fn toggle(cx: &mut App) {
    // An action, not a render: exact OS state is worth the round-trip here.
    let on = login_item::status() != LoginItemStatus::Enabled;
    let result = login_item::set(on);
    let now = login_item::status();
    cx.default_global::<CachedStatus>().status = Some(now);
    cx.set_global(LastError(result.err().map(|e| e.to_string())));
    update_settings(cx, |s| s.launch_at_login = now == LoginItemStatus::Enabled);
}

pub fn row(t: &Theme, first: bool, cx: &App) -> impl IntoElement + use<> {
    let c = t.colors;
    let Some(status) = cx.try_global::<CachedStatus>().and_then(|c| c.status) else {
        return div().id("toggle-login").child(
            list_row(t, first)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .t_body_md()
                                .text_color(c.on_surface)
                                .child("Launch Kestrel at login"),
                        )
                        .child(muted(t, "Checking…")),
                )
                .child(checkbox(t, false, false)),
        );
    };
    let error = cx.try_global::<LastError>().and_then(|e| e.0.clone());
    let note = match status {
        LoginItemStatus::Enabled => "Registered with macOS Login Items",
        LoginItemStatus::Disabled => "Off",
        LoginItemStatus::RequiresApproval => {
            "Waiting for approval in System Settings › General › Login Items"
        }
        LoginItemStatus::Unavailable => {
            "Only available from the signed Kestrel.app (scripts/bundle.sh)"
        }
    };
    let usable = status != LoginItemStatus::Unavailable;
    let checked = matches!(
        status,
        LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval
    );
    div()
        .id("toggle-login")
        .when(usable, |d| {
            d.cursor_pointer().on_click(|_, _, cx| toggle(cx))
        })
        .child(
            list_row(t, first)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .t_body_md()
                                .text_color(c.on_surface)
                                .child("Launch Kestrel at login"),
                        )
                        .child(muted(t, note))
                        .children(error.map(|e| div().t_body_sm().text_color(c.error).child(e))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .children((status == LoginItemStatus::RequiresApproval).then(|| {
                            button(
                                t,
                                "open-login-items",
                                "Open Login Items",
                                ButtonKind::Secondary,
                            )
                            .on_click(|_, _, cx| {
                                cx.stop_propagation();
                                login_item::open_settings()
                            })
                        }))
                        .child(checkbox(t, checked, usable)),
                ),
        )
}

/// Cached status for menus and onboarding (`None` until the first check lands).
pub fn cached_status(cx: &App) -> Option<LoginItemStatus> {
    cx.try_global::<CachedStatus>().and_then(|c| c.status)
}

/// Turn launch-at-login on or off (no-op if already in that state).
pub fn set(on: bool, cx: &mut App) {
    if (login_item::status() == LoginItemStatus::Enabled) != on {
        toggle(cx);
    }
}
