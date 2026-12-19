//! Popover card and settings pane (designs: QuipBarMenuPopover, QuipBarSettingsScreenshots).

use crate::settings::{self, AfterCapture, FOLDERS, Format};
use crate::{HOTKEY_AREA, HOTKEY_FULL, HOTKEY_OCR, capture_area, recognize_area};
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use kestrel_module_api::shell::hotkey_label;
use kestrel_platform::{Permission, PermissionState, permissions};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, card, checkbox, choice_card, icon, icon_tile, keycap,
    list_group, list_row, muted, pane_header, section_title,
};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

fn label(id: &str, fallback: &str, cx: &App) -> String {
    hotkey_label(id, cx).unwrap_or_else(|| fallback.to_owned())
}

pub fn card_view(window: &mut Window, cx: &mut App) -> AnyElement {
    crate::store::note_popover(window, cx);
    let t = Theme::get(cx);
    let area = label(HOTKEY_AREA, "⇧⌘2", cx);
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
                        .child(icon_tile(&t, "capture", 24., false))
                        .child(
                            div()
                                .t_title_md()
                                .text_color(t.colors.on_surface)
                                .child("Capture"),
                        ),
                )
                .child(keycap(&t, area)),
        )
        .child(
            div()
                .flex()
                .gap(space::XS)
                .pt(space::XS)
                .child(
                    button(
                        &t,
                        "capture-area",
                        "Area",
                        ButtonKind::Chip { active: false },
                    )
                    .on_click(|_, _, cx| capture_area(cx)),
                )
                // Scrolling capture arrives in Phase 3b.
                .child(
                    button(
                        &t,
                        "capture-scroll",
                        "Scroll",
                        ButtonKind::Chip { active: false },
                    )
                    .opacity(0.45)
                    .cursor_default(),
                )
                .child(
                    button(&t, "capture-ocr", "OCR", ButtonKind::Chip { active: false })
                        .on_click(|_, _, cx| recognize_area(cx)),
                ),
        )
        .into_any_element()
}

