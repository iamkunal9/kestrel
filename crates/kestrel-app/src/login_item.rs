//! "Launch Kestrel at login" row for the General pane (SMAppService, ADR-0037).
//! The OS is the source of truth; `settings.launch_at_login` only mirrors it.

use gpui::{
    App, Global, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div, prelude::FluentBuilder,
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

fn toggle(cx: &mut App) {
    let on = login_item::status() != LoginItemStatus::Enabled;
    let result = login_item::set(on);
    let now = login_item::status();
    cx.set_global(LastError(result.err().map(|e| e.to_string())));
    update_settings(cx, |s| s.launch_at_login = now == LoginItemStatus::Enabled);
}

pub fn row(t: &Theme, first: bool, cx: &App) -> impl IntoElement + use<> {
    let c = t.colors;
    let status = login_item::status();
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
