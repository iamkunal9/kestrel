//! Shared building blocks matching the Stitch components (badge, button, card, keycap,
//! tabs, rows). Stateless functions: callers attach behavior (`on_click`) themselves.

use crate::theme::{HAIRLINE, Hue, chrome, motion, radius, space};
use crate::{Theme, Typography, icon_path};
use gpui::{
    AnimationExt, Div, ElementId, Hsla, InteractiveElement, ParentElement, SharedString,
    SpringAnimation, Stateful, StatefulInteractiveElement, Styled, Svg, div,
    prelude::FluentBuilder, px, svg,
};

/// Monochrome icon tinted with `color`.
pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(icon_path(name))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Splits a shortcut into its keys: `⇧⌘V` → `⇧`, `⌘`, `V`; `⌘Space` → `⌘`, `Space`. Text
/// without a leading modifier (`Esc`, `Hold fn`) is one key.
pub fn keys(text: &str) -> Vec<String> {
    let mut rest = text.trim();
    let mut out = Vec::new();
    while let Some(m) = rest.chars().next().filter(|m| "⌃⌥⇧⌘".contains(*m)) {
        out.push(m.to_string());
        rest = rest[m.len_utf8()..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest.to_owned());
    }
    out
}

/// A shortcut as quiet text ("⇧⌘V"), for rows and bars, where a box per key would be the
/// heaviest thing on screen for the least important information.
pub fn shortcut(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .t_key()
        .text_color(t.colors.on_surface_faint)
        .child(text.into())
}

/// Keyboard shortcut in settings, one keycap per key, e.g. `⌘⇧V`.
pub fn keycap(t: &Theme, text: impl Into<SharedString>) -> Div {
    let c = t.colors;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .t_key()
        .text_color(c.on_surface_variant)
        .children(keys(&text.into()).into_iter().map(|k| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(chrome::KEY)
                .min_w(chrome::KEY)
                .px(space::XS)
                .rounded(radius::SM)
                // Translucent, so keys stay visible on a selected row.
                .bg(c.on_surface.opacity(0.09))
                .child(k)
        }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
}

/// Small rounded status badge ("Ready", "Active", "Installed").
pub fn badge(t: &Theme, text: impl Into<SharedString>, tone: Tone) -> Div {
    let (bg, fg) = match tone {
        Tone::Neutral => (
            t.colors.secondary_container,
            t.colors.on_secondary_container,
        ),
        Tone::Accent => (t.colors.accent, t.colors.on_accent),
    };
    div()
        .flex_none()
        .px(space::SM)
        .py(px(2.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .t_label_sm()
        .child(text.into())
}

/// A tool's icon on its identity colour (popover cards, settings sidebar, commands).
pub fn tool_tile(name: &str, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px((size * 0.26).round()))
        .bg(Hue::of_icon(name).fill())
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, (size * 0.58).round(), Hue::glyph()))
}

/// A neutral icon tile, for content (files, clips) rather than tools.
pub fn icon_tile(t: &Theme, name: &str, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px((size * 0.26).round()))
        .bg(t.colors.surface_container)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, (size * 0.58).round(), t.colors.on_surface))
}

/// Module card shell: a soft fill, no border. Fills its grid cell so a row lines up.
pub fn card(t: &Theme) -> Div {
    div()
        .flex_1()
        .rounded(radius::LG)
        .bg(t.colors.surface_container_low)
        .p(space::MD)
        .flex()
        .flex_col()
        .gap(space::SM)
}

/// The root of a transient panel: one tinted sheet over the window's glass. Everything
/// inside is ink and flat fills; never another sheet of glass (ADR-0076).
pub fn panel(t: &Theme) -> Div {
    div()
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(radius::PANEL))
        .bg(t.colors.panel)
        // Glass draws its own lit rim; a solid panel needs one.
        .when(!t.glass, |d| {
            d.border(HAIRLINE).border_color(t.colors.outline_variant)
        })
        .text_color(t.colors.on_surface)
        .t_body_md()
}

