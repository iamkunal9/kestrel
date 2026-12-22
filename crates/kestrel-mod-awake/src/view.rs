//! Popover card and settings pane (designs: QuipBarMenuPopover, QuipBarSettingsKeepAwake).

use crate::{
    Preset, Reason, add_watched_app, app_trigger_state, awake_settings, display_name,
    display_sleep_for_ui, display_sleep_note, is_cli, notice, set_allow_display_sleep,
    set_awake_settings, start, start_download_picker, status, status_text, toggle,
};
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, card, checkbox, choice_card, icon_tile, keycap, list_group,
    list_row, muted, pane_header, section_title,
};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

fn manual(cx: &App) -> Option<Preset> {
    match status(cx)?.reason {
        Reason::Manual(p) => Some(p),
        _ => None,
    }
}

pub fn card_view(_window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let current = status(cx);
    let active_preset = manual(cx);
    let prefs = awake_settings(cx);
    let custom = prefs.custom_preset();
    let screen_off = prefs.allow_display_sleep;
    let chips = Preset::QUICK.into_iter().chain([custom]);
    card(&t)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .child(icon_tile(&t, "coffee", 24., current.is_some()))
                        .child(
                            div()
                                .t_title_md()
                                .text_color(t.colors.on_surface)
                                .child("Awake"),
                        ),
                )
                .child(
                    div()
                        .t_mono_sm()
                        .text_color(t.colors.on_surface_variant)
                        .truncate()
                        .child(status_text(cx)),
                ),
        )
        .child(
            div()
                .flex()
                .gap(space::XS)
                .pt(space::XS)
                .children(chips.enumerate().map(|(i, p)| {
                    let active = active_preset == Some(p);
                    button(
                        &t,
                        ("awake-preset", i),
                        p.short_label(),
                        ButtonKind::Chip { active },
                    )
                    .t_mono_sm()
                    .on_click(move |_, _, cx| toggle(p, cx))
                })),
        )
        .child(
            div()
                .id("awake-card-display-sleep")
                .flex()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .pt(space::XS)
                .cursor_pointer()
                .on_click(move |_, _, cx| set_allow_display_sleep(!screen_off, cx))
                .child(muted(&t, "Turn screen off when idle"))
                .child(checkbox(&t, screen_off, true)),
        )
        .into_any_element()
}

/// Bordered row with a title, optional note lines, and a trailing element.
fn rule_row(
    t: &Theme,
    first: bool,
    label: impl Into<SharedString>,
    notes: Vec<AnyElement>,
    trailing: impl IntoElement,
) -> gpui::Div {
    list_row(t, first)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    div()
                        .t_body_md()
                        .text_color(t.colors.on_surface)
                        .child(label.into()),
                )
                .children(notes),
        )
        .child(trailing)
}

/// "−  value  +" stepper built from secondary buttons.
fn stepper(
    t: &Theme,
    id: &'static str,
    value: String,
    on_step: impl Fn(i32, &mut App) + Clone + 'static,
) -> gpui::Div {
    let dec = on_step.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .child(
            button(t, (id, 0usize), "−", ButtonKind::Secondary)
                .on_click(move |_, _, cx| dec(-1, cx)),
        )
        .child(
            div()
                .t_mono_sm()
                .text_color(t.colors.on_surface)
                .child(value),
        )
        .child(
            button(t, (id, 1usize), "+", ButtonKind::Secondary)
                .on_click(move |_, _, cx| on_step(1, cx)),
        )
}

/// The settings window the pane last rendered in, and when.
struct PaneSeen(gpui::WindowId, std::time::Instant);
impl gpui::Global for PaneSeen {}

/// The pane counts as (re)opened in a new window or after not rendering for longer than
/// the shell's 2 s telemetry tick.
const PANE_GAP: std::time::Duration = std::time::Duration::from_secs(3);