pub fn pane_view(_window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let c = t.colors;
    let s = settings::get(cx);

    let shortcut_row = |first: bool, icon_name: &str, title: &str, right: AnyElement| {
        list_row(&t, first)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(icon(icon_name, 16., c.on_surface_variant))
                    .child(
                        div()
                            .t_body_md()
                            .text_color(c.on_surface)
                            .child(title.to_owned()),
                    ),
            )
            .child(right)
    };
    let cap = |text: String| keycap(&t, text).into_any_element();

    let toggle_row = |id: &'static str,
                      first: bool,
                      title: &str,
                      note: Option<&str>,
                      checked: bool,
                      f: fn(&mut settings::CaptureSettings)| {
        div()
            .id(id)
            .cursor_pointer()
            .on_click(move |_, _, cx| settings::set(cx, f))
            .child(
                list_row(&t, first)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .t_body_md()
                                    .text_color(c.on_surface)
                                    .child(title.to_owned()),
                            )
                            .children(note.map(|n| muted(&t, n.to_owned()))),
                    )
                    .child(checkbox(&t, checked, true)),
            )
    };

    let value = |text: String| {
        div()
            .t_mono_sm()
            .text_color(c.on_surface_variant)
            .child(text)
    };

    let screen = kestrel_module_api::permissions::permission(Permission::ScreenRecording, cx);

    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(pane_header(
            &t,
            "Screenshots",
            "ScreenCaptureKit shortcuts, Vision OCR, and instant post-capture routing.",
            Some(
                badge(
                    &t,
                    format!("{} Area", label(HOTKEY_AREA, "⇧⌘2", cx)),
                    Tone::Neutral,
                )
                .into_any_element(),
            ),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(&t, "Capture Shortcuts"))
                .child(
                    div()
                        .id("capture-edit-shortcuts")
                        .t_body_sm()
                        .text_color(c.action)
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            kestrel_module_api::shell::open_settings(Some("general"), cx)
                        })
                        .child("Change in General"),
                ),
        )
        .child(
            list_group(&t)
                .child(shortcut_row(
                    true,
                    "monitor",
                    "Capture Full Screen",
                    cap(label(HOTKEY_FULL, "⇧⌘1", cx)),
                ))
                .child(shortcut_row(
                    false,
                    "crop",
                    "Capture Selected Area",
                    cap(label(HOTKEY_AREA, "⇧⌘2", cx)),
                ))
                .child(shortcut_row(
                    false,
                    "chevrons-up-down",
                    "Scrolling Capture",
                    badge(&t, "Phase 3b", Tone::Neutral).into_any_element(),
                ))
                .child(shortcut_row(
                    false,
                    "scan-text",
                    "Recognize Text / QR (Vision)",
                    cap(label(HOTKEY_OCR, "⌃⌥⌘O", cx)),
                )),
        )
        .child(section_title(&t, "After Capture"))
        .child(div().w_full().flex().gap(space::SM).children(
            AfterCapture::ALL.into_iter().enumerate().map(|(i, a)| {
                let selected = s.after == a;
                choice_card(&t, ("capture-after", i), selected)
                    .min_w_0()
                    .gap(space::XS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().t_title_md().text_color(c.on_surface).child(a.title()))
                            .child(icon(
                                a.icon(),
                                14.,
                                if selected {
                                    c.action
                                } else {
                                    c.on_surface_variant
                                },
                            )),
                    )
                    .child(muted(&t, a.description()))
                    .on_click(move |_, _, cx| settings::set(cx, |s| s.after = a))
            }),
        ))
        .child(
            list_group(&t)
                .child(
                    div()
                        .id("capture-format")
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            settings::set(cx, |s| {
                                // PNG 2x → PNG 1x → JPEG 2x → JPEG 1x → …
                                if s.retina {
                                    s.retina = false;
                                } else {
                                    s.retina = true;
                                    s.format = match s.format {
                                        Format::Png => Format::Jpeg,
                                        Format::Jpeg => Format::Png,
                                    };
                                }
                            })
                        })
                        .child(
                            list_row(&t, true)
                                .child(
                                    div()
                                        .t_body_md()
                                        .text_color(c.on_surface)
                                        .child("Format & Scale"),
                                )
                                .child(value(s.format_label())),
                        ),
                )
                .child(
                    div()
                        .id("capture-folder")
                        .cursor_pointer()
                        .on_click(|_, _, cx| {
                            settings::set(cx, |s| {
                                let i = FOLDERS
                                    .iter()
                                    .position(|f| *f == s.folder)
                                    .map_or(0, |i| i + 1);
                                s.folder = FOLDERS[i % FOLDERS.len()].into();
                            })
                        })
                        .child(
                            list_row(&t, false)
                                .child(
                                    div()
                                        .t_body_md()
                                        .text_color(c.on_surface)
                                        .child("Save folder"),
                                )
                                .child(value(if s.save_to_folder {
                                    s.folder.clone()
                                } else {
                                    "Recent shots only".into()
                                })),
                        ),
                )
                .child(toggle_row(
                    "capture-save",
                    false,
                    "Save every capture to the folder",
                    Some("Off: kept only in Kestrel's recent shots"),
                    s.save_to_folder,
                    |s| s.save_to_folder = !s.save_to_folder,
                ))
                .child(toggle_row(
                    "capture-copy",
                    false,
                    "Auto-copy capture to clipboard",
                    None,
                    s.auto_copy,
                    |s| s.auto_copy = !s.auto_copy,
                ))
                .child(toggle_row(
                    "capture-blur",
                    false,
                    "Auto-blur detected API keys and emails",
                    Some("Vision OCR runs in a short-lived helper process"),
                    s.auto_blur,
                    |s| s.auto_blur = !s.auto_blur,
                ))
                .child(
                    list_row(&t, false)
                        .child(muted(
                            &t,
                            format!(
                                "{} recent shots · files in Kestrel's folder are deleted",
                                crate::store::count(cx)
                            ),
                        ))
                        .child(
                            button(
                                &t,
                                "capture-clear",
                                "Clear Recent Shots",
                                ButtonKind::Secondary,
                            )
                            .on_click(|_, _, cx| crate::store::clear(cx)),
                        ),
                ),
        )
        .child(section_title(&t, "Permission"))
        .child(
            list_group(&t).child(
                list_row(&t, true)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .t_body_md()
                                    .text_color(c.on_surface)
                                    .child("Screen Recording"),
                            )
                            .child(muted(&t, "macOS asks again about once a month")),
                    )
                    .child(match screen {
                        PermissionState::Granted => {
                            badge(&t, "Granted", Tone::Neutral).into_any_element()
                        }
                        _ => button(&t, "capture-grant", "Open Settings", ButtonKind::Secondary)
                            .on_click(|_, _, _| {
                                permissions::request(Permission::ScreenRecording);
                                permissions::open_settings(Permission::ScreenRecording);
                            })
                            .into_any_element(),
                    }),
            ),
        )
        .when(true, |d| d.child(div().h(px(1.))))
        .into_any_element()
}
