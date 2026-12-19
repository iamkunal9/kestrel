//! DESIGN.md type scale as a `Styled` extension: `.t_title_md()`, `.t_mono_sm()`, ...

use crate::{FONT_BODY, FONT_MONO, FONT_SANS};
use gpui::{FontWeight, Styled, px};

pub trait Typography: Styled + Sized {
    fn type_style(self, family: &'static str, size: f32, line: f32, weight: FontWeight) -> Self {
        self.font_family(family)
            .text_size(px(size))
            .line_height(px(line))
            .font_weight(weight)
    }
    /// 22/28 DM Sans 600 — settings pane titles.
    fn t_headline_lg(self) -> Self {
        self.type_style(FONT_SANS, 22., 28., FontWeight::SEMIBOLD)
    }
    /// 16/22 DM Sans 600.
    fn t_title_lg(self) -> Self {
        self.type_style(FONT_SANS, 16., 22., FontWeight::SEMIBOLD)
    }
    /// 14/20 DM Sans 600 — card titles, row titles.
    fn t_title_md(self) -> Self {
        self.type_style(FONT_SANS, 14., 20., FontWeight::SEMIBOLD)
    }
    /// 13/19 Geist 400 — body copy.
    fn t_body_md(self) -> Self {
        self.type_style(FONT_BODY, 13., 19., FontWeight::NORMAL)
    }
    /// 12/17 Geist 400 — secondary copy.
    fn t_body_sm(self) -> Self {
        self.type_style(FONT_BODY, 12., 17., FontWeight::NORMAL)
    }
    /// 13/18 DM Sans 500 — buttons, sidebar items.
    fn t_label_lg(self) -> Self {
        self.type_style(FONT_SANS, 13., 18., FontWeight::MEDIUM)
    }
    /// 12/14 DM Sans 500 — chips, tabs.
    fn t_label_sm(self) -> Self {
        self.type_style(FONT_SANS, 12., 14., FontWeight::MEDIUM)
    }
    /// 12/14 DM Mono 500 — keycaps, timestamps, paths.
    fn t_mono_sm(self) -> Self {
        self.type_style(FONT_MONO, 12., 14., FontWeight::MEDIUM)
    }
}

impl<T: Styled> Typography for T {}