pub fn pane_view(window: &mut Window, cx: &mut App) -> AnyElement {
    let window_id = window.window_handle().window_id();
    let now = std::time::Instant::now();
    if cx
        .try_global::<PaneSeen>()
        .is_none_or(|p| p.0 != window_id || now - p.1 > PANE_GAP)
    {
        crate::pane_opened(cx);
    }
    cx.set_global(PaneSeen(window_id, now));
    let t = Theme::get(cx);
    let c = t.colors;
    let prefs = awake_settings(cx);
    let active = status(cx);
    let custom = prefs.custom_preset();

    let badge_el = match active {
        Some(_) => {
            badge(&t, format!("Active · {}", status_text(cx)), Tone::Accent).into_any_element()
        }
        None => badge(&t, "Off", Tone::Neutral).into_any_element(),
    };

    let presets = [
        (Preset::Minutes(15), "Quick build".to_owned()),
        (Preset::Minutes(60), "Default".to_owned()),
        (Preset::Indefinite, "Until you end it".to_owned()),
    ];
    let custom_selected = !Preset::QUICK.contains(&prefs.default_preset);

    // Custom choices: fixed lengths plus an "until" time with a 15-minute stepper.
    let until = match custom {
        Preset::Until { .. } => custom,
        _ => {
            let (h, _) = kestrel_platform::local_hour_minute(
                std::time::SystemTime::now() + std::time::Duration::from_secs(2 * 3600),
            );
            Preset::Until {
                hour: h as u8,
                minute: 0,
            }
        }
    };
    let pick_custom = move |p: Preset, cx: &mut App| {
        set_awake_settings(cx, |s| {
            s.custom = p.spec();
            s.default_preset = p;
        })
    };
    let custom_row = div()
        .flex()
        .items_center()
        .gap(space::XS)
        .children(
            Preset::CUSTOM
                .into_iter()
                .chain([until])
                .enumerate()
                .map(|(i, p)| {
                    let label = match p {
                        Preset::Until { .. } => p.long_label(),
                        p => p.short_label(),
                    };
                    button(
                        &t,
                        ("awake-custom", i),
                        label,
                        ButtonKind::Chip {
                            active: custom == p,
                        },
                    )
                    .t_mono_sm()
                    .on_click(move |_, _, cx| pick_custom(p, cx))
                }),
        )
        .when(matches!(custom, Preset::Until { .. }), |row| {
            row.child(stepper(&t, "awake-until", "15m".into(), move |dir, cx| {
                if let Preset::Until { hour, minute } = custom {
                    let mins =
                        (i32::from(hour) * 60 + i32::from(minute) + dir * 15).rem_euclid(24 * 60);
                    pick_custom(
                        Preset::Until {
                            hour: (mins / 60) as u8,
                            minute: (mins % 60) as u8,
                        },
                        cx,
                    )
                }
            }))
        });

    // ---- power rules
    let threshold = prefs.battery_threshold;
    let battery_note = match crate::battery_for_ui(cx) {
        None => "Reading battery…".to_owned(),
        Some(Some(b)) => format!(
            "Now {}% on {} · watched only during a session, no polling",
            b.percent,
            if b.on_battery { "battery" } else { "AC power" }
        ),
        Some(None) => "No battery on this Mac".to_owned(),
    };

    // ---- smart triggers
    let armed = app_trigger_state(cx);
    let watched = prefs.watched_apps.clone();
    let has_cli = watched.iter().any(|w| is_cli(w));
    let app_note = match &armed {
        Some(Some(name)) => format!("Active: {} is running", display_name(name)),
        Some(None) => "Armed · waiting for a watched app".to_owned(),
        None => "Off".to_owned(),
    };
    let downloading = match active.as_ref().map(|s| &s.reason) {
        Some(Reason::Download(p)) => Some(p.display().to_string()),
        _ => None,
    };

    let watched_chips = div()
        .flex()
        .flex_wrap()
        .gap(space::XS)
        .children(watched.iter().enumerate().map(|(i, w)| {
            let entry = w.clone();
            div()
                .id(("awake-watched", i))
                .flex()
                .items_center()
                .gap(space::XS)
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let entry = entry.clone();
                    set_awake_settings(cx, move |s| s.watched_apps.retain(|x| *x != entry))
                })
                .child(keycap(&t, format!("{}  ×", display_name(w))))
        }))
        .child(
            button(&t, "awake-add-app", "Add App…", ButtonKind::Secondary)
                .on_click(|_, _, cx| add_watched_app(cx)),
        );

    div()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(pane_header(
            &t,
            "Keep Awake",
            "IOKit sleep assertions, battery guard, and automatic app and download triggers.",
            Some(badge_el),
        ))
        .children(notice(cx).map(|n| muted(&t, n)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(&t, "Default Session Duration"))
                .child(muted(&t, "Used by the Keep Awake command")),
        )
        .child(
            div()
                .flex()
                .gap(space::SM)
                .children(presets.into_iter().enumerate().map(|(i, (p, note))| {
                    let selected = prefs.default_preset == p;
                    choice_card(&t, ("awake-default", i), selected)
                        .child(
                            div()
                                .t_title_md()
                                .text_color(c.on_surface)
                                .child(p.long_label()),
                        )
                        .child(muted(&t, note))
                        .on_click(move |_, _, cx| set_awake_settings(cx, |s| s.default_preset = p))
                }))
                .child(
                    choice_card(&t, "awake-default-custom", custom_selected)
                        .child(div().t_title_md().text_color(c.on_surface).child("Custom"))
                        .child(muted(&t, custom.long_label()))
                        .on_click(move |_, _, cx| {
                            set_awake_settings(cx, |s| s.default_preset = custom)
                        }),
                ),
        )
        .when(custom_selected, |d| d.child(custom_row))
        .child(
            div()
                .flex()
                .gap(space::SM)
                .child(
                    button(
                        &t,
                        "awake-start-default",
                        format!("Start {}", prefs.default_preset.long_label()),
                        ButtonKind::Primary,
                    )
                    .on_click(move |_, _, cx| start(prefs.default_preset, cx)),
                )
                .children(active.as_ref().map(|_| {
                    button(&t, "awake-stop", "End Session", ButtonKind::Secondary)
                        .on_click(|_, _, cx| crate::stop(cx))
                })),
        )
        .child(section_title(&t, "Power & Display Rules"))
        .child(
            list_group(&t)
                .child(
                    div()
                        .id("awake-display-sleep")
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            let on = !awake_settings(cx).allow_display_sleep;
                            set_allow_display_sleep(on, cx)
                        })
                        .child(rule_row(
                            &t,
                            true,
                            "Turn the screen off when idle, keep the Mac working",
                            vec![
                                muted(&t, display_sleep_note(display_sleep_for_ui(cx)))
                                    .into_any_element(),
                            ],
                            checkbox(&t, prefs.allow_display_sleep, true),
                        )),
                )
                .child({
                    let (installed, busy, error) = crate::lid::ui(cx);
                    let note = if busy {
                        "Waiting for your admin password…"
                    } else {
                        match installed {
                            Some(true) => "Uses pmset disablesleep; sleep comes back when the session ends, even after a crash",
                            Some(false) => "Asks once for your admin password to allow pmset disablesleep",
                            None => "Checking…",
                        }
                    };
                    let mut notes = vec![muted(&t, note).into_any_element()];
                    if let Some(e) = error {
                        notes.push(
                            div()
                                .t_body_sm()
                                .text_color(t.colors.error)
                                .child(e)
                                .into_any_element(),
                        );
                    }
                    rule_row(
                        &t,
                        false,
                        "Stay awake with the lid closed (clamshell)",
                        notes,
                        div()
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .children((installed == Some(true) && !busy).then(|| {
                                button(&t, "awake-lid-remove", "Remove", ButtonKind::Secondary)
                                    .on_click(|_, _, cx| crate::lid::remove(cx))
                            }))
                            .child(
                                div()
                                    .id("awake-lid")
                                    .when(!busy, |d| {
                                        d.cursor_pointer()
                                            .on_click(|_, _, cx| crate::lid::toggle(cx))
                                    })
                                    .child(checkbox(
                                        &t,
                                        prefs.closed_lid && installed == Some(true),
                                        !busy && installed.is_some(),
                                    )),
                            ),
                    )
                })
                .child(rule_row(
                    &t,
                    false,
                    "Resume the session when Kestrel restarts",
                    vec![
                        muted(
                            &t,
                            "After a crash, an update or a Mac restart. Quitting Kestrel ends the session",
                        )
                        .into_any_element(),
                    ],
                    div()
                        .id("awake-resume")
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            set_awake_settings(cx, |s| {
                                s.resume_after_restart = !s.resume_after_restart
                            })
                        })
                        .child(checkbox(&t, prefs.resume_after_restart, true)),
                ))
                .child(rule_row(
                    &t,
                    false,
                    format!("End session automatically when battery drops below {threshold}%"),
                    vec![muted(&t, battery_note).into_any_element()],
                    div()
                        .flex()
                        .items_center()
                        .gap(space::MD)
                        .child(stepper(&t, "awake-threshold", format!("{threshold}%"), |dir, cx| {
                            set_awake_settings(cx, |s| {
                                s.battery_threshold = (i32::from(s.battery_threshold) + dir * 5)
                                    .clamp(5, 50)
                                    as u8
                            })
                        }))
                        .child(
                            div()
                                .id("awake-battery")
                                .cursor_pointer()
                                .on_click(|_, _, cx| {
                                    set_awake_settings(cx, |s| s.battery_guard = !s.battery_guard)
                                })
                                .child(checkbox(&t, prefs.battery_guard, true)),
                        ),
                )),
        )
        .child(section_title(&t, "Smart Triggers"))
        .child(
            list_group(&t)
                .child(rule_row(
                    &t,
                    true,
                    "While a watched app is running",
                    vec![
                        muted(&t, app_note).into_any_element(),
                        watched_chips.into_any_element(),
                    ]
                    .into_iter()
                    .chain(has_cli.then(|| {
                        muted(
                            &t,
                            "Names without a dot (cargo) are CLI processes, checked every 10 s while armed",
                        )
                        .into_any_element()
                    }))
                    .collect(),
                    div()
                        .id("awake-app-trigger")
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            set_awake_settings(cx, |s| s.app_trigger = !s.app_trigger)
                        })
                        .child(checkbox(&t, prefs.app_trigger, true)),
                ))
                .child(
                    div()
                        .id("awake-download")
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            if matches!(status(cx).map(|s| s.reason), Some(Reason::Download(_))) {
                                crate::stop(cx)
                            } else {
                                start_download_picker(cx)
                            }
                        })
                        .child(rule_row(
                            &t,
                            false,
                            "While file is downloading",
                            vec![
                                muted(
                                    &t,
                                    match &downloading {
                                        Some(p) => format!("Watching {p}"),
                                        None => "Choose a file or folder · ends 30 s after it stops growing".to_owned(),
                                    },
                                )
                                .into_any_element(),
                            ],
                            checkbox(&t, downloading.is_some(), true),
                        )),
                ),
        )
        .child(div().h(px(1.)))
        .into_any_element()
}
