//! DESIGN.md type scale as a `Styled` extension: `.t_title_md()`, `.t_mono_sm()`, ...

use crate::{FONT_MONO, FONT_UI};
use gpui::{FontWeight, Styled, px};

pub trait Typography: Styled + Sized {
    fn type_style(self, family: &'static str, size: f32, line: f32, weight: FontWeight) -> Self {
        self.font_family(family)
            .text_size(px(size))
            .line_height(px(line))
            .font_weight(weight)
    }
    /// 20/26 600 — settings pane titles.
    fn t_headline_lg(self) -> Self {
        self.type_style(FONT_UI, 20., 26., FontWeight::SEMIBOLD)
    }
    /// 20/26 400 — the search field at the top of a window.
    fn t_search(self) -> Self {
        self.type_style(FONT_UI, 20., 26., FontWeight::NORMAL)
    }
    /// 12/16 400 — keys inside a shortcut.
    fn t_key(self) -> Self {
        self.type_style(FONT_UI, 12., 16., FontWeight::NORMAL)
    }
    /// 16/22 600.
    fn t_title_lg(self) -> Self {
        self.type_style(FONT_UI, 16., 22., FontWeight::SEMIBOLD)
    }
    /// 14/20 600 — card titles, row titles.
    fn t_title_md(self) -> Self {
        self.type_style(FONT_UI, 14., 20., FontWeight::SEMIBOLD)
    }
    /// 13/19 400 — body copy.
    fn t_body_md(self) -> Self {
        self.type_style(FONT_UI, 13., 19., FontWeight::NORMAL)
    }
    /// 12/17 400 — secondary copy.
    fn t_body_sm(self) -> Self {
        self.type_style(FONT_UI, 12., 17., FontWeight::NORMAL)
    }
    /// 13/18 500 — buttons, sidebar items.
    fn t_label_lg(self) -> Self {
        self.type_style(FONT_UI, 13., 18., FontWeight::MEDIUM)
    }
    /// 12/16 500 — chips, tabs.
    fn t_label_sm(self) -> Self {
        self.type_style(FONT_UI, 12., 16., FontWeight::MEDIUM)
    }
    /// 12/14 mono 500 — keycaps, timestamps, paths.
    fn t_mono_sm(self) -> Self {
        self.type_style(FONT_MONO, 12., 14., FontWeight::MEDIUM)
    }
}

impl<T: Styled> Typography for T {}
