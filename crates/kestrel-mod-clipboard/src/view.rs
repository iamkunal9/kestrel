//! Popover card and settings pane (designs: QuipBarMenuPopover, QuipBarSettingsClipboard).

use crate::{
    ClipboardSettings, IgnoredApp, Storage, clear, clip_settings, is_paused, note_popover,
    overview, quick, retry_storage, set_clip_settings, set_paused, shortcut_label,
};
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kestrel_module_api::shell;
use kestrel_platform::clipboard::Access;
use kestrel_platform::{Permission, permissions};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, card, checkbox, icon_tile, keycap, list_group, list_row,
    muted, pane_header, section_title,
};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

pub fn card_view(window: &mut Window, cx: &mut App) -> AnyElement {
    note_popover(window, cx);
    let t = Theme::get(cx);
    let c = t.colors;
    let o = overview(cx);
    let summary = match (&o.storage, o.access, o.paused) {
        (_, Access::AlwaysDeny, _) => "Access denied in Privacy".to_owned(),
        (Storage::Loading, ..) => "Loading history…".to_owned(),
        (_, _, true) => format!("Paused · {} clips", o.count),
        _ => format!("{} clips · {} pinned", o.count, o.pinned),
    };
    card(&t)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .child(icon_tile(&t, "clipboard", 24., o.paused))
                        .child(
                            div()
                                .t_title_md()
                                .text_color(c.on_surface)
                                .child("Clipboard"),
                        ),
                )
                .child(keycap(&t, shortcut_label(cx))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt(space::XS)
                .gap(space::XS)
                .child(muted(&t, summary).min_w_0().truncate())
                .child(
                    div()
                        .id("clipboard-filter")
                        .flex_none()
                        .t_label_sm()
                        .text_color(c.action)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.8))
                        .child("Filter")
                        .on_click(|_, _, cx| {
                            shell::close_popover(cx);
                            quick::open(cx);
                        }),
                ),
        )
        .into_any_element()
}

/// A clickable list row with a label, optional note and a checkbox.
fn toggle_row(
    t: &Theme,
    id: &'static str,
    first: bool,
    label: &str,
    note: Option<String>,
    checked: bool,
    on_toggle: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .cursor_pointer()
        .on_click(move |_, _, cx| on_toggle(cx))
        .child(
            list_row(t, first)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .t_body_md()
                                .text_color(t.colors.on_surface)
                                .child(label.to_owned()),
                        )
                        .children(note.map(|n| muted(t, n))),
                )
                .child(checkbox(t, checked, true)),
        )
}

/// "History Limit / 200 clips" stat card with − / + steppers.
fn stat_card(
    t: &Theme,
    id: &'static str,
    label: &str,
    value: String,
    used: String,
    step: impl Fn(&mut ClipboardSettings, i64) + Clone + 'static,
) -> impl IntoElement {
    let c = t.colors;
    let down = step.clone();
    card(t)
        .flex_1()
        .p(space::MD)
        .child(muted(t, label.to_owned()))
        .child(div().t_headline_lg().text_color(c.on_surface).child(value))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .child(
                    div()
                        .t_mono_sm()
                        .text_color(c.on_surface_variant)
                        .child(used),
                )
                .child(
                    div()
                        .flex()
                        .gap(space::XS)
                        .child(
                            button(t, (id, 0usize), "−", ButtonKind::Secondary).on_click(
                                move |_, _, cx| {
                                    let f = down.clone();
                                    set_clip_settings(cx, move |s| f(s, -1))
                                },
                            ),
                        )
                        .child(
                            button(t, (id, 1usize), "+", ButtonKind::Secondary).on_click(
                                move |_, _, cx| {
                                    let f = step.clone();
                                    set_clip_settings(cx, move |s| f(s, 1))
                                },
                            ),
                        ),
                ),
        )
}

fn step_u32(v: &mut u32, dir: i64, step: u32, min: u32, max: u32) {
    let next = i64::from(*v) + dir * i64::from(step);
    // Snap to the step grid so odd hand-edited values line up again.
    let snapped = (next / i64::from(step)) * i64::from(step);
    *v = snapped.clamp(i64::from(min), i64::from(max)) as u32;
}

/// (element id, button label, handler) for a status row's button.
type RowAction = (&'static str, &'static str, fn(&mut App));

fn status_row(
    t: &Theme,
    first: bool,
    title: &str,
    detail: String,
    good: bool,
    action: Option<RowAction>,
) -> impl IntoElement {
    let c = t.colors;
    list_row(t, first)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .t_body_md()
                        .text_color(c.on_surface)
                        .child(title.to_owned()),
                )
                .child(muted(t, detail)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .flex_none()
                .child(badge(
                    t,
                    if good { "OK" } else { "Action needed" },
                    if good { Tone::Neutral } else { Tone::Accent },
                ))
                .children(action.map(|(id, label, run)| {
                    button(t, id, label, ButtonKind::Secondary).on_click(move |_, _, cx| run(cx))
                })),
        )
}

