//! Settings window (designs: `QuipBarSettings*`). The sidebar lists every registered
//! module's pane plus General; created on demand, destroyed on close (ADR-0012).
//!
//! The window root draws the sidebar; the scrolling pane is a `SettingsContent` view
//! drawn with `Entity::cached`, so the 2 s telemetry tick in the sidebar footer does not
//! rebuild the pane (ADR-0048).

use crate::telemetry::{TelemetryFormat, TelemetryModel, TelemetryText};
use gpui::{
    App, AppContext, Bounds, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, StyleRefinement, Styled,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point,
    prelude::FluentBuilder, px, size,
};
use kestrel_core::settings::Appearance;
use kestrel_module_api::{ModuleRegistry, set_module_enabled, settings_ref, update_settings};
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
                this.content.update(cx, |content, cx| {
                    content.pane = p.into();
                    cx.notify();
                });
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
        // No 30 fps cap while inactive or in Low Power Mode (ADR-0049).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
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

/// The window root: sidebar (navigation + telemetry) beside the cached pane.
pub struct SettingsWindow {
    content: Entity<SettingsContent>,
    telemetry: Entity<TelemetryText>,
}

/// The selected pane, scrolled; re-rendered only when notified or windows refresh.
pub struct SettingsContent {
    pane: SharedString,
    focus: gpui::FocusHandle,
    /// Hotkey id whose shortcut is being recorded.
    recording: Option<&'static str>,
    /// "… footprint" line in the General pane: sampled when the pane is shown, not
    /// ticking, so the cached pane is not rebuilt every 2 s (ADR-0048).
    footprint: Option<String>,
    scroll: gpui::ScrollHandle,
}

impl SettingsWindow {
    fn new(pane: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();
        // Permissions and the login item change in System Settings; re-check whenever we
        // regain focus.
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                kestrel_module_api::permissions::refresh_permissions(cx);
                crate::login_item::refresh(cx);
            }
        })
        .detach();
        kestrel_module_api::permissions::refresh_permissions(cx);
        crate::login_item::refresh(cx);
        let model = cx.new(|cx| TelemetryModel::new(window, cx));
        let telemetry = cx.new(|cx| TelemetryText::new(model, TelemetryFormat::MemCpu, cx));
        let content = cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            SettingsContent {
                pane,
                focus,
                recording: None,
                footprint: None,
                scroll: gpui::ScrollHandle::new(),
            }
        });
        if crate::DEV_HOOKS && std::env::var_os("KESTREL_SCROLL_BENCH").is_some() {
            scroll_bench(content.clone(), window);
        }
        Self { content, telemetry }
    }

    fn sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let current = self.content.read(cx).pane.clone();
        let enabled = |id: &str| settings_ref(cx).is_none_or(|s| s.is_enabled(id));
        let mut entries: Vec<(SharedString, &'static str, &'static str, bool)> =
            ModuleRegistry::all(cx)
                .iter()
                .map(|m| {
                    (
                        SharedString::from(m.id()),
                        m.icon(),
                        m.settings_label(),
                        enabled(m.id()),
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
                        let active = current == id;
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
                                let target = target.clone();
                                this.content.update(cx, |content, cx| {
                                    content.pane = target;
                                    cx.notify();
                                });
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
                    .child(self.telemetry.clone()),
            )
    }
}

/// The scalar settings the General pane shows, copied out so the pane can keep using
/// `cx` mutably (no clone of the whole `Settings`).
struct GeneralValues {
    appearance: Appearance,
    use_system_accent: bool,
    show_metrics: bool,
}

