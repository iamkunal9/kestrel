//! Launcher settings pane: shortcut (and the ⌘Space / Spotlight conflict), index status
//! and Rebuild, protected-folder switches, exclusions (ADR-0073).

use crate::config::{LauncherSettings, Protected};
use crate::service::{self, IndexState};
use crate::window::{DEFAULT_CHORD, HOTKEY_ID};
use crate::{launcher_settings, set_launcher_settings};
use gpui::{
    AnyElement, App, AppContext, Entity, Global, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowId, div, px,
};
use kestrel_module_api::{settings_ref, shell};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, keycap, list_group, list_row, muted, pane_header,
    section_title, switch,
};
use kestrel_ui::text_field::TextField;
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};
use std::time::SystemTime;

/// The exclusions field belongs to one settings window; recreated for a new one.
struct Field {
    window: WindowId,
    exclusions: Entity<TextField>,
}
impl Global for Field {}

fn exclusions_field(window: &mut Window, cx: &mut App) -> Entity<TextField> {
    let id = window.window_handle().window_id();
    if let Some(f) = cx.try_global::<Field>().filter(|f| f.window == id) {
        return f.exclusions.clone();
    }
    let text = launcher_settings(cx).exclusions.join(", ");
    let field = cx.new(|cx| {
        TextField::new(
            window,
            cx,
            text,
            "Folder names or paths, e.g. Archive, ~/Projects/old",
        )
        .on_commit(|text, _, cx| {
            let list = LauncherSettings::parse_exclusions(text);
            set_launcher_settings(cx, |s| s.exclusions = list);
        })
    });
    cx.set_global(Field {
        window: id,
        exclusions: field.clone(),
    });
    field
}

/// The chord the launcher hotkey is set to ("" = off).
fn chord(cx: &App) -> String {
    settings_ref(cx)
        .and_then(|s| s.hotkeys.get(HOTKEY_ID).cloned())
        .unwrap_or_else(|| DEFAULT_CHORD.to_owned())
}