/// A block of related controls on a panel: separated by its fill, not by lines.
pub fn group(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(radius::LG)
        .bg(t.colors.group)
}

/// One-tap action in the menu-bar panel. Takes the tool's colour while `live`.
pub fn action_tile(
    t: &Theme,
    id: impl Into<ElementId>,
    icon_name: &str,
    label: impl Into<SharedString>,
    live: bool,
) -> Stateful<Div> {
    let c = t.colors;
    let ink = if live { Hue::glyph() } else { c.on_surface };
    group(t)
        .id(id)
        .flex_1()
        .h(px(chrome::TILE_H))
        .items_center()
        .justify_center()
        .gap(px(5.))
        .cursor_pointer()
        .when(live, |d| d.bg(Hue::of_icon(icon_name).fill()))
        .when(!live, |d| d.hover(|s| s.bg(c.surface_container_high)))
        .child(icon(icon_name, 17., ink))
        .child(div().t_label_sm().text_color(ink).child(label.into()))
}

/// Track for mutually exclusive choices; fill it with [`segment`]s.
pub fn segments(t: &Theme) -> Div {
    div()
        .flex()
        .p(px(2.))
        .rounded(radius::MD)
        .bg(t.colors.surface_container)
}

pub fn segment(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .flex_1()
        .h(chrome::SEGMENT_H)
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::DEFAULT)
        .cursor_pointer()
        .t_label_sm()
        .when(active, |d| d.bg(c.primary).text_color(c.on_primary))
        .when(!active, |d| {
            d.text_color(c.on_surface)
                .hover(|s| s.bg(c.surface_container))
        })
        .child(label.into())
}

/// Selectable option card (settings: "1 hour · Default", engine choice).
pub fn choice_card(t: &Theme, id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .flex_1()
        .rounded(radius::LG)
        .border(HAIRLINE)
        .border_color(if selected {
            c.outline
        } else {
            gpui::transparent_black()
        })
        .bg(if selected {
            c.surface_container
        } else {
            c.surface_container_low
        })
        .p(space::MD)
        .flex()
        .flex_col()
        .gap(px(2.))
        .cursor_pointer()
        .hover(|s| s.bg(c.surface_container))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    /// Compact chip-like button used inside cards (Area / Scroll / 15m).
    Chip {
        active: bool,
    },
}

pub fn button(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
) -> Stateful<Div> {
    let c = t.colors;
    let base = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(space::XS)
        .rounded(radius::DEFAULT)
        .cursor_pointer()
        .child(label.into());
    match kind {
        ButtonKind::Primary => base
            .px(space::MD)
            .py(px(4.))
            .bg(c.primary)
            .text_color(c.on_primary)
            .t_label_lg()
            .hover(|s| s.opacity(0.88)),
        ButtonKind::Secondary => base
            .px(space::MD)
            .py(px(4.))
            .bg(c.surface_container_high)
            .text_color(c.on_surface)
            .t_label_lg()
            .hover(|s| s.opacity(0.8)),
        ButtonKind::Chip { active } => base
            .flex_1()
            .px(space::XS)
            .py(px(6.))
            .bg(if active {
                c.accent
            } else {
                c.surface_container
            })
            .text_color(if active { c.on_accent } else { c.on_surface })
            .t_label_sm()
            .when(!active, |b| b.hover(|s| s.bg(c.surface_container_high))),
    }
}

/// Quiet icon button: no fill until hovered.
pub fn icon_button(t: &Theme, id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .rounded(radius::DEFAULT)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(t.colors.surface_container_high))
        .child(icon(name, 16., t.colors.on_surface_variant))
}

/// Filter pill ("All", "Apps"); the active one is filled.
pub fn filter_chip(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .px(px(10.))
        .py(px(5.))
        .rounded(radius::DEFAULT)
        .t_label_sm()
        .cursor_pointer()
        .when(active, |d| {
            d.bg(c.surface_container_high).text_color(c.on_surface)
        })
        .when(!active, |d| {
            d.text_color(c.on_surface_variant)
                .hover(|s| s.text_color(c.on_surface))
        })
        .child(label.into())
}