impl SettingsContent {
    fn general(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let s = settings_ref(cx).map_or_else(
            || {
                let d = kestrel_core::Settings::default();
                GeneralValues {
                    appearance: d.appearance,
                    use_system_accent: d.use_system_accent,
                    show_metrics: d.show_metrics,
                }
            },
            |s| GeneralValues {
                appearance: s.appearance,
                use_system_accent: s.use_system_accent,
                show_metrics: s.show_metrics,
            },
        );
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
        let enabled: Vec<bool> = modules
            .iter()
            .map(|m| settings_ref(cx).is_none_or(|s| s.is_enabled(m.id())))
            .collect();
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title(t, "Global Shortcuts"))
                    .child(muted(t, "Click a shortcut to change it · Backspace clears")),
            )
            .child(self.shortcuts(t, cx))
            .child(section_title(t, "Permissions"))
            .child(self.permissions(t, cx))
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
            .child(
                list_group(t).child(
                    div()
                        .id("toggle-accent")
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            update_settings(cx, |s| s.use_system_accent = !s.use_system_accent);
                            crate::apply_accent_setting(cx);
                            Theme::refresh(cx);
                        })
                        .child(
                            row(
                                true,
                                "Use system accent colour",
                                Some("Off: neutral graphite. On: selection and buttons follow System Settings › Appearance"),
                            )
                            .child(checkbox(t, s.use_system_accent, true)),
                        ),
                ),
            )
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
                                    Some("Also in this sidebar; sampled only while the window is focused"),
                                )
                                .child(checkbox(
                                    t,
                                    s.show_metrics,
                                    true,
                                )),
                            ),
                    )
                    .child(crate::login_item::row(t, false, cx))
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
                    let enabled = enabled[i];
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
                            .child(
                                div()
                                    .t_mono_sm()
                                    .text_color(c.on_surface_variant)
                                    .child(format!(
                                        "{} footprint · 0 background webviews",
                                        self.footprint.clone().unwrap_or_else(|| {
                                            kestrel_core::format::megabytes(
                                                kestrel_platform::ProcessSample::now()
                                                    .footprint_bytes,
                                            )
                                        })
                                    )),
                            ),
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

impl SettingsContent {
    fn shortcuts(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let rows: Vec<_> = cx
            .try_global::<crate::hotkeys::AppHotkeys>()
            .map(|h| {
                h.list
                    .iter()
                    .map(|r| {
                        (
                            r.hotkey.id,
                            r.hotkey.title,
                            r.chord.as_ref().map(|c| c.label()),
                            r.error.clone(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        list_group(t).children(rows.into_iter().enumerate().map(
            |(i, (id, title, label, error))| {
                let recording = self.recording == Some(id);
                let shown = if recording {
                    "Press keys…".to_string()
                } else {
                    label.unwrap_or_else(|| "Off".into())
                };
                list_row(t, i == 0)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().t_body_md().text_color(c.on_surface).child(title))
                            .children(
                                error.map(|e| div().t_body_sm().text_color(c.error).child(e)),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("hk-{id}")))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.recording = if this.recording == Some(id) {
                                    None
                                } else {
                                    Some(id)
                                };
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }))
                            .child(keycap(t, shown).when(recording, |k| {
                                k.border_color(c.outline).text_color(c.on_surface)
                            })),
                    )
            },
        ))
    }

    fn permissions(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        use kestrel_platform::{Permission, PermissionState, permissions};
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
            let state = kestrel_module_api::permissions::permission(p, cx);
            let granted = state == PermissionState::Granted;
            list_row(t, i == 0)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().t_body_md().text_color(c.on_surface).child(p.label()))
                        .child(muted(t, format!("Used by {}", who.join(", ")))),
                )
                .child(if granted {
                    badge(t, "Granted", Tone::Neutral).into_any_element()
                } else {
                    kestrel_ui::components::button(
                        t,
                        SharedString::from(format!("perm-{}", p.label())),
                        "Grant…",
                        kestrel_ui::components::ButtonKind::Primary,
                    )
                    .on_click(move |_, _, _| {
                        permissions::request(p);
                        permissions::open_settings(p);
                    })
                    .into_any_element()
                })
        }))
    }

    fn on_key(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.recording else { return };
        let k = &event.keystroke;
        let m = k.modifiers;
        let chord = match k.key.as_str() {
            "escape" => {
                self.recording = None;
                cx.notify();
                return;
            }
            "backspace" => String::new(),
            key => {
                let mut parts = Vec::new();
                if m.control {
                    parts.push("ctrl");
                }
                if m.alt {
                    parts.push("alt");
                }
                if m.shift {
                    parts.push("shift");
                }
                if m.platform {
                    parts.push("cmd");
                }
                // Require a modifier so plain typing never becomes global.
                if parts.is_empty() {
                    return;
                }
                parts.push(key);
                let text = parts.join("-");
                if kestrel_platform::Chord::parse(&text).is_none() {
                    return;
                }
                text
            }
        };
        self.recording = None;
        update_settings(cx, |s| {
            s.hotkeys.insert(id.to_owned(), chord);
        });
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("settings");
        let t = Theme::get(cx);
        let c = t.colors;
        let sidebar = self.sidebar(&t, cx);
        div()
            .size_full()
            .flex()
            .bg(c.surface)
            .text_color(c.on_surface)
            .t_body_md()
            .child(sidebar)
            // Reused as is unless the pane itself was notified or windows were refreshed.
            .child(
                self.content
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_w_0().h_full()),
            )
    }
}

