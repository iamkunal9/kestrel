//! Single-line text input for settings fields (a URL, a model name, an API key): the
//! standard editing keys from [`LineEdit`] (⌘A, ⌘C/⌘X/⌘V, arrows, ⌥/⌘ ⌫), Enter or
//! focus loss commits, Esc blurs. No IME. Masked mode shows bullets and refuses ⌘C/⌘X.

use crate::line_edit::{Edit, LineEdit, selection_color};
use crate::theme::{HAIRLINE, radius, space};
use crate::{Theme, Typography};
use gpui::{
    App, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, SharedString, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use std::rc::Rc;

type CommitFn = Rc<dyn Fn(&str, &mut Window, &mut App)>;

pub struct TextField {
    focus: FocusHandle,
    edit: LineEdit,
    committed: String,
    placeholder: SharedString,
    masked: bool,
    on_commit: Option<CommitFn>,
    _blur: Subscription,
}

impl TextField {
    /// Create inside `cx.new(|cx| TextField::new(window, cx, ...))`. Commits are tied to
    /// `window`, so create a new field per window.
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        text: impl Into<String>,
        placeholder: impl Into<SharedString>,
    ) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |this, window, cx| this.commit(window, cx));
        let text = text.into();
        Self {
            focus,
            committed: text.clone(),
            edit: LineEdit::new(text),
            placeholder: placeholder.into(),
            masked: false,
            on_commit: None,
            _blur: blur,
        }
    }

    /// Show bullets instead of the text (API keys).
    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    /// Called with the new text after Enter or focus loss, only if it changed.
    pub fn on_commit(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }

    pub fn text(&self) -> &str {
        self.edit.text()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.edit.set_text(text);
        self.committed = self.edit.text().to_owned();
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit.text() == self.committed {
            return;
        }
        self.committed = self.edit.text().to_owned();
        if let Some(f) = self.on_commit.clone() {
            let text = self.committed.clone();
            // Run outside this entity's update so the callback may update it again.
            window.defer(cx, move |window, cx| f(&text, window, cx));
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        match k.key.as_str() {
            "enter" => {
                self.commit(window, cx);
                window.blur(cx);
            }
            "escape" => window.blur(cx),
            // A secret field never hands its value to the clipboard.
            "c" | "x" if m.platform && self.masked => {}
            key => {
                match self.edit.handle(key, k.key_char.as_deref(), m.into(), || {
                    cx.read_from_clipboard().and_then(|c| c.text())
                }) {
                    Edit::Unhandled => return,
                    Edit::Copy(t) | Edit::Cut(t) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(t))
                    }
                    Edit::Changed | Edit::Moved => {}
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let c = t.colors;
        let focused = self.focus.is_focused(window);
        let empty = self.edit.is_empty();
        let caret = div().flex_none().w(px(1.5)).h(px(14.)).bg(c.primary);
        let shown = if self.masked {
            self.edit
                .masked()
                .view(focused, selection_color(c.accent), caret)
        } else {
            self.edit.view(focused, selection_color(c.accent), caret)
        };
        let focus = self.focus.clone();
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx)
            })
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .px(space::SM)
            .py(px(5.))
            .rounded(radius::SM)
            .bg(c.surface_container_lowest)
            .border(HAIRLINE)
            .border_color(if focused {
                c.outline
            } else {
                c.outline_variant
            })
            .cursor_text()
            .t_mono_sm()
            .overflow_hidden()
            // Static caret (inside `shown`): no blink timer, so an open settings window
            // costs no frames.
            .when(!empty || focused, |d| {
                d.text_color(c.on_surface).child(shown)
            })
            .when(empty, |d| {
                d.child(
                    div()
                        .pl(px(2.))
                        .truncate()
                        .text_color(c.on_surface_variant)
                        .child(self.placeholder.clone()),
                )
            })
    }
}
