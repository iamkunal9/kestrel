//! Single-line editing model shared by every text box (settings fields, popover search,
//! clipboard quick paste, launcher): cursor, selection and the standard macOS keys
//! (⌘A, ⌘C/⌘X/⌘V, ←/→ with ⌥/⌘/⇧, ⌫ with ⌥/⌘, Forward Delete). Pure state: the view
//! passes keys in, writes the clipboard on `Copy`/`Cut`, and draws `parts()`.

use gpui::{
    AnyElement, Div, Hsla, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder,
};
use std::ops::Range;

/// Modifier keys of one key press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// ⌘
    pub cmd: bool,
    /// ⌥
    pub alt: bool,
    /// ⇧
    pub shift: bool,
    /// ⌃
    pub ctrl: bool,
}

impl From<gpui::Modifiers> for Mods {
    fn from(m: gpui::Modifiers) -> Self {
        Self {
            cmd: m.platform,
            alt: m.alt,
            shift: m.shift,
            ctrl: m.control,
        }
    }
}

/// What a key press did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Not an editing key: the view handles it (↑/↓, ↵, Esc, Tab, ⌘W …).
    Unhandled,
    /// The text changed.
    Changed,
    /// Only the cursor or selection moved.
    Moved,
    /// Put this on the clipboard (⌘C); text unchanged.
    Copy(String),
    /// Put this on the clipboard (⌘X); the text changed.
    Cut(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineEdit {
    text: String,
    /// Byte offset of the caret (always on a char boundary).
    cursor: usize,
    /// Other end of the selection; `None` or equal to `cursor` = no selection.
    anchor: Option<usize>,
}

impl LineEdit {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.len();
        Self {
            text,
            cursor,
            anchor: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Replace everything; the caret goes to the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        *self = Self::new(text);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The selected byte range, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        let a = self.anchor?;
        (a != self.cursor).then(|| a.min(self.cursor)..a.max(self.cursor))
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    /// (before, selected, after) for drawing; the caret sits after `before` when
    /// nothing is selected (`selected` is then empty).
    pub fn parts(&self) -> (&str, &str, &str) {
        let r = self.selection().unwrap_or(self.cursor..self.cursor);
        (
            &self.text[..r.start],
            &self.text[r.clone()],
            &self.text[r.end..],
        )
    }

    /// The same caret and selection over bullets, for drawing a secret field.
    pub fn masked(&self) -> Self {
        const DOT: char = '•';
        let to_dots = |byte: usize| self.text[..byte].chars().count() * DOT.len_utf8();
        Self {
            text: DOT.to_string().repeat(self.text.chars().count()),
            cursor: to_dots(self.cursor),
            anchor: self.anchor.map(to_dots),
        }
    }

    /// Insert typed or pasted text in place of the selection. Control characters are
    /// dropped and line breaks become spaces (single-line field).
    pub fn insert(&mut self, s: &str) {
        let clean: String = s
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .filter(|c| !c.is_control())
            .collect();
        let r = self.take_selection();
        self.text.replace_range(r.clone(), &clean);
        self.cursor = r.start + clean.len();
        self.anchor = None;
    }

    /// Handle one key press. `key` is GPUI's key name ("a", "left", "backspace"),
    /// `key_char` the produced text (if any); `paste` is only called for ⌘V.
    pub fn handle(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        m: Mods,
        paste: impl FnOnce() -> Option<String>,
    ) -> Edit {
        match key {
            "a" if m.cmd => {
                self.select_all();
                Edit::Moved
            }
            "c" if m.cmd => match self.selection() {
                Some(r) => Edit::Copy(self.text[r].to_owned()),
                None => Edit::Moved,
            },
            "x" if m.cmd => match self.selection() {
                Some(r) => {
                    let cut = self.text[r].to_owned();
                    self.insert("");
                    Edit::Cut(cut)
                }
                None => Edit::Moved,
            },
            "v" if m.cmd => match paste() {
                Some(t) => {
                    self.insert(&t);
                    Edit::Changed
                }
                None => Edit::Moved,
            },
            "left" | "right" | "home" | "end" if !m.ctrl => {
                let forward = matches!(key, "right" | "end");
                let to_edge = m.cmd || matches!(key, "home" | "end");
                let target = match (self.selection(), m.shift, to_edge, m.alt) {
                    // A plain arrow collapses a selection to its side.
                    (Some(r), false, false, false) => {
                        if forward {
                            r.end
                        } else {
                            r.start
                        }
                    }
                    (_, _, true, _) => {
                        if forward {
                            self.text.len()
                        } else {
                            0
                        }
                    }
                    (_, _, _, true) => self.word_edge(self.cursor, forward),
                    _ => self.step(self.cursor, forward),
                };
                self.move_to(target, m.shift);
                Edit::Moved
            }
            "backspace" | "delete" => {
                if self.selection().is_none() {
                    let forward = key == "delete";
                    let to = if m.cmd {
                        if forward { self.text.len() } else { 0 }
                    } else if m.alt {
                        self.word_edge(self.cursor, forward)
                    } else {
                        self.step(self.cursor, forward)
                    };
                    if to == self.cursor {
                        return Edit::Moved;
                    }
                    self.anchor = Some(to);
                }
                self.insert("");
                Edit::Changed
            }
            _ if m.cmd || m.ctrl => Edit::Unhandled,
            _ => match key_char {
                Some(ch) if !ch.is_empty() && !ch.chars().any(char::is_control) => {
                    self.insert(ch);
                    Edit::Changed
                }
                _ => Edit::Unhandled,
            },
        }
    }

    fn take_selection(&mut self) -> Range<usize> {
        let r = self.selection().unwrap_or(self.cursor..self.cursor);
        self.anchor = None;
        r
    }

    fn move_to(&mut self, target: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = target;
    }

    /// One character left or right of `at`.
    fn step(&self, at: usize, forward: bool) -> usize {
        if forward {
            self.text[at..]
                .chars()
                .next()
                .map_or(at, |c| at + c.len_utf8())
        } else {
            self.text[..at]
                .chars()
                .next_back()
                .map_or(at, |c| at - c.len_utf8())
        }
    }

    /// The next word boundary (⌥←/⌥→): skip separators, then the word.
    fn word_edge(&self, at: usize, forward: bool) -> usize {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut i = at;
        if forward {
            let rest: Vec<(usize, char)> = self.text[at..].char_indices().collect();
            let mut k = 0;
            while k < rest.len() && !is_word(rest[k].1) {
                k += 1;
            }
            while k < rest.len() && is_word(rest[k].1) {
                k += 1;
            }
            i = rest.get(k).map_or(self.text.len(), |(o, _)| at + o);
        } else {
            let before: Vec<(usize, char)> = self.text[..at].char_indices().collect();
            let mut k = before.len();
            while k > 0 && !is_word(before[k - 1].1) {
                k -= 1;
            }
            while k > 0 && is_word(before[k - 1].1) {
                k -= 1;
            }
            if k < before.len() {
                i = before[k].0;
            } else if k == 0 {
                i = 0;
            }
        }
        i
    }
}

impl LineEdit {
    /// The field's text as a row: before the selection, the selection on `selection_bg`,
    /// the rest, and `caret` at the cursor while focused with nothing selected. The
    /// caller sets font and text colour on the returned row.
    pub fn view(&self, focused: bool, selection_bg: Hsla, caret: impl IntoElement) -> Div {
        let (before, selected, after) = self.parts();
        let caret: AnyElement = caret.into_any_element();
        div()
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .when(!before.is_empty(), |d| {
                d.child(div().flex_none().child(before.to_owned()))
            })
            .when(!selected.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .bg(selection_bg)
                        .child(selected.to_owned()),
                )
            })
            .when(focused && selected.is_empty(), |d| d.child(caret))
            .when(!after.is_empty(), |d| {
                d.child(div().flex_none().child(after.to_owned()))
            })
    }
}

