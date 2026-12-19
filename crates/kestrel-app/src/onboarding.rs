//! First-run welcome window (ADR-0039): what each module does, which permissions the
//! enabled modules need (Grant buttons, re-checked when the window regains focus), and
//! where Kestrel lives. Opened once (settings `onboarded`), destroyed on close (ADR-0012).

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Bounds, Context, Global, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, px, size,
};
use kestrel_module_api::{ModuleRegistry, set_module_enabled, settings_ref, update_settings};
use kestrel_platform::{Permission, permissions};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, checkbox, icon, icon_tile, keycap, list_group, list_row,
    muted, section_title,
};
use kestrel_ui::theme::{HAIRLINE, radius, space};
use kestrel_ui::{Theme, Typography};

#[derive(Default)]
struct OnboardingState(Option<WindowHandle<Onboarding>>);
impl Global for OnboardingState {}

/// Open on first launch only.
pub fn open_if_first_run(cx: &mut App) {
    if !settings_ref(cx).is_some_and(|s| s.onboarded) {
        open(cx);
    }
}

/// Open (or focus) the welcome window and remember that it was shown.
pub fn open(cx: &mut App) {
    if let Some(handle) = cx.default_global::<OnboardingState>().0
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        cx.activate(true);
        return;
    }
    let bounds = Bounds::centered(None, size(px(560.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Welcome to Kestrel".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(18.))),
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: false,
        // No 30 fps cap while inactive or in Low Power Mode (ADR-0049).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        cx.new(|cx| Onboarding::new(window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| {
            cx.default_global::<OnboardingState>().0 = Some(handle);
            cx.activate(true);
            // Only once the window really exists (review M8).
            update_settings(cx, |s| s.onboarded = true);
        }),
        Err(err) => log::error!("opening onboarding: {err:#}"),
    })
    .detach();
}

/// One-line pitch per module id; unknown modules fall back to their settings label.
fn blurb(id: &str) -> &'static str {
    match id {
        "awake" => {
            "Keep the Mac awake for a while, until a time, or while an app or download runs."
        }
        "clipboard" => "Searchable clipboard history with pins; paste any clip with a shortcut.",
        "capture" => "Area and full-screen screenshots with annotation, OCR and QR reading.",
        "voice" => "Hold fn to dictate into any app, on-device by default.",
        _ => "",
    }
}

pub struct Onboarding {
    /// "Launch Kestrel at login" choice, applied when the window is dismissed. On by
    /// default: a menu-bar utility is expected to be there after a restart (ADR-0055).
    launch_at_login: bool,
    /// Focused so ⌘W/⌘Q/⌘, reach the window (window_keys).
    focus: gpui::FocusHandle,
}

impl Onboarding {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();
        // Grants happen in System Settings; re-check whenever we regain focus.
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                kestrel_module_api::permissions::refresh_permissions(cx);
            }
        })
        .detach();
        kestrel_module_api::permissions::refresh_permissions(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            launch_at_login: true,
            focus,
        }
    }

    /// Apply the launch-at-login choice (only possible from the signed app bundle).
    fn apply(&self, bundled: bool, cx: &mut App) {
        if bundled {
            crate::login_item::set(self.launch_at_login, cx);
            crate::login_item::refresh(cx);
        }
    }

    fn permissions(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let mut needed: Vec<(Permission, Vec<&'static str>)> = Vec::new();
        for m in ModuleRegistry::enabled(cx) {
            for p in m.permissions() {
                match needed.iter_mut().find(|(q, _)| q == p) {
                    Some((_, who)) => who.push(m.name()),
                    None => needed.push((*p, vec![m.name()])),
                }
            }
        }
        if needed.is_empty() {
            return list_group(t).child(
                list_row(t, true).child(muted(t, "No enabled module needs extra permissions.")),
            );
        }
        list_group(t).children(needed.into_iter().enumerate().map(|(i, (p, who))| {
            let granted = kestrel_module_api::permissions::granted(p, cx);
            list_row(t, i == 0)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().t_body_md().text_color(c.on_surface).child(p.label()))
                        .child(muted(t, format!("Needed by {}", who.join(", ")))),
                )
                .child(if granted {
                    badge(t, "Granted", Tone::Neutral).into_any_element()
                } else {
                    button(
                        t,
                        SharedString::from(format!("onb-perm-{}", p.label())),
                        "Grant…",
                        ButtonKind::Primary,
                    )
                    .on_click(move |_, _, _| {
                        permissions::request(p);
                        permissions::open_settings(p);
                    })
                    .into_any_element()
                })
        }))
    }
}

