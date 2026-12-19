//! Notch-hugging dictation HUD (design: KestrelVoiceHUD; ADR-0008, ADR-0012).
//!
//! A non-activating borderless window at status-bar level. On a notched display it spans
//! the camera housing with a wing on each side (logo + level bars | timer + Esc); on other
//! displays it is a pill under the menu bar. It never takes focus, is created when
//! dictation starts and destroyed when it ends. It redraws at ≤ 20 fps only while open.

use crate::dictation::{self, HudPhase};
use gpui::{
    App, AppContext, Bounds, Context, DisplayId, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, size,
};
use kestrel_platform::{DisplayGeometry, OverlayLevel};
use kestrel_ui::components::{icon, keycap};
use kestrel_ui::theme::{HAIRLINE, radius, space};
use kestrel_ui::{Theme, Typography};
use std::time::Duration;

pub const BARS: usize = 6;
/// ~20 fps redraw while listening/transcribing.
const FRAME: Duration = Duration::from_millis(50);

/// Sizes derived from the theme's spacing scale (the design's w-6 tile, w-1 bars with
/// gap-1, px-3 wing padding).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudLayout {
    pub tile: f32,
    pub bar_width: f32,
    pub bar_gap: f32,
    pub bar_max: f32,
    pub pad: f32,
    pub pill_height: f32,
    /// Gap between the menu bar and the fallback pill.
    pub gap: f32,
}

impl HudLayout {
    pub fn from_theme() -> Self {
        Self {
            tile: space::XL.as_f32(),
            bar_width: space::XS.as_f32(),
            bar_gap: space::XS.as_f32(),
            bar_max: (space::LG + space::XS).as_f32(),
            pad: space::MD.as_f32(),
            pill_height: (space::XL + space::SM).as_f32(),
            gap: space::SM.as_f32(),
        }
    }

    /// Width of one wing: padding + logo tile + gap + bars.
    pub fn wing(&self) -> f32 {
        let bars = BARS as f32 * self.bar_width + (BARS - 1) as f32 * self.bar_gap;
        2.0 * self.pad + self.tile + self.pad + bars
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HudShape {
    /// Wings either side of the camera housing; the middle is the notch.
    Notch { notch_width: f32 },
    /// Free-standing pill under the menu bar.
    Pill,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudFrame {
    pub display_id: u32,
    /// (x, y, width, height) in the display's top-left points.
    pub rect: (f32, f32, f32, f32),
    pub shape: HudShape,
}

/// Where the HUD goes on display `d`.
pub fn frame(d: &DisplayGeometry, l: &HudLayout) -> HudFrame {
    let wing = l.wing();
    match d.notch {
        Some((x, w, h)) if w > 0.0 && h > 0.0 => HudFrame {
            display_id: d.id,
            rect: (x - wing, 0.0, w + 2.0 * wing, h),
            shape: HudShape::Notch { notch_width: w },
        },
        _ => pill(d, 2.0 * wing, l),
    }
}

/// A centred pill of `width` under the menu bar (also used for short notices).
pub fn pill(d: &DisplayGeometry, width: f32, l: &HudLayout) -> HudFrame {
    let width = width.min(d.width);
    HudFrame {
        display_id: d.id,
        rect: (
            ((d.width - width) / 2.0).round(),
            d.menu_bar_height + l.gap,
            width,
            l.pill_height,
        ),
        shape: HudShape::Pill,
    }
}

/// The display with the frontmost app's window, else the main display.
pub fn target_display() -> Option<DisplayGeometry> {
    let all = kestrel_platform::displays();
    let focused = kestrel_platform::voice::focused_display();
    focused
        .and_then(|id| all.iter().find(|d| d.id == id).copied())
        .or_else(|| all.first().copied())
}

pub struct Hud {
    shape: HudShape,
    notice: Option<SharedString>,
    _ticker: Option<Task<()>>,
}

impl Hud {
    fn new(shape: HudShape, notice: Option<SharedString>, cx: &mut Context<Self>) -> Self {
        // Notices are static; the live HUD redraws until its window is removed.
        let ticker = notice.is_none().then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(FRAME).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
        Self {
            shape,
            notice,
            _ticker: ticker,
        }
    }
}

/// Open a HUD window. `notice` shows a one-line message pill instead of the live HUD.
pub fn open(
    notice: Option<SharedString>,
    cx: &mut App,
) -> Option<Task<anyhow::Result<gpui::AnyWindowHandle>>> {
    let display = target_display()?;
    let layout = HudLayout::from_theme();
    let f = match &notice {
        Some(text) => pill(&display, notice_width(text, &layout), &layout),
        None => frame(&display, &layout),
    };
    let (x, y, w, h) = f.rect;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        })),
        display_id: Some(DisplayId::new(u64::from(f.display_id))),
        titlebar: None,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        focus: false,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        if let Some(view) = kestrel_module_api::shell::native_view(window) {
            kestrel_platform::configure_overlay(view, f.display_id, f.rect, OverlayLevel::Hud);
        }
        cx.new(|cx| Hud::new(f.shape, notice, cx))
    });
    Some(cx.spawn(async move |_| opening.await.map(Into::into)))
}

