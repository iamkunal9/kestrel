//! Clipboard history (Flycut replacement). Phase 1: module shell only; the engine
//! (pasteboard watcher, encrypted history, ⌘⇧V quick-paste) lands in Phase 2 (ADR-0018).

use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div};
use kestrel_module_api::Module;
use kestrel_ui::components::{card, icon_tile, keycap, muted, pane_header, planned_card};
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

#[derive(Default)]
pub struct ClipboardModule;

impl Module for ClipboardModule {
    fn id(&self) -> &'static str {
        "clipboard"
    }
    fn name(&self) -> &'static str {
        "Clipboard"
    }
    fn icon(&self) -> &'static str {
        "clipboard"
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
                            .child(icon_tile(&t, "clipboard", 24., false))
                            .child(
                                div()
                                    .t_title_md()
                                    .text_color(t.colors.on_surface)
                                    .child("Clipboard"),
                            ),
                    )
                    .child(keycap(&t, "⌘⇧V")),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(space::XS)
                    .gap(space::XS)
                    .child(muted(&t, "Not recording yet").min_w_0().truncate())
                    .child(
                        div()
                            .t_label_sm()
                            .text_color(t.colors.on_surface_variant)
                            .child("Phase 2"),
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
                "Clipboard",
                "Ring-buffer history, plain-text paste rules, and password-manager exclusions.",
                Some(keycap(&t, "⌘⇧V Stack").into_any_element()),
            ))
            .child(planned_card(
                &t,
                "Phase 2",
                &[
                    "History limit, pinned slots and a RAM ceiling for the ring buffer",
                    "Paste as plain text by default; strip tracking parameters from URLs",
                    "Skip concealed items and ignored apps (1Password, Bitwarden, Keychain)",
                    "Encrypted on-disk history with the key kept in the Keychain",
                    "⌘⇧V quick-paste panel with search, preview and ⌘1–5",
                ],
            ))
            .into_any_element()
    }
}
