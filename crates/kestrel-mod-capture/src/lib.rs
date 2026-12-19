//! Screenshots, annotation and OCR (Shottr replacement). Phase 1: module shell only;
//! capture (ScreenCaptureKit), annotator and Vision OCR helper land in Phase 3
//! (ADR-0019, ADR-0020).

use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div};
use kestrel_module_api::Module;
use kestrel_ui::components::{
    ButtonKind, button, card, icon_tile, keycap, pane_header, planned_card,
};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

#[derive(Default)]
pub struct CaptureModule;

impl Module for CaptureModule {
    fn id(&self) -> &'static str {
        "capture"
    }
    fn name(&self) -> &'static str {
        "Capture"
    }
    fn settings_label(&self) -> &'static str {
        "Screenshots"
    }
    fn icon(&self) -> &'static str {
        "capture"
    }

    fn card(&self, _window: &mut Window, cx: &mut App) -> AnyElement {
        let t = Theme::get(cx);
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
                    .child(keycap(&t, "⇧⌘2")),
            )
            .child(
                // Disabled until Phase 3: same layout as the design, dimmed.
                div()
                    .flex()
                    .gap(space::XS)
                    .pt(space::XS)
                    .opacity(0.45)
                    .children(
                        ["Area", "Scroll", "OCR"]
                            .into_iter()
                            .enumerate()
                            .map(|(i, l)| {
                                button(
                                    &t,
                                    ("capture-action", i),
                                    l,
                                    ButtonKind::Chip { active: false },
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn settings_pane(&self, _window: &mut Window, cx: &mut App) -> AnyElement {
        let t = Theme::get(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(pane_header(
                &t,
                "Screenshots",
                "ScreenCaptureKit shortcuts, Vision OCR, and instant post-capture routing.",
                Some(keycap(&t, "⇧⌘2 Area").into_any_element()),
            ))
            .child(planned_card(
                &t,
                "Phase 3",
                &[
                    "Capture full screen ⇧⌘1, selected area ⇧⌘2, recognize text / QR ⌃⌥⌘O",
                    "Frozen-screen area selection that covers the notch and menu bar",
                    "After capture: open annotator, pin floating, or copy silently",
                    "Annotator: arrow, box, redact (pixelate), crop; PNG / JPEG / HEIC",
                    "Auto-blur API keys and emails found by OCR",
                    "Scrolling capture (Phase 3b)",
                ],
            ))
            .into_any_element()
    }
}