/// Search header shared by the launcher, popover and quick paste: the field is the
/// largest text in the window and has no box of its own.
pub fn search_header(
    t: &Theme,
    edit: &crate::line_edit::LineEdit,
    focused: bool,
    placeholder: impl Into<SharedString>,
) -> Div {
    let c = t.colors;
    let empty = edit.is_empty();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::MD)
        .h(chrome::SEARCH_H)
        .px(space::LG)
        .border_b(HAIRLINE)
        .border_color(c.outline_variant)
        .child(icon("search", chrome::SEARCH_ICON, c.on_surface_variant))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .overflow_hidden()
                .t_search()
                .when(!empty || focused, |d| {
                    d.text_color(c.on_surface).child(
                        edit.view(
                            focused,
                            crate::line_edit::selection_color(c.accent),
                            div()
                                .flex_none()
                                .w(chrome::CARET_W)
                                .h(chrome::CARET_H)
                                .bg(c.primary),
                        ),
                    )
                })
                .when(empty, |d| {
                    d.child(
                        div()
                            .pl(px(2.))
                            .truncate()
                            .text_color(c.on_surface_faint)
                            .child(placeholder.into()),
                    )
                }),
        )
}

/// Bottom bar of every panel: state on the left, actions with their keys on the right.
pub fn action_bar(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .h(chrome::BAR_H)
        .pl(space::LG)
        .pr(space::SM)
        .border_t(HAIRLINE)
        .border_color(c.outline_variant)
}

/// An action in the [`action_bar`]: label and keys; the main one is brighter.
pub fn bar_action(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    keys: impl Into<SharedString>,
    main: bool,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(space::SM)
        .px(space::SM)
        .py(px(5.))
        .rounded(radius::DEFAULT)
        .cursor_pointer()
        .t_label_sm()
        .text_color(if main {
            c.on_surface
        } else {
            c.on_surface_variant
        })
        .hover(|s| s.bg(c.surface_container_high))
        .child(label.into())
        .child(shortcut(t, keys))
}

/// Segmented control: equal-width tabs in a soft track.
pub fn segmented<'a>(
    t: &Theme,
    id: &'static str,
    labels: impl IntoIterator<Item = &'a str>,
    selected: usize,
    mut on_select: impl FnMut(
        usize,
    ) -> Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>,
) -> Div {
    let c = t.colors;
    div()
        .w_full()
        .flex()
        .gap(space::XS)
        .p(px(3.))
        .rounded(radius::MD)
        .bg(c.surface_container_low)
        .children(labels.into_iter().enumerate().map(|(i, label)| {
            let active = i == selected;
            let handler = on_select(i);
            div()
                .id((id, i))
                .flex_1()
                .flex()
                .justify_center()
                .py(px(6.))
                .rounded(radius::DEFAULT)
                .t_label_sm()
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(c.surface_container_high).text_color(c.on_surface)
                })
                .when(!active, |d| {
                    d.text_color(c.on_surface_variant)
                        .hover(|s| s.text_color(c.on_surface))
                })
                .on_click(handler)
                .child(label.to_owned())
        }))
}

/// Filled group whose rows are separated by hairlines (settings lists).
pub fn list_group(t: &Theme) -> Div {
    div()
        .w_full()
        // Never squeezed by a scrolling column: that would clip its rows.
        .flex_none()
        .flex()
        .flex_col()
        .rounded(radius::LG)
        .bg(t.colors.surface_container_low)
        .overflow_hidden()
}

/// A row inside `list_group`. `first` suppresses the top divider.
pub fn list_row(t: &Theme, first: bool) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .px(space::LG)
        .py(px(10.))
        .when(!first, |d| {
            d.border_t(HAIRLINE).border_color(t.colors.outline_variant)
        })
}