/// Rough width of a notice pill: label-sm glyphs average ~0.6 em, plus icon and padding.
fn notice_width(text: &str, l: &HudLayout) -> f32 {
    const EM: f32 = 12.0; // t_label_sm size
    text.chars().count() as f32 * EM * 0.6 + l.tile + 3.0 * l.pad
}

fn bar_color(t: &Theme) -> gpui::Hsla {
    if t.is_dark {
        t.colors.tertiary
    } else {
        t.colors.primary
    }
}

fn timer_text(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let c = t.colors;
        let l = HudLayout::from_theme();
        let wing = l.wing();
        let frame = div()
            .size_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .border_color(c.outline_variant)
            .bg(if t.is_dark {
                c.surface_container_low
            } else {
                c.surface
            })
            .text_color(c.on_surface);

        if let Some(text) = &self.notice {
            return frame
                .rounded(radius::LG)
                .border(HAIRLINE)
                .justify_center()
                .gap(space::SM)
                .px(px(l.pad))
                .child(icon("mic", 14., c.on_surface_variant))
                .child(div().t_label_sm().truncate().child(text.clone()));
        }

        let snap = dictation::hud_snapshot(cx);
        let listening = snap.phase == HudPhase::Listening;
        let live = listening && snap.live;
        let color = if live { bar_color(&t) } else { c.outline };
        let bars = div()
            .flex()
            .items_center()
            .gap(px(l.bar_gap))
            .children(snap.levels.iter().map(|lvl| {
                let h = l.bar_width + (l.bar_max - l.bar_width) * lvl.clamp(0.0, 1.0);
                div().w(px(l.bar_width)).h(px(h)).rounded_full().bg(color)
            }));
        let left = div()
            .w(px(wing))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(l.pad))
            .px(px(l.pad))
            .child(
                div()
                    .size(px(l.tile))
                    .flex_none()
                    .rounded(radius::SM)
                    .bg(c.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("kestrel", 13., c.on_accent)),
            )
            .child(bars);
        let right = div()
            .w(px(wing))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(l.pad))
            .px(px(l.pad))
            .child(
                div()
                    .t_mono_sm()
                    .text_color(if listening {
                        c.on_surface
                    } else {
                        c.on_surface_variant
                    })
                    .child(if listening {
                        timer_text(snap.elapsed)
                    } else {
                        "···".into()
                    }),
            )
            .child(
                div()
                    .id("hud-cancel")
                    .cursor_pointer()
                    .on_click(|_, _, cx| dictation::cancel(cx))
                    .child(keycap(&t, "Esc")),
            );

        match self.shape {
            HudShape::Notch { notch_width } => frame
                .rounded_b(radius::LG)
                .border_x(HAIRLINE)
                .border_b(HAIRLINE)
                .child(left)
                .child(
                    div()
                        .w(px(notch_width))
                        .h_full()
                        .flex_none()
                        .bg(if t.is_dark {
                            c.surface_container_lowest
                        } else {
                            c.primary
                        }),
                )
                .child(right),
            HudShape::Pill => frame
                .rounded(radius::LG)
                .border(HAIRLINE)
                .child(left)
                .child(div().w(HAIRLINE).h(px(l.tile)).bg(c.outline_variant))
                .child(right),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(notch: Option<(f32, f32, f32)>) -> DisplayGeometry {
        DisplayGeometry {
            id: 7,
            width: 1470.0,
            height: 956.0,
            scale: 2.0,
            menu_bar_height: 37.0,
            notch,
        }
    }

    fn layout() -> HudLayout {
        HudLayout {
            tile: 24.0,
            bar_width: 4.0,
            bar_gap: 4.0,
            bar_max: 20.0,
            pad: 12.0,
            pill_height: 32.0,
            gap: 8.0,
        }
    }

    #[test]
    fn wing_fits_tile_and_bars() {
        // 12 + 24 + 12 + (6·4 + 5·4) + 12
        assert_eq!(layout().wing(), 104.0);
    }

    #[test]
    fn hugs_the_notch() {
        let f = frame(&display(Some((650.0, 170.0, 37.0))), &layout());
        assert_eq!(f.display_id, 7);
        assert_eq!(f.rect, (546.0, 0.0, 378.0, 37.0));
        assert_eq!(f.shape, HudShape::Notch { notch_width: 170.0 });
        // Symmetric around the notch.
        let (x, _, w, _) = f.rect;
        assert_eq!(x + w / 2.0, 650.0 + 85.0);
    }

    #[test]
    fn pill_under_menu_bar_without_notch() {
        let f = frame(&display(None), &layout());
        assert_eq!(f.shape, HudShape::Pill);
        assert_eq!(f.rect, (631.0, 45.0, 208.0, 32.0));
        let wide = pill(&display(None), 5000.0, &layout());
        assert_eq!(wide.rect.0, 0.0);
        assert_eq!(wide.rect.2, 1470.0);
    }

    #[test]
    fn timer_format() {
        assert_eq!(timer_text(Duration::from_millis(4_900)), "0:04");
        assert_eq!(timer_text(Duration::from_secs(75)), "1:15");
    }
}