/// Selection highlight derived from the theme's accent.
pub fn selection_color(accent: Hsla) -> Hsla {
    accent.opacity(0.35)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        cmd: false,
        alt: false,
        shift: false,
        ctrl: false,
    };
    const CMD: Mods = Mods { cmd: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };

    fn key(e: &mut LineEdit, k: &str, m: Mods) -> Edit {
        e.handle(k, None, m, || None)
    }
    fn typ(e: &mut LineEdit, s: &str) {
        for ch in s.chars() {
            let s = ch.to_string();
            e.handle(&s, Some(&s), NONE, || None);
        }
    }

    #[test]
    fn cmd_a_selects_all_and_typing_replaces_it() {
        let mut e = LineEdit::new("hello world");
        assert_eq!(key(&mut e, "a", CMD), Edit::Moved);
        assert_eq!(e.selection(), Some(0..11));
        typ(&mut e, "x");
        assert_eq!(e.text(), "x");
        assert_eq!(e.selection(), None);
    }

    #[test]
    fn cmd_a_then_backspace_clears() {
        let mut e = LineEdit::new("query");
        key(&mut e, "a", CMD);
        assert_eq!(key(&mut e, "backspace", NONE), Edit::Changed);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn copy_cut_paste() {
        let mut e = LineEdit::new("abc def");
        key(&mut e, "a", CMD);
        assert_eq!(key(&mut e, "c", CMD), Edit::Copy("abc def".into()));
        assert_eq!(e.text(), "abc def");
        assert_eq!(key(&mut e, "x", CMD), Edit::Cut("abc def".into()));
        assert_eq!(e.text(), "");
        let r = e.handle("v", None, CMD, || Some("line1\nline2\u{7}".into()));
        assert_eq!(r, Edit::Changed);
        assert_eq!(e.text(), "line1 line2");
    }

    #[test]
    fn arrows_move_and_insert_mid_text() {
        let mut e = LineEdit::new("held");
        key(&mut e, "left", NONE);
        typ(&mut e, "l");
        assert_eq!(e.text(), "helld");
        key(&mut e, "home", NONE);
        typ(&mut e, "s");
        assert_eq!(e.text(), "shelld");
        key(&mut e, "right", CMD);
        typ(&mut e, "!");
        assert_eq!(e.text(), "shelld!");
    }

    #[test]
    fn shift_extends_and_plain_arrow_collapses() {
        let mut e = LineEdit::new("abcd");
        key(&mut e, "left", SHIFT);
        key(&mut e, "left", SHIFT);
        assert_eq!(e.selection(), Some(2..4));
        assert_eq!(e.parts(), ("ab", "cd", ""));
        key(&mut e, "left", NONE);
        assert_eq!(e.selection(), None);
        typ(&mut e, "X");
        assert_eq!(e.text(), "abXcd");
    }

    #[test]
    fn word_moves_and_deletes() {
        let mut e = LineEdit::new("foo bar-baz");
        key(&mut e, "left", ALT);
        typ(&mut e, "|");
        assert_eq!(e.text(), "foo bar-|baz");
        let mut e = LineEdit::new("foo bar baz");
        assert_eq!(key(&mut e, "backspace", ALT), Edit::Changed);
        assert_eq!(e.text(), "foo bar ");
        assert_eq!(key(&mut e, "backspace", CMD), Edit::Changed);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn forward_delete_and_edges() {
        let mut e = LineEdit::new("ab");
        key(&mut e, "home", NONE);
        key(&mut e, "delete", NONE);
        assert_eq!(e.text(), "b");
        let mut e = LineEdit::new("");
        assert_eq!(key(&mut e, "backspace", NONE), Edit::Moved);
    }

    #[test]
    fn multibyte_text_is_safe() {
        let mut e = LineEdit::new("héllo 日本");
        key(&mut e, "left", NONE);
        key(&mut e, "backspace", NONE);
        assert_eq!(e.text(), "héllo 本");
        key(&mut e, "left", ALT);
        key(&mut e, "left", ALT);
        typ(&mut e, "ü");
        assert_eq!(e.text(), "ühéllo 本");
    }

    #[test]
    fn masked_keeps_caret_and_selection() {
        let mut e = LineEdit::new("sk-é1");
        key(&mut e, "left", NONE);
        key(&mut e, "left", SHIFT);
        let m = e.masked();
        assert_eq!(m.parts(), ("•••", "•", "•"));
    }

    #[test]
    fn view_keys_stay_unhandled() {
        let mut e = LineEdit::new("x");
        for k in ["up", "down", "enter", "escape", "tab"] {
            assert_eq!(key(&mut e, k, NONE), Edit::Unhandled, "{k}");
        }
        assert_eq!(key(&mut e, "w", CMD), Edit::Unhandled);
        assert_eq!(key(&mut e, "k", CMD), Edit::Unhandled);
    }
}