/// On/off switch: a wide capsule knob that slides on a click (ADR-0080). The parent that
/// handles the click needs an id, which keeps each switch's motion apart.
pub fn switch(t: &Theme, on: bool, enabled: bool) -> Div {
    let c = t.colors;
    let (track, knob) = if on {
        (c.primary.into(), c.on_primary)
    } else {
        (c.switch_off.into(), Hue::glyph())
    };
    switch_shape(on, track, knob).when(!enabled, |d| d.opacity(0.4))
}

/// A panel switch that takes its tool's hue while on: for a state worth noticing.
pub fn switch_live(t: &Theme, on: bool, hue: Hue) -> Div {
    let track = if on {
        hue.fill()
    } else {
        t.colors.switch_off.into()
    };
    switch_shape(on, track, Hue::glyph())
}

fn switch_shape(on: bool, track: gpui::Background, knob: gpui::Hsla) -> Div {
    let inset = (chrome::SWITCH_H - chrome::SWITCH_KNOB_H) / 2.;
    let travel = chrome::SWITCH_W - chrome::SWITCH_KNOB_W - inset * 2.;
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(chrome::SWITCH_W)
        .h(chrome::SWITCH_H)
        .px(inset)
        .rounded_full()
        .bg(track)
        .child(
            div()
                .w(chrome::SWITCH_KNOB_W)
                .h(chrome::SWITCH_KNOB_H)
                .rounded_full()
                .bg(knob)
                // At rest when it first appears; moves only when `on` changes.
                .with_spring(
                    "switch-knob",
                    SpringAnimation::new(motion::SWITCH).to(if on { 1. } else { 0. }),
                    move |d, at: f32| d.ml(travel * at),
                ),
        )
}

/// Section heading inside settings panes ("Transcription Engine"): quiet, so the rows
/// below it carry the weight.
pub fn section_title(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .pt(space::XS)
        .t_label_lg()
        .text_color(t.colors.on_surface_variant)
        .child(text.into())
}

/// Settings pane header: headline, one-line description, optional badge.
pub fn pane_header(
    t: &Theme,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    badge: Option<gpui::AnyElement>,
) -> Div {
    div()
        .w_full()
        .flex()
        .items_start()
        .justify_between()
        .gap(space::MD)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .t_headline_lg()
                        .text_color(t.colors.on_surface)
                        .child(title.into()),
                )
                .child(
                    div()
                        .t_body_md()
                        .text_color(t.colors.on_surface_variant)
                        .child(subtitle.into()),
                ),
        )
        .children(badge)
}

/// Muted text helper.
pub fn muted(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .t_body_sm()
        .text_color(t.colors.on_surface_variant)
        .child(text.into())
}

/// Small themed tooltip view; use with `.tooltip(tooltip("Quit Kestrel ⌘Q"))`.
pub struct Tooltip(SharedString);

impl gpui::Render for Tooltip {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let t = Theme::get(cx);
        div()
            .px(space::SM)
            .py(px(4.))
            .rounded(radius::SM)
            .border(HAIRLINE)
            .border_color(t.colors.outline_variant)
            .bg(t.colors.raised)
            .text_color(t.colors.on_surface)
            .t_label_sm()
            .child(self.0.clone())
    }
}

pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| gpui::AppContext::new(cx, |_| Tooltip(text.clone())).into()
}

#[cfg(test)]
mod tests {
    use super::keys;

    #[test]
    fn shortcuts_split_into_keys() {
        assert_eq!(keys("⇧⌘V"), ["⇧", "⌘", "V"]);
        assert_eq!(keys("⌘Space"), ["⌘", "Space"]);
        assert_eq!(keys("⌘↵"), ["⌘", "↵"]);
        assert_eq!(keys("Hold fn"), ["Hold fn"]);
        assert_eq!(keys("⌃⌥⌘O"), ["⌃", "⌥", "⌘", "O"]);
        assert!(keys("").is_empty());
    }
}
