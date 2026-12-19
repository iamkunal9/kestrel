//! Shared building blocks matching the Stitch components (badge, button, card, keycap,
//! tabs, rows). Stateless functions: callers attach behavior (`on_click`) themselves.

use crate::theme::{HAIRLINE, radius, space};
use crate::{Theme, Typography, icon_path};
use gpui::{
    Div, ElementId, Hsla, InteractiveElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Svg, div, prelude::FluentBuilder, px, svg,
};

/// Monochrome icon tinted with `color`.
pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(icon_path(name))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Keyboard shortcut keycap, e.g. `⌘⇧V`.
pub fn keycap(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(space::XS)
        .py(px(2.))
        .rounded(radius::SM)
        .border(HAIRLINE)
        .border_color(t.colors.outline_variant)
        .bg(t.colors.surface_container_lowest)
        .text_color(t.colors.on_surface_variant)
        .t_mono_sm()
        .child(text.into())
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

/// 24px (or `size`) rounded icon tile used in card headers.
pub fn icon_tile(t: &Theme, name: &str, size: f32, accent: bool) -> Div {
    let (bg, fg) = if accent {
        (t.colors.accent, t.colors.on_accent)
    } else {
        (
            t.colors.secondary_container,
            t.colors.on_secondary_container,
        )
    };
    div()
        .flex_none()
        .size(px(size))
        .rounded(radius::SM)
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, (size * 0.6).round(), fg))
}

/// Module card shell: 8px radius, hairline border, low surface.
pub fn card(t: &Theme) -> Div {
    div()
        .rounded(radius::MD)
        .border(HAIRLINE)
        .border_color(t.colors.outline_variant)
        .bg(t.colors.surface_container_low)
        .p(space::SM)
        .flex()
        .flex_col()
        .gap(space::XS)
}

/// Selectable option card (settings: "1 hour · Default", engine choice).
pub fn choice_card(t: &Theme, id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .rounded(radius::MD)
        .border(HAIRLINE)
        .border_color(if selected {
            t.colors.outline
        } else {
            t.colors.outline_variant
        })
        .bg(if selected {
            t.colors.surface_container_high
        } else {
            t.colors.surface_container_low
        })
        .p(space::SM)
        .flex()
        .flex_col()
        .gap(px(2.))
        .cursor_pointer()
        .hover(|s| s.bg(t.colors.surface_container))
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
        .rounded(radius::SM)
        .cursor_pointer()
        .child(label.into());
    match kind {
        ButtonKind::Primary => base
            .px(space::MD)
            .py(px(4.))
            .bg(c.accent)
            .text_color(c.on_accent)
            .t_label_lg()
            .hover(|s| s.opacity(0.9)),
        ButtonKind::Secondary => base
            .px(space::SM)
            .py(px(4.))
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface_container)
            .text_color(c.on_surface)
            .t_label_lg()
            .hover(|s| s.bg(c.surface_container_high)),
        ButtonKind::Chip { active } => base
            .flex_1()
            .px(space::XS)
            .py(px(3.))
            .border(HAIRLINE)
            .border_color(if active { c.accent } else { c.outline_variant })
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

/// Square bordered icon button (popover header "tune").
pub fn icon_button(t: &Theme, id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .rounded(radius::SM)
        .border(HAIRLINE)
        .border_color(t.colors.outline_variant)
        .bg(t.colors.surface_container)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(t.colors.surface_container_high))
        .child(icon(name, 16., t.colors.on_surface_variant))
}

/// Segmented control: equal-width tabs in a bordered track.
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
        .p(space::XS)
        .rounded(radius::DEFAULT)
        .border(HAIRLINE)
        .border_color(c.outline_variant)
        .bg(c.surface_container_low)
        .children(labels.into_iter().enumerate().map(|(i, label)| {
            let active = i == selected;
            let handler = on_select(i);
            div()
                .id((id, i))
                .flex_1()
                .flex()
                .justify_center()
                .py(space::XS)
                .rounded(radius::SM)
                .t_label_sm()
                .cursor_pointer()
                .border(HAIRLINE)
                .when(active, |d| {
                    d.bg(c.surface_container_high)
                        .border_color(c.outline_variant)
                        .text_color(c.on_surface)
                })
                .when(!active, |d| {
                    d.border_color(gpui::transparent_black())
                        .text_color(c.on_surface_variant)
                        .hover(|s| s.text_color(c.on_surface))
                })
                .on_click(handler)
                .child(label.to_owned())
        }))
}

/// Bordered group whose rows are separated by hairlines (settings lists, feed).
pub fn list_group(t: &Theme) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(radius::DEFAULT)
        .border(HAIRLINE)
        .border_color(t.colors.outline_variant)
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
        .gap(space::SM)
        .px(space::MD)
        .py(space::SM)
        .when(!first, |d| {
            d.border_t(HAIRLINE).border_color(t.colors.outline_variant)
        })
}

/// Checkbox glyph matching the design's square checks.
pub fn checkbox(t: &Theme, checked: bool, enabled: bool) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .size(px(16.))
        .rounded(radius::SM)
        .border(HAIRLINE)
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| {
            d.bg(c.primary)
                .border_color(c.primary)
                .child(icon("check", 12., c.on_primary))
        })
        .when(!checked, |d| d.border_color(c.outline))
        .when(!enabled, |d| d.opacity(0.4))
}

/// Section heading inside settings panes ("Transcription Engine").
pub fn section_title(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .t_title_md()
        .text_color(t.colors.on_surface)
        .child(text.into())
}

/// Settings pane header: headline, one-line description, optional badge, hairline below.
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
        .pb(space::MD)
        .border_b(HAIRLINE)
        .border_color(t.colors.outline_variant)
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
                        .t_body_sm()
                        .text_color(t.colors.on_surface_variant)
                        .child(subtitle.into()),
                ),
        )
        .children(badge)
}

/// "Arrives in Phase N" card used by modules whose engine is not built yet, listing
/// what the pane will contain. Keeps unfinished features honest instead of showing
/// toggles that do nothing.
pub fn planned_card(t: &Theme, phase: &str, items: &[&str]) -> Div {
    let c = t.colors;
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(space::SM)
        .p(space::MD)
        .rounded(radius::MD)
        .border(HAIRLINE)
        .border_color(c.outline_variant)
        .bg(c.surface_container_low)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(badge(t, phase.to_owned(), Tone::Accent))
                .child(
                    div()
                        .t_body_sm()
                        .text_color(c.on_surface_variant)
                        .child("Planned for this pane"),
                ),
        )
        .children(items.iter().map(|i| {
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(div().size(px(4.)).rounded_full().bg(c.outline))
                .child(
                    div()
                        .t_body_md()
                        .text_color(c.on_surface)
                        .child((*i).to_owned()),
                )
        }))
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
            .bg(t.colors.surface_container_high)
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
