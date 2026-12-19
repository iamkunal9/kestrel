//! Popover card and settings pane (designs: QuipBarMenuPopover, QuipBarSettingsKeepAwake).

use crate::{Preset, awake_settings, set_awake_settings, start, status, status_text, toggle};
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, card, checkbox, choice_card, icon_tile, list_group, list_row,
    muted, pane_header, section_title,
};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

pub fn card_view(_window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let current = status(cx);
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
        .child(div().flex().gap(space::XS).pt(space::XS).children(
            Preset::QUICK.into_iter().enumerate().map(|(i, p)| {
                let active = current.is_some_and(|s| s.preset == p);
                button(
                    &t,
                    ("awake-preset", i),
                    p.short_label(),
                    ButtonKind::Chip { active },
                )
                .t_mono_sm()
                .on_click(move |_, _, cx| toggle(p, cx))
            }),
        ))
        .into_any_element()
}

pub fn pane_view(_window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let c = t.colors;
    let prefs = awake_settings(cx);
    let active = status(cx);

    let badge_el = match active {
        Some(_) => {
            badge(&t, format!("Active · {}", status_text(cx)), Tone::Accent).into_any_element()
        }
        None => badge(&t, "Off", Tone::Neutral).into_any_element(),
    };

    let presets = [
        (Preset::Minutes(15), "Quick build"),
        (Preset::Minutes(60), "Default"),
        (Preset::Indefinite, "Until you end it"),
    ];

    let rule = |first: bool, label: &str, checked: bool, enabled: bool, note: Option<&str>| {
        list_row(&t, first)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .t_body_md()
                            .text_color(c.on_surface)
                            .child(label.to_owned()),
                    )
                    .children(note.map(|n| muted(&t, n.to_owned()))),
            )
            .child(checkbox(&t, checked, enabled))
    };

    div()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(pane_header(
            &t,
            "Keep Awake",
            "IOKit sleep assertions. Ends automatically when a timed session runs out.",
            Some(badge_el),
        ))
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
                })),
        )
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
                .children(active.map(|_| {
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
                            set_awake_settings(cx, |s| {
                                s.allow_display_sleep = !s.allow_display_sleep
                            })
                        })
                        .child(rule(
                            true,
                            "Allow display to sleep while keeping system awake",
                            prefs.allow_display_sleep,
                            true,
                            Some("Applies to the next session"),
                        )),
                )
                .child(rule(
                    false,
                    "Allow system sleep when display is closed (clamshell)",
                    true,
                    false,
                    Some("Always on: keeping a closed MacBook awake needs a privileged helper"),
                )),
        )
        .child(section_title(&t, "Smart Triggers"))
        .child(
            list_group(&t)
                .child(rule(
                    true,
                    "End session when battery drops below 15%",
                    false,
                    false,
                    Some("Planned · Phase 2"),
                ))
                .child(rule(
                    false,
                    "While a watched app is running",
                    false,
                    false,
                    Some("Planned · Phase 2"),
                ))
                .child(rule(
                    false,
                    "While a file is downloading",
                    false,
                    false,
                    Some("Planned · Phase 2"),
                )),
        )
        .child(div().h(px(1.)))
        .into_any_element()
}
