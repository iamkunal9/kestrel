//! Settings window (designs: `QuipBarSettings*`). The sidebar lists every registered
//! module's pane plus General; created on demand, destroyed on close (ADR-0012).

use crate::telemetry::{self, Telemetry};
use gpui::{
    App, AppContext, Bounds, Context, Global, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::FluentBuilder, px,
    size,
};
use kestrel_core::settings::Appearance;
use kestrel_module_api::{ModuleRegistry, set_module_enabled, settings, update_settings};
use kestrel_ui::components::{
    Tone, badge, checkbox, icon, keycap, list_group, list_row, muted, pane_header, section_title,
    segmented,
};
use kestrel_ui::theme::{HAIRLINE, radius, space};
use kestrel_ui::{Theme, Typography};

const GENERAL: &str = "general";
const SIDEBAR_W: f32 = 220.;

#[derive(Default)]
struct SettingsState(Option<WindowHandle<SettingsWindow>>);
impl Global for SettingsState {}

/// Open (or focus) the settings window, optionally on a module's pane.
pub fn open(pane: Option<&'static str>, cx: &mut App) {
    if let Some(handle) = cx.default_global::<SettingsState>().0 {
        let focused = handle.update(cx, |this, window, cx| {
            if let Some(p) = pane {
                this.pane = p.into();
            }
            window.activate_window();
            cx.notify();
        });
        if focused.is_ok() {
            cx.activate(true);
            return;
        }
    }
    let bounds = Bounds::centered(None, size(px(900.), px(600.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Kestrel Settings".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(18.))),
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: false,
        ..Default::default()
    };
    let first = pane.map(SharedString::from).unwrap_or_else(|| {
        ModuleRegistry::all(cx)
            .first()
            .map(|m| SharedString::from(m.id()))
            .unwrap_or(GENERAL.into())
    });
    let opening = cx.open_window(options, |window, cx| {
        cx.new(|cx| SettingsWindow::new(first, window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| {
            cx.default_global::<SettingsState>().0 = Some(handle);
            cx.activate(true);
        }),
        Err(err) => log::error!("opening settings: {err:#}"),
    })
    .detach();
}

pub struct SettingsWindow {
    pane: SharedString,
    telemetry: Telemetry,
    _ticker: Task<()>,
}

impl SettingsWindow {
    fn new(pane: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(telemetry::INTERVAL).await;
                if this
                    .update(cx, |this, cx| {
                        this.telemetry.tick();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            pane,
            telemetry: Telemetry::new(),
            _ticker: ticker,
        }
    }

    fn sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let s = settings(cx);
        let mut entries: Vec<(SharedString, &'static str, &'static str, bool)> =
            ModuleRegistry::all(cx)
                .iter()
                .map(|m| {
                    (
                        SharedString::from(m.id()),
                        m.icon(),
                        m.settings_label(),
                        s.is_enabled(m.id()),
                    )
                })
                .collect();
        entries.push((GENERAL.into(), "sliders", "General", true));

        div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .justify_between()
            .px(space::MD)
            .pb(space::MD)
            .pt(px(44.))
            .bg(c.surface_container_low)
            .border_r(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(entries.into_iter().map(|(id, icon_name, label, enabled)| {
                        let active = self.pane == id;
                        let target = id.clone();
                        div()
                            .id(SharedString::from(format!("nav-{id}")))
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .px(space::SM)
                            .py(px(7.))
                            .rounded(radius::DEFAULT)
                            .cursor_pointer()
                            .t_label_lg()
                            .when(active, |d| d.bg(c.accent).text_color(c.on_accent))
                            .when(!active, |d| {
                                d.text_color(c.on_surface)
                                    .hover(|s| s.bg(c.surface_container_high))
                            })
                            .when(!enabled, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pane = target.clone();
                                cx.notify();
                            }))
                            .child(icon(
                                icon_name,
                                16.,
                                if active {
                                    c.on_accent
                                } else {
                                    c.on_surface_variant
                                },
                            ))
                            .child(label)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(space::SM)
                    .rounded(radius::DEFAULT)
                    .border(HAIRLINE)
                    .border_color(c.outline_variant)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .t_body_sm()
                            .text_color(c.on_surface)
                            .child("Rust + GPUI")
                            .child(
                                div()
                                    .t_mono_sm()
                                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                            ),
                    )
                    .child(
                        div()
                            .t_mono_sm()
                            .text_color(c.on_surface_variant)
                            .child(format!(
                                "{} RAM · {} CPU",
                                self.telemetry.mem_text(),
                                self.telemetry.cpu_text()
                            )),
                    ),
            )
    }

    fn general(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let s = settings(cx);
        let appearance_index = match s.appearance {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
        };

        let row = |first: bool, label: &str, note: Option<&str>| {
            list_row(t, first).child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .t_body_md()
                            .text_color(c.on_surface)
                            .child(label.to_owned()),
                    )
                    .children(note.map(|n| muted(t, n.to_owned()))),
            )
        };

        let modules = ModuleRegistry::all(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(pane_header(
                t,
                "General",
                "Startup behavior, global command deck hotkey, appearance and modules.",
                Some(
                    badge(t, concat!("v", env!("CARGO_PKG_VERSION")), Tone::Neutral)
                        .into_any_element(),
                ),
            ))
            .child(section_title(t, "Global Command Deck"))
            .child(
                list_group(t)
                    .child(
                        row(
                            true,
                            "Toggle Kestrel popover",
                            Some("Global hotkeys arrive in Phase 2"),
                        )
                        .child(keycap(t, "⌥Space")),
                    )
                    .child(row(false, "Focus search bar", None).child(keycap(t, "⌘K"))),
            )
            .child(section_title(t, "Appearance"))
            .child(segmented(
                t,
                "appearance",
                ["System", "Light", "Dark"],
                appearance_index,
                |i| {
                    Box::new(move |_, _, cx| {
                        let appearance =
                            [Appearance::System, Appearance::Light, Appearance::Dark][i];
                        update_settings(cx, |s| s.appearance = appearance);
                        Theme::install(crate::theme_mode(appearance), cx);
                        cx.refresh_windows();
                    })
                },
            ))
            .child(section_title(t, "System & Menu Bar"))
            .child(
                list_group(t)
                    .child(
                        div()
                            .id("toggle-metrics")
                            .cursor_pointer()
                            .on_click(|_, _, cx| {
                                update_settings(cx, |s| s.show_metrics = !s.show_metrics)
                            })
                            .child(
                                row(
                                    true,
                                    "Show live CPU and RAM telemetry in popover header",
                                    Some("Sampled only while the popover is open"),
                                )
                                .child(checkbox(
                                    t,
                                    s.show_metrics,
                                    true,
                                )),
                            ),
                    )
                    .child(
                        row(
                            false,
                            "Launch Kestrel at login",
                            Some("Needs the signed app bundle · Phase 5"),
                        )
                        .child(checkbox(t, s.launch_at_login, false)),
                    )
                    .child(
                        row(
                            false,
                            "Check for signed updates automatically",
                            Some("Auto-update is deferred (ADR-0023)"),
                        )
                        .child(checkbox(t, false, false)),
                    ),
            )
            .child(section_title(t, "Modules"))
            .child(
                list_group(t).children(modules.iter().enumerate().map(|(i, m)| {
                    let id = m.id();
                    let enabled = s.is_enabled(id);
                    div()
                        .id(SharedString::from(format!("module-{id}")))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| set_module_enabled(id, !enabled, cx))
                        .child(
                            list_row(t, i == 0)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(space::SM)
                                        .child(icon(m.icon(), 16., c.on_surface_variant))
                                        .child(
                                            div()
                                                .t_body_md()
                                                .text_color(c.on_surface)
                                                .child(m.settings_label()),
                                        ),
                                )
                                .child(checkbox(t, enabled, true)),
                        )
                })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .p(space::MD)
                    .rounded(radius::MD)
                    .border(HAIRLINE)
                    .border_color(c.outline_variant)
                    .bg(c.surface_container_low)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .t_title_md()
                                    .text_color(c.on_surface)
                                    .child("GPUI Metal Renderer"),
                            )
                            .child(div().t_mono_sm().text_color(c.on_surface_variant).child(
                                format!(
                                    "{} footprint · 0 background webviews",
                                    self.telemetry.mem_text()
                                ),
                            )),
                    )
                    .child(
                        kestrel_ui::components::button(
                            t,
                            "reveal-data",
                            "Reveal Data Folder",
                            kestrel_ui::components::ButtonKind::Secondary,
                        )
                        .on_click(|_, _, cx| cx.reveal_path(&kestrel_platform::data_dir())),
                    ),
            )
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let c = t.colors;
        let sidebar = self.sidebar(&t, cx);
        let pane = if self.pane.as_ref() == GENERAL {
            self.general(&t, cx).into_any_element()
        } else {
            match ModuleRegistry::get(&self.pane, cx) {
                Some(module) => module.settings_pane(window, cx),
                None => self.general(&t, cx).into_any_element(),
            }
        };
        div()
            .size_full()
            .flex()
            .bg(c.surface)
            .text_color(c.on_surface)
            .t_body_md()
            .child(sidebar)
            .child(
                div()
                    .id("pane")
                    .flex_1()
                    .h_full()
                    .overflow_y_scroll()
                    .px(space::XL)
                    .pt(px(28.))
                    .pb(space::XL)
                    .child(pane),
            )
    }
}