pub fn pane(window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let c = t.colors;
    let field = exclusions_field(window, cx);
    let prefs = launcher_settings(cx);
    let state = service::state(cx);
    let (entries, bytes, built_at) = cx
        .try_global::<service::Service>()
        .map(|s| {
            (
                s.stats.map(|s| s.entries),
                s.stats.map(|s| s.file_bytes),
                s.built_at,
            )
        })
        .unwrap_or_default();
    let last_peak = cx
        .try_global::<service::Service>()
        .and_then(|s| s.last_build.as_ref().map(|r| (r.secs, r.peak_bytes)));

    let status_badge = match &state {
        Some(IndexState::Ready) => badge(&t, "Ready", Tone::Neutral),
        Some(IndexState::Building) => badge(&t, "Indexing…", Tone::Accent),
        Some(IndexState::Opening) => badge(&t, "Opening…", Tone::Neutral),
        Some(IndexState::Failed(_)) => badge(&t, "Index unavailable", Tone::Neutral),
        None => badge(&t, "Off", Tone::Neutral),
    };

    // ---- shortcut
    let chord_text = chord(cx);
    let label = shell::hotkey_label(HOTKEY_ID, cx).unwrap_or_else(|| "Off".into());
    let error = shell::hotkey_error(HOTKEY_ID, cx);
    let is_cmd_space = chord_text == DEFAULT_CHORD;
    let spotlight = is_cmd_space && kestrel_platform::keyboard::spotlight_shortcut_enabled();
    let conflict = is_cmd_space && (spotlight || error.is_some());
    let mut shortcut = list_group(&t).child(
        list_row(&t, true)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .t_body_md()
                            .text_color(c.on_surface)
                            .child("Open Launcher"),
                    )
                    .child(muted(
                        &t,
                        "Change it under General › Global Shortcuts (click the shortcut)",
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(keycap(&t, label))
                    .child(
                        button(
                            &t,
                            "launcher-change-shortcut",
                            "Change…",
                            ButtonKind::Secondary,
                        )
                        .on_click(|_, _, cx| shell::open_settings(Some("general"), cx)),
                    ),
            ),
    );
    if conflict {
        shortcut = shortcut.child(
            list_row(&t, false)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().t_body_md().text_color(c.error).child(if spotlight {
                            "⌘Space is taken by Spotlight"
                        } else {
                            "⌘Space is already used by another app"
                        }))
                        .child(muted(
                            &t,
                            if spotlight {
                                "Turn off “Show Spotlight search” in System Settings › \
                                 Keyboard › Keyboard Shortcuts… › Spotlight, then click Try \
                                 Again. Or choose another shortcut."
                            } else {
                                "Quit or change the app that uses it (another copy of Kestrel, \
                                 perhaps), then click Try Again. Or choose another shortcut."
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(space::SM)
                        .child(
                            button(
                                &t,
                                "launcher-open-keyboard",
                                "Open Keyboard Settings…",
                                ButtonKind::Primary,
                            )
                            .on_click(|_, _, _| {
                                kestrel_platform::keyboard::open_shortcut_settings();
                            }),
                        )
                        .child(
                            button(&t, "launcher-retry", "Try Again", ButtonKind::Secondary)
                                .on_click(|_, _, cx| {
                                    shell::sync_hotkeys(cx);
                                    cx.refresh_windows();
                                }),
                        ),
                ),
        );
    } else if let Some(e) = error {
        shortcut = shortcut
            .child(list_row(&t, false).child(div().t_body_sm().text_color(c.error).child(e)));
    }

    // ---- index
    let stat_row = |first: bool, name: &str, value: String| {
        list_row(&t, first)
            .child(
                div()
                    .t_body_md()
                    .text_color(c.on_surface)
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .t_body_sm()
                    .text_color(c.on_surface_variant)
                    .child(value),
            )
    };
    let state_text = match &state {
        Some(IndexState::Ready) => "Up to date".to_owned(),
        Some(IndexState::Building) => {
            "Indexing in a background helper… apps and commands are searchable now".to_owned()
        }
        Some(IndexState::Opening) => "Opening…".to_owned(),
        Some(IndexState::Failed(e)) => format!("Last build failed: {e}"),
        None => "Module is off".to_owned(),
    };
    let index = list_group(&t)
        .child(stat_row(true, "Status", state_text))
        .child(stat_row(
            false,
            "Indexed items",
            entries.map_or_else(|| "—".into(), |n| n.to_string()),
        ))
        .child(stat_row(
            false,
            "Index size",
            bytes.map_or_else(|| "—".into(), |b| kestrel_core::format::megabytes(b as u64)),
        ))
        .child(stat_row(
            false,
            "Last built",
            match (built_at, last_peak) {
                (Some(at), Some((secs, _))) => format!(
                    "{} · took {secs:.1} s",
                    kestrel_core::format::relative_age(at, SystemTime::now())
                ),
                (Some(at), None) => kestrel_core::format::relative_age(at, SystemTime::now()),
                _ => "—".into(),
            },
        ))
        .child(
            list_row(&t, false)
                .child(muted(
                    &t,
                    "Your home folder, minus caches, dependencies, hidden folders and ~/Library. \
                     Built by a short-lived low-priority helper, then kept current from file \
                     system events.",
                )
                // Zero basis: wrap beside the button instead of pushing it out.
                .flex_1()
                .w(px(0.)))
                .child(
                    button(
                        &t,
                        "launcher-rebuild",
                        "Rebuild Index",
                        ButtonKind::Secondary,
                    )
                    .on_click(|_, _, cx| service::start_build(cx)),
                ),
        );

    // ---- protected folders
    let folders = list_group(&t).children(Protected::ALL.into_iter().enumerate().map(|(i, p)| {
        let on = prefs.includes(p);
        div()
            .id(SharedString::from(format!("launcher-protected-{i}")))
            .cursor_pointer()
            .on_click(move |_, _, cx| set_launcher_settings(cx, |s| s.set(p, !on)))
            .child(
                list_row(&t, i == 0)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .t_body_md()
                                    .text_color(c.on_surface)
                                    .child(format!("Search {}", p.label())),
                            )
                            .child(muted(&t, format!("~/{}", p.rel_path()))),
                    )
                    .child(switch(&t, on, true)),
            )
    }));

    div()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(pane_header(
            &t,
            "Launcher",
            "Apps, files, folders and Kestrel commands from one search field.",
            Some(status_badge.into_any_element()),
        ))
        .child(section_title(&t, "Shortcut"))
        .child(shortcut)
        .child(section_title(&t, "Index"))
        .child(index)
        .child(section_title(&t, "Protected Folders"))
        .child(muted(
            &t,
            "macOS asks before an app reads these folders, so they are left out until you \
             turn them on. Turning one on rebuilds the index; macOS then asks once.",
        ))
        .child(folders)
        .child(
            list_group(&t).child(
                div()
                    .id("launcher-hidden-files")
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        set_launcher_settings(cx, |s| s.include_hidden = !s.include_hidden)
                    })
                    .child(
                        list_row(&t, true)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .t_body_md()
                                            .text_color(c.on_surface)
                                            .child("Include hidden files"),
                                    )
                                    .child(muted(
                                        &t,
                                        "Names starting with a dot (.zshrc, .env). Only names \
                                         are indexed, never contents. .DS_Store is always \
                                         skipped.",
                                    )),
                            )
                            .child(switch(&t, prefs.include_hidden, true)),
                    ),
            ),
        )
        .child(section_title(&t, "Exclusions"))
        .child(muted(
            &t,
            "Comma-separated folder names (skipped anywhere) or paths (~/… or /…). Press \
             Return to apply; the index is rebuilt.",
        ))
        .child(field)
        .into_any_element()
}
