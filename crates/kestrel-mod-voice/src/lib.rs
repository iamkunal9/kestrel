//! Hold-fn voice dictation (Wispr Flow replacement). Phase 1: module shell only; the fn
//! event tap, notch HUD and speech engines land in Phase 4 (ADR-0016, ADR-0021).

use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div};
use kestrel_module_api::Module;
use kestrel_ui::components::{card, icon_tile, keycap, muted, pane_header, planned_card};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

#[derive(Default)]
pub struct VoiceModule;

impl Module for VoiceModule {
    fn id(&self) -> &'static str {
        "voice"
    }
    fn name(&self) -> &'static str {
        "Voice"
    }
    fn settings_label(&self) -> &'static str {
        "Voice & Models"
    }
    fn icon(&self) -> &'static str {
        "mic"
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
                            .child(icon_tile(&t, "mic", 24., true))
                            .child(
                                div()
                                    .t_title_md()
                                    .text_color(t.colors.on_surface)
                                    .child("Voice"),
                            ),
                    )
                    .child(keycap(&t, "fn")),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(space::XS)
                    .child(muted(&t, "Apple on-device"))
                    .child(
                        div()
                            .t_label_sm()
                            .text_color(t.colors.on_surface_variant)
                            .child("Phase 4"),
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
                "Voice & Models",
                "Hold fn to dictate; release to paste at the cursor.",
                Some(keycap(&t, "Hold fn").into_any_element()),
            ))
            .child(planned_card(
                &t,
                "Phase 4",
                &[
                    "Transcription engine: Apple on-device (default), local whisper.cpp, or cloud",
                    "On-device models: whisper tiny.en (32 MB), base.en (82 MB), large-v3-turbo (574 MB)",
                    "Notch-hugging live HUD with level meter; audio stays in RAM only",
                    "Hold fn to dictate (release to paste); Metal acceleration for local models",
                ],
            ))
            .child(muted(&t, "Cloud provider for the \"WhisperFlow\" option is still to be decided (see docs/decisions)."))
            .into_any_element()
    }
}