fn grant_accessibility(cx: &mut App) {
    permissions::request(Permission::Accessibility);
    permissions::open_settings(Permission::Accessibility);
    cx.refresh_windows();
}

fn open_pasteboard_privacy(_: &mut App) {
    kestrel_platform::clipboard::open_privacy_settings()
}

pub fn pane_view(_window: &mut Window, cx: &mut App) -> AnyElement {
    // The pasteboard privacy setting is re-read when permissions are refreshed (settings
    // window opened or focused), not per render.
    let t = Theme::get(cx);
    let c = t.colors;
    let s = clip_settings(cx);
    let o = overview(cx);
    let paused = is_paused(cx);

    let ram_mb = f64::from(s.ram_ceiling_kb) / 1024.0;
    let used_mb = o.bytes as f64 / (1024.0 * 1024.0);
    let stats = div()
        .flex()
        .gap(space::SM)
        .child(stat_card(
            &t,
            "clip-limit",
            "History Limit",
            format!("{} clips", s.history_limit),
            format!("{} used", o.count),
            |s, d| step_u32(&mut s.history_limit, d, 50, 50, 1000),
        ))
        .child(stat_card(
            &t,
            "clip-pins",
            "Pinned Slots",
            format!("{} items", s.pinned_slots),
            format!("{} used", o.pinned),
            |s, d| step_u32(&mut s.pinned_slots, d, 5, 5, 50),
        ))
        .child(stat_card(
            &t,
            "clip-ram",
            "RAM Ceiling",
            format!("{ram_mb:.1} MB"),
            format!("{used_mb:.2} MB used"),
            |s, d| step_u32(&mut s.ram_ceiling_kb, d, 1024, 1024, 16 * 1024),
        ));

    let formatting = list_group(&t)
        .child(toggle_row(
            &t,
            "clip-plain",
            true,
            "Paste as plain text by default (strip rich HTML)",
            Some("⇧↩ in quick paste always pastes plain text".into()),
            s.paste_plain,
            |cx| set_clip_settings(cx, |s| s.paste_plain = !s.paste_plain),
        ))
        .child(toggle_row(
            &t,
            "clip-strip",
            false,
            "Strip tracking parameters from copied URLs",
            Some("utm_*, fbclid, gclid, mc_eid, igshid and similar".into()),
            s.strip_tracking,
            |cx| set_clip_settings(cx, |s| s.strip_tracking = !s.strip_tracking),
        ))
        .child(toggle_row(
            &t,
            "clip-concealed",
            false,
            "Auto-expire concealed items after 60 seconds",
            Some("Off: password-manager clips are never recorded".into()),
            s.expire_concealed,
            |cx| set_clip_settings(cx, |s| s.expire_concealed = !s.expire_concealed),
        ))
        .child(toggle_row(
            &t,
            "clip-restore",
            false,
            "Restore clipboard after paste",
            Some("Puts the previous clip back once Kestrel has pasted".into()),
            s.restore_after_paste,
            |cx| set_clip_settings(cx, |s| s.restore_after_paste = !s.restore_after_paste),
        ));

    let storage_note = match &o.storage {
        Storage::Encrypted => format!(
            "Encrypted on disk (ChaCha20-Poly1305, key in Keychain). Pinned clips are kept \
             forever, others {} days; concealed clips and ignored apps are never written.",
            s.retention_days
        ),
        Storage::MemoryOnly(reason) => {
            format!("RAM only, nothing is written to disk ({reason}).")
        }
        Storage::Loading => "Loading history…".into(),
    };
    let history = list_group(&t)
        .child(toggle_row(
            &t,
            "clip-persist",
            true,
            "Keep history across restarts",
            Some(storage_note),
            s.persist_history,
            |cx| set_clip_settings(cx, |s| s.persist_history = !s.persist_history),
        ))
        .when(o.retryable, |list| {
            list.child(
                list_row(&t, false)
                    .child(muted(
                        &t,
                        "History is RAM-only until its storage can be read (unlock the \
                         Keychain or allow access when asked).",
                    ))
                    .child(
                        button(&t, "clip-retry-keychain", "Retry", ButtonKind::Secondary)
                            .on_click(|_, _, cx| retry_storage(cx)),
                    ),
            )
        })
        .child(toggle_row(
            &t,
            "clip-pause",
            false,
            "Pause recording",
            Some("Copies made while paused are never recorded".into()),
            paused,
            move |cx| set_paused(!paused, cx),
        ))
        .child(
            list_row(&t, false)
                .child(muted(
                    &t,
                    format!("{} clips · {} pinned in history", o.count, o.pinned),
                ))
                .child(
                    div()
                        .flex()
                        .gap(space::SM)
                        .child(
                            button(&t, "clip-clear", "Clear History", ButtonKind::Secondary)
                                .on_click(|_, _, cx| clear(false, cx)),
                        )
                        .child(
                            button(
                                &t,
                                "clip-clear-all",
                                "Clear All + Pins",
                                ButtonKind::Secondary,
                            )
                            .on_click(|_, _, cx| clear(true, cx)),
                        ),
                ),
        );

    let candidate = shell::previous_app(cx)
        .filter(|a| !a.bundle_id.is_empty())
        .filter(|a| !s.ignored_apps.iter().any(|i| i.bundle_id == a.bundle_id));
    let add_button = match candidate {
        Some(app) => {
            let label = format!("Add {}", app.name);
            button(&t, "clip-add-app", label, ButtonKind::Secondary)
                .on_click(move |_, _, cx| {
                    let entry = IgnoredApp {
                        bundle_id: app.bundle_id.clone(),
                        name: app.name.clone(),
                    };
                    set_clip_settings(cx, move |s| s.ignored_apps.push(entry));
                })
                .into_any_element()
        }
        None => button(&t, "clip-add-app", "Add App", ButtonKind::Secondary)
            .opacity(0.4)
            .cursor_default()
            .into_any_element(),
    };
    let ignored = list_group(&t).children(s.ignored_apps.iter().enumerate().map(|(i, app)| {
        let id = app.bundle_id.clone();
        list_row(&t, i == 0)
            .child(
                div()
                    .t_body_md()
                    .text_color(c.on_surface)
                    .child(app.name.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .t_mono_sm()
                            .text_color(c.on_surface_variant)
                            .child(app.bundle_id.clone()),
                    )
                    .child(
                        button(&t, ("clip-unignore", i), "Remove", ButtonKind::Secondary).on_click(
                            move |_, _, cx| {
                                let id = id.clone();
                                set_clip_settings(cx, move |s| {
                                    s.ignored_apps.retain(|a| a.bundle_id != id)
                                })
                            },
                        ),
                    ),
            )
    }));

    let ax = kestrel_module_api::permissions::granted(Permission::Accessibility, cx);
    let (access_ok, access_text) = match o.access {
        Access::AlwaysAllow => (true, "Allowed".to_owned()),
        Access::Unsupported => (true, "No pasteboard prompt on this macOS".to_owned()),
        Access::Default => (
            true,
            "Not asked yet: macOS may show a paste prompt on the first copy".to_owned(),
        ),
        Access::Ask => (
            false,
            "Set to Ask: macOS prompts on reads. Choose Allow for Kestrel".to_owned(),
        ),
        Access::AlwaysDeny => (false, "Denied: clipboard history cannot record".to_owned()),
    };
    let perms = list_group(&t)
        .child(status_row(
            &t,
            true,
            "Accessibility",
            if ax {
                "Granted: clips paste straight into the previous app".into()
            } else {
                "Needed for auto-paste; without it clips are only copied".into()
            },
            ax,
            (!ax).then_some(("clip-ax", "Grant…", grant_accessibility as fn(&mut App))),
        ))
        .child(status_row(
            &t,
            false,
            "Pasteboard access",
            access_text,
            access_ok,
            (!access_ok).then_some((
                "clip-pb",
                "Open Settings…",
                open_pasteboard_privacy as fn(&mut App),
            )),
        ));

    div()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(pane_header(
            &t,
            "Clipboard",
            "Ring-buffer history, plain-text paste rules, and password-manager exclusions.",
            Some(
                badge(&t, format!("{} Stack", shortcut_label(cx)), Tone::Neutral)
                    .into_any_element(),
            ),
        ))
        .when_some(o.notice.clone(), |d, n: SharedString| d.child(muted(&t, n)))
        .child(section_title(&t, "Ring Buffer & Memory"))
        .child(stats)
        .child(section_title(&t, "Paste & Formatting"))
        .child(formatting)
        .child(section_title(&t, "History & Storage"))
        .child(history)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(&t, "Ignored Applications"))
                .child(add_button),
        )
        .child(ignored)
        .child(muted(
            &t,
            "Copies from these apps, and anything marked concealed or transient, are skipped.",
        ))
        .child(section_title(&t, "Permissions"))
        .child(perms)
        .child(div().h(px(1.)))
        .into_any_element()
}