impl Render for SettingsContent {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("settings-pane");
        let t = Theme::get(cx);
        // Footprint snapshot: taken when General is shown, dropped when it is left.
        if self.pane.as_ref() == GENERAL {
            self.footprint.get_or_insert_with(|| {
                kestrel_core::format::megabytes(
                    kestrel_platform::ProcessSample::now().footprint_bytes,
                )
            });
        } else {
            self.footprint = None;
        }
        let pane = if self.pane.as_ref() == GENERAL {
            self.general(&t, cx).into_any_element()
        } else {
            match ModuleRegistry::get(&self.pane, cx) {
                Some(module) => module.settings_pane(window, cx),
                None => self.general(&t, cx).into_any_element(),
            }
        };
        div()
            .track_focus(&self.focus)
            // ⌘W/⌘Q/⌘, (window_keys), except while recording a shortcut.
            .key_context(if self.recording.is_some() {
                "KestrelWindow KestrelRecording"
            } else {
                kestrel_ui::actions::CONTEXT
            })
            .on_action(
                cx.listener(|_, _: &kestrel_ui::actions::CloseWindow, window, _| {
                    window.remove_window()
                }),
            )
            // Already here; the app-level handler would open a second window, because
            // this one is checked out while the action is dispatched.
            .on_action(cx.listener(|_, _: &kestrel_ui::actions::OpenSettings, _, _| {}))
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .child(
                div()
                    .id("pane")
                    .flex_1()
                    // Let long text wrap instead of widening the pane past the window.
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(space::XL)
                    .pt(px(28.))
                    .pb(space::XL)
                    .child(pane),
            )
    }
}

/// Dev aid: `KESTREL_SCROLL_BENCH=1 KESTREL_OPEN=settings:<pane>` scrolls the pane every
/// display frame for 5 s (moving the offset and notifying the view, as a scroll wheel
/// does) and prints fps and this process's CPU % of one core. That figure is CPU time, which
/// on Apple silicon is mostly E-core time at ~1 GHz for this load: compare instruction
/// counts (`proc_pid_rusage` `ri_instructions`) when comparing builds.
fn scroll_bench(content: Entity<SettingsContent>, window: &mut Window) {
    struct Run {
        content: Entity<SettingsContent>,
        started: std::time::Instant,
        before: kestrel_platform::ProcessSample,
        frames: u32,
    }
    fn tick(mut run: Run, window: &mut Window, cx: &mut App) {
        let t = run.started.elapsed().as_secs_f32();
        // KESTREL_SCROLL_BENCH_SECS lengthens the run (default 6 s) for sampling profilers.
        let total = std::env::var("KESTREL_SCROLL_BENCH_SECS")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(6.0);
        if t >= total {
            let after = kestrel_platform::ProcessSample::now();
            let secs = t - 1.0;
            eprintln!(
                "scroll-bench: {} frames in {secs:.1}s = {:.0} fps, CPU {:.1}% of one core",
                run.frames,
                run.frames as f32 / secs,
                after.cpu_percent_since(&run.before)
            );
            return;
        }
        if t >= 1.0 {
            if run.frames == 0 {
                run.before = kestrel_platform::ProcessSample::now();
            }
            run.frames += 1;
        }
        // KESTREL_SCROLL_BENCH=static re-renders without moving: isolates the fixed
        // per-frame cost from the cost of scrolling content. `reuse` re-renders only the
        // window root, so the cached pane is replayed: the floor a frame can cost.
        let mode = std::env::var("KESTREL_SCROLL_BENCH").unwrap_or_default();
        if mode == "reuse" {
            if let Some(Some(root)) = window.root::<SettingsWindow>() {
                root.update(cx, |_, cx| cx.notify());
            }
        } else {
            if mode != "static" {
                let scroll = run.content.read(cx).scroll.clone();
                let max = scroll.max_offset().y.as_f32().max(1.0);
                let y = (t * 3.0).sin().abs() * max;
                scroll.set_offset(point(px(0.), px(-y)));
            }
            run.content.update(cx, |_, cx| cx.notify());
        }
        window.on_next_frame(move |window, cx| tick(run, window, cx));
    }
    let run = Run {
        content,
        started: std::time::Instant::now(),
        before: kestrel_platform::ProcessSample::now(),
        frames: 0,
    };
    window.on_next_frame(move |window, cx| tick(run, window, cx));
}