impl Render for Onboarding {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let c = t.colors;
        let hotkey = kestrel_module_api::shell::hotkey_label("app.toggle_popover", cx);
        let bundled = kestrel_platform::login_item::bundle_id().is_some();
        let modules = ModuleRegistry::all(cx);
        let enabled: Vec<bool> = modules
            .iter()
            .map(|m| settings_ref(cx).is_none_or(|s| s.is_enabled(m.id())))
            .collect();
        let perms = self.permissions(&t, cx);

        let menu_bar_hint = div()
            .flex()
            .items_center()
            .gap(space::MD)
            .p(space::MD)
            .rounded(radius::MD)
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface_container_low)
            .child(
                div()
                    .flex_none()
                    .p(space::SM)
                    .rounded(radius::DEFAULT)
                    .bg(c.surface_container_lowest)
                    .border(HAIRLINE)
                    .border_color(c.outline_variant)
                    .child(icon("kestrel", 18., c.on_surface)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .t_title_md()
                            .text_color(c.on_surface)
                            .child("Kestrel lives in your menu bar"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(space::XS)
                            .child(muted(&t, "Click its icon, or press"))
                            .child(keycap(&t, hotkey.unwrap_or_else(|| "⌥Space".into())))
                            .child(muted(&t, "from any app. No Dock icon.")),
                    ),
            );

        div()
            .track_focus(&self.focus)
            .key_context(kestrel_ui::actions::CONTEXT)
            // ⌘W counts as "Get Started": the launch-at-login choice is applied.
            .on_action(cx.listener(
                move |this, _: &kestrel_ui::actions::CloseWindow, window, cx| {
                    this.apply(bundled, cx);
                    window.remove_window();
                },
            ))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .text_color(c.on_surface)
            .t_body_md()
            .child(
                div()
                    .id("onboarding-body")
                    .flex_1()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .px(space::XL)
                    .pt(space::SECTION + space::LG)
                    .pb(space::LG)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .child(icon_tile(&t, "kestrel", 44., true))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .t_headline_lg()
                                            .text_color(c.on_surface)
                                            .child("Welcome to Kestrel"),
                                    )
                                    .child(muted(
                                        &t,
                                        "Keep-awake, screenshots, dictation and clipboard history in one small native app.",
                                    )),
                            ),
                    )
                    .child(menu_bar_hint)
                    .child(section_title(&t, "Modules"))
                    .child(list_group(&t).children(modules.iter().enumerate().map(|(i, m)| {
                        let id = m.id();
                        let enabled = enabled[i];
                        div()
                            .id(SharedString::from(format!("onb-module-{id}")))
                            .cursor_pointer()
                            .on_click(move |_, _, cx| set_module_enabled(id, !enabled, cx))
                            .child(
                                list_row(&t, i == 0)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(space::MD)
                                            .min_w_0()
                                            .child(icon(m.icon(), 18., c.on_surface_variant))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .t_body_md()
                                                            .text_color(c.on_surface)
                                                            .child(m.settings_label()),
                                                    )
                                                    .child(muted(&t, blurb(id))),
                                            ),
                                    )
                                    .child(checkbox(&t, enabled, true)),
                            )
                    })))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(section_title(&t, "Permissions"))
                            .child(muted(&t, "Only what enabled modules use")),
                    )
                    .child(perms)
                    .children((!bundled).then(|| {
                        muted(
                            &t,
                            "Running outside Kestrel.app: macOS attributes permissions to the terminal. Build the bundle with scripts/bundle.sh for grants that persist.",
                        )
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .px(space::XL)
                    .py(space::MD)
                    .border_t(HAIRLINE)
                    .border_color(c.outline_variant)
                    .bg(c.surface_container_low)
                    .child(
                        div()
                            .id("onb-login")
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .when(bundled, |d| {
                                d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                    this.launch_at_login = !this.launch_at_login;
                                    cx.notify();
                                }))
                            })
                            .child(checkbox(&t, bundled && self.launch_at_login, bundled))
                            .child(div().t_body_md().text_color(c.on_surface).child("Launch Kestrel at login")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(space::SM)
                            .child(
                                button(&t, "onb-settings", "Open Settings", ButtonKind::Secondary)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.apply(bundled, cx);
                                        window.remove_window();
                                        crate::settings_window::open(Some("general"), cx);
                                    })),
                            )
                            .child(
                                button(&t, "onb-done", "Get Started", ButtonKind::Primary)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.apply(bundled, cx);
                                        window.remove_window();
                                    })),
                            ),
                    ),
            )
    }
}
