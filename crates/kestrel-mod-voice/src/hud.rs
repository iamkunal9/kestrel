//! Notch-hugging dictation HUD (design: KestrelVoiceHUD; ADR-0008, ADR-0012, ADR-0040).
//!
//! On a notched MacBook the HUD is drawn as the camera housing itself "growing": a pure
//! black silhouette exactly as tall as the notch, with the housing's concave shoulders
//! and rounded bottom corners, extending a wing on each side — the Kestrel mark on the
//! left, live level bars on the right. Nothing is interactive (clicks pass through to the
//! menu bar); Esc cancels via a temporary global shortcut held only while dictating. The
//! one exception is an error notice with a Retry button (ADR-0042), which takes clicks.
//!
//! Every size derives from the live notch height (≈32 pt on 14" / 13" / 15", ≈38 pt on
//! 16" at default scaling; both vary with the chosen resolution), so no model table is
//! hard-coded. Without a notch (external displays, older Macs, full-screen spaces) the
//! same content sits in a black capsule under the menu bar. A camera "pill" (gap narrower
//! than 3× its height) gets a full capsule around it.
//!
//! Window lifetime = dictation. The 180 ms entry animation runs from the display link;
//! after that a ~30 Hz timer redraws only when the bars would change, so the display link
//! is idle between frames (ADR-0058). Notices never redraw (ADR-0050).

use crate::dictation::{self, HudPhase, HudSnapshot};
use gpui::{
    App, AppContext, Bounds, Context, DisplayId, Hsla, InteractiveElement, IntoElement,
    ParentElement, PathBuilder, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Task, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div,
    point, px, size,
};
use kestrel_platform::{DisplayGeometry, OverlayLevel};
use kestrel_ui::components::icon;
use kestrel_ui::theme::{motion, space};
use kestrel_ui::{Palette, Typography};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const BARS: usize = 4;
/// Live redraw tick after the entry animation while listening: the level meter's own
/// rate (20 Hz), so no new level is missed and no tick finds nothing new. A timer rather
/// than `on_next_frame`: a pending next-frame callback keeps the display link running at
/// 120 Hz, ~125 wakeups/s even while the bars stand still (ADR-0058).
const FRAME: Duration = Duration::from_millis(50);
/// Tick while transcribing: the slow waiting wave needs no more than ~12 fps.
const FRAME_WAITING: Duration = Duration::from_millis(80);

/// Geometry of the HUD, all derived from the notch (or menu-bar) height `h`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudLayout {
    /// Band height: the notch height, or the capsule height without a notch.
    pub h: f32,
    /// Extra width on each side of the housing.
    pub wing: f32,
    /// Concave "shoulder" radius where the silhouette meets the top bezel.
    pub shoulder: f32,
    /// Bottom-corner radius of the silhouette.
    pub bottom: f32,
    pub mark: f32,
    pub bar_width: f32,
    pub bar_gap: f32,
    pub bar_max: f32,
}

impl HudLayout {
    pub fn for_height(h: f32) -> Self {
        let h = h.max(24.0);
        // The mark and the bar group are the same square size so the two wings balance
        // (user feedback 2026-12-20): 4 bars of width w with gaps g fill exactly `mark`.
        let mark = (h * 0.5).round();
        let bar_width = (mark / 6.4).max(2.0);
        let bar_gap = (mark - BARS as f32 * bar_width) / (BARS - 1) as f32;
        Self {
            h,
            wing: (h * 1.25).round(),
            shoulder: (h * 0.19).round().max(4.0),
            bottom: (h * 0.32).round(),
            mark,
            bar_width,
            bar_gap,
            bar_max: mark,
        }
    }

    /// Notch HUD: content sized from the notch height, but the black band drops a little
    /// below the housing (~0.22·h: +7 pt on a 32 pt notch) so it reads as the notch
    /// growing, not as a strip glued under the bezel (ADR-0053).
    pub fn for_notch(notch_h: f32) -> Self {
        let mut l = Self::for_height(notch_h);
        l.h = (l.h + (notch_h * 0.22).round()).round();
        l.bottom = (l.h * 0.36).round();
        l
    }

    #[cfg(test)]
    pub fn bars_width(&self) -> f32 {
        BARS as f32 * self.bar_width + (BARS - 1) as f32 * self.bar_gap
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HudShape {
    /// Silhouette growing out of a camera notch of `notch_width`.
    Notch { notch_width: f32 },
    /// Capsule around a camera pill (Dynamic-Island style cutout).
    Island { cutout_width: f32 },
    /// Free-standing capsule under the menu bar (no cutout, or full-screen space).
    Capsule,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudFrame {
    pub display_id: u32,
    /// (x, y, width, height) in the display's top-left points.
    pub rect: (f32, f32, f32, f32),
    pub shape: HudShape,
    pub layout: HudLayout,
}

/// Capsule height when there is no notch to match (the design's pill).
const CAPSULE_H: f32 = 30.0;

/// Where the HUD goes on display `d`.
pub fn frame(d: &DisplayGeometry) -> HudFrame {
    match d.notch {
        Some((x, w, h)) if w > 0.0 && h > 0.0 => {
            let l = HudLayout::for_height(h);
            if w < 3.0 * h {
                // Camera pill: a capsule that clears the cutout by one wing each side.
                let total = w + 2.0 * l.wing;
                HudFrame {
                    display_id: d.id,
                    rect: ((x - l.wing).round(), 0.0, total.round(), h),
                    shape: HudShape::Island { cutout_width: w },
                    layout: l,
                }
            } else {
                let l = HudLayout::for_notch(h);
                let total = w + 2.0 * (l.wing + l.shoulder);
                HudFrame {
                    display_id: d.id,
                    rect: ((x - l.wing - l.shoulder).round(), 0.0, total.round(), l.h),
                    shape: HudShape::Notch { notch_width: w },
                    layout: l,
                }
            }
        }
        _ => capsule(d, None),
    }
}

/// A centred capsule under the menu bar; `width` overrides the live-HUD width (notices).
pub fn capsule(d: &DisplayGeometry, width: Option<f32>) -> HudFrame {
    let l = HudLayout::for_height(CAPSULE_H);
    let w = width
        .unwrap_or(2.0 * l.wing + space::MD.as_f32())
        .min(d.width);
    HudFrame {
        display_id: d.id,
        rect: (
            ((d.width - w) / 2.0).round(),
            d.menu_bar_height + space::SM.as_f32(),
            w.round(),
            l.h,
        ),
        shape: HudShape::Capsule,
        layout: l,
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

/// The HUD always sits on hardware black, so it uses the dark palette regardless of theme.
/// The HUD's palette, built once (it converts ~20 colours per call).
fn ink() -> &'static Palette {
    static INK: OnceLock<Palette> = OnceLock::new();
    INK.get_or_init(Palette::dark)
}

/// Silhouette inputs, as bits so the cache key is exact.
type PathKey = [u32; 4];

/// The last silhouette built, reused while its geometry is unchanged (every frame after
/// the entry animation).
type PathCache = Rc<RefCell<Option<(PathKey, gpui::Path)>>>;

fn hardware_black() -> Hsla {
    gpui::black()
}

pub struct Hud {
    frame: HudFrame,
    notice: Option<SharedString>,
    retry: bool,
    opened: Instant,
    /// What the last frame showed; a tick that would look the same is skipped.
    shown: Option<Look>,
    /// Redraws the live HUD at `FRAME` once the entry animation is done.
    ticker: Option<Task<()>>,
    path: PathCache,
}

/// What a live frame looks like: phase, mic state and bar heights in whole points.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    phase: HudPhase,
    live: bool,
    bars: [u8; BARS],
}

impl Look {
    fn of(snap: &HudSnapshot, l: &HudLayout) -> Self {
        Self {
            phase: snap.phase,
            live: snap.live,
            bars: snap.levels.map(|lvl| bar_height(lvl, l).round() as u8),
        }
    }
}

fn bar_height(level: f32, l: &HudLayout) -> f32 {
    l.bar_width + (l.bar_max - l.bar_width) * level.clamp(0.0, 1.0)
}

impl Hud {
    fn new(frame: HudFrame, notice: Option<SharedString>, retry: bool) -> Self {
        Self {
            frame,
            notice,
            retry,
            opened: Instant::now(),
            shown: None,
            ticker: None,
            path: PathCache::default(),
        }
    }

    /// 0 → 1 over the design's surface-enter duration, ease-out.
    fn grow(&self) -> f32 {
        let t = (self.opened.elapsed().as_secs_f32() / motion::SURFACE_ENTER.as_secs_f32())
            .clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(4)
    }
}

/// Open a HUD window. `notice` shows a one-line message capsule instead of the live HUD;
/// `retry` adds a Retry button to it (and lets the window take clicks).
pub fn open(
    notice: Option<SharedString>,
    retry: bool,
    cx: &mut App,
) -> Option<Task<anyhow::Result<gpui::AnyWindowHandle>>> {
    let display = target_display()?;
    let retry = retry && notice.is_some();
    let f = match &notice {
        Some(text) => capsule(
            &display,
            Some(notice_width(text) + if retry { retry_width() } else { 0.0 }),
        ),
        None => frame(&display),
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
        // The HUD is never active, which would cap its entry animation at 30 fps;
        // live redraws pace themselves (`next_frame`, ADR-0050/0051).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        if let Some(view) = kestrel_module_api::shell::native_view(window) {
            kestrel_platform::configure_overlay(view, f.display_id, f.rect, OverlayLevel::Hud);
            if retry {
                kestrel_platform::voice::set_overlay_clickable(view, true);
            }
        }
        cx.new(|_| Hud::new(f, notice, retry))
    });
    Some(cx.spawn(async move |_| opening.await.map(Into::into)))
}

/// Extra notice width for the Retry button ("Retry" in label-sm plus the row gap).
fn retry_width() -> f32 {
    notice_width("Retry") - notice_width("") + space::SM.as_f32()
}

/// Rough width of a notice capsule: label-sm glyphs average ~0.6 em, plus icon and padding.
fn notice_width(text: &str) -> f32 {
    const EM: f32 = 12.0; // t_label_sm size
    text.chars().count() as f32 * EM * 0.6 + 14.0 + 3.0 * space::MD.as_f32()
}

/// Notch silhouette in window-local points: shoulders curving out of the top bezel,
/// straight sides, rounded bottom. `left`/`right` are the body's outer edges.
fn silhouette(
    origin: gpui::Point<Pixels>,
    left: f32,
    right: f32,
    l: &HudLayout,
) -> Option<gpui::Path> {
    let p = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    let (s, r, h) = (l.shoulder, l.bottom.min((right - left) / 2.0), l.h);
    let mut b = PathBuilder::fill();
    b.move_to(p(left - s, 0.0));
    b.line_to(p(right + s, 0.0));
    b.curve_to(p(right, s), p(right, 0.0));
    b.line_to(p(right, h - r));
    b.curve_to(p(right - r, h), p(right, h));
    b.line_to(p(left + r, h));
    b.curve_to(p(left, h - r), p(left, h));
    b.line_to(p(left, s));
    b.curve_to(p(left - s, 0.0), p(left, 0.0));
    b.close();
    b.build().ok()
}

impl Render for Hud {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("voice-hud");
        let ink = ink();
        let f = self.frame;
        let l = f.layout;
        let (_, _, w, h) = f.rect;

        if let Some(text) = &self.notice {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(space::SM)
                .px(space::MD)
                .rounded_full()
                .bg(hardware_black())
                .border_1()
                .border_color(ink.outline_variant)
                .text_color(ink.on_surface)
                .child(icon("mic", 14., ink.tertiary))
                .child(div().min_w_0().t_label_sm().truncate().child(text.clone()))
                .when_capsule(self.retry, |d| {
                    d.child(
                        div()
                            .id("voice-retry")
                            .flex_none()
                            .t_label_sm()
                            .text_color(ink.tertiary)
                            .cursor_pointer()
                            .child("Retry")
                            .on_click(|_, _, cx| dictation::retry(cx)),
                    )
                })
                .into_any_element();
        }

        let grow = self.grow();
        let snap = dictation::hud_snapshot(cx);
        self.shown = Some(Look::of(&snap, &l));
        if grow < 1.0 {
            // The entry animation runs at the display's full rate.
            window.request_animation_frame();
        } else if snap.phase != HudPhase::Idle && self.ticker.is_none() {
            self.ticker = Some(ticker(cx));
        }
        let live = snap.phase == HudPhase::Listening && snap.live;
        let bar_color = if live { ink.tertiary } else { ink.outline };

        // Body edges for the current grow progress (the wings slide out of the housing).
        let (left, right) = match f.shape {
            HudShape::Notch { notch_width } => {
                let centre = w / 2.0;
                let half = notch_width / 2.0 + l.wing * grow;
                (centre - half, centre + half)
            }
            HudShape::Island { .. } | HudShape::Capsule => {
                let inset = (w / 2.0 - h / 2.0) * (1.0 - grow);
                (inset, w - inset)
            }
        };
        let content_alpha = ((grow - 0.5) * 2.0).clamp(0.0, 1.0);

        let bars = div()
            .flex()
            .items_center()
            .gap(px(l.bar_gap))
            .children(snap.levels.iter().map(|lvl| {
                let bh = bar_height(*lvl, &l);
                div()
                    .w(px(l.bar_width))
                    .h(px(bh))
                    .rounded_full()
                    .bg(bar_color)
            }));
        let wing_box = |x: f32| {
            div()
                .absolute()
                .top_0()
                .left(px(x))
                .w(px(l.wing))
                .h(px(h))
                .flex()
                .items_center()
                .justify_center()
        };
        let (lx, rx) = match f.shape {
            HudShape::Notch { notch_width } => {
                let body_l = w / 2.0 - notch_width / 2.0 - l.wing;
                (body_l, w / 2.0 + notch_width / 2.0)
            }
            _ => (0.0, w - l.wing),
        };

        let cache = self.path.clone();
        let background = match f.shape {
            HudShape::Notch { .. } => canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let key = [
                        bounds.origin.x.as_f32().to_bits(),
                        bounds.origin.y.as_f32().to_bits(),
                        left.to_bits(),
                        right.to_bits(),
                    ];
                    let mut cache = cache.borrow_mut();
                    if cache.as_ref().is_none_or(|(k, _)| *k != key) {
                        *cache = silhouette(bounds.origin, left, right, &l).map(|p| (key, p));
                    }
                    if let Some((_, path)) = cache.as_ref() {
                        window.paint_path(path.clone(), hardware_black());
                    }
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
            _ => div()
                .absolute()
                .top_0()
                .left(px(left))
                .w(px(right - left))
                .h(px(h))
                .rounded_full()
                .bg(hardware_black())
                .when_capsule(f.shape == HudShape::Capsule, |d| {
                    d.border_1().border_color(ink.outline_variant)
                })
                .into_any_element(),
        };

        div()
            .size_full()
            .relative()
            .child(background)
            .child(
                wing_box(lx)
                    .opacity(content_alpha)
                    .child(icon("kestrel", l.mark, ink.tertiary)),
            )
            .child(wing_box(rx).opacity(content_alpha).child(bars))
            .into_any_element()
    }
}

/// Every tick, redraw only if the HUD would look different (quiet input barely moves
/// the bars, so most ticks draw nothing). Ends with the window or when dictation goes
/// idle; between ticks nothing keeps the display link awake.
fn ticker(cx: &mut Context<Hud>) -> Task<()> {
    cx.spawn(async move |hud, cx| {
        let mut tick = FRAME;
        loop {
            cx.background_executor().timer(tick).await;
            let next = hud.update(cx, |h, cx| {
                let snap = dictation::hud_snapshot(cx);
                if h.shown != Some(Look::of(&snap, &h.frame.layout)) {
                    cx.notify();
                }
                tick_for(snap.phase)
            });
            match next {
                Ok(Some(t)) => tick = t,
                _ => break,
            }
        }
    })
}

/// Redraw tick for a phase; `None` stops the ticker.
fn tick_for(phase: HudPhase) -> Option<Duration> {
    match phase {
        HudPhase::Listening => Some(FRAME),
        HudPhase::Transcribing => Some(FRAME_WAITING),
        HudPhase::Idle => None,
    }
}

/// `when` without importing FluentBuilder into every call site above.
trait WhenCapsule: Sized {
    fn when_capsule(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
}
impl<T: Styled> WhenCapsule for T {}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(notch: Option<(f32, f32, f32)>) -> DisplayGeometry {
        DisplayGeometry {
            id: 7,
            width: 1512.0,
            height: 982.0,
            scale: 2.0,
            menu_bar_height: 37.0,
            notch,
        }
    }

    #[test]
    fn layout_scales_with_notch_height() {
        let a = HudLayout::for_height(32.0); // 14" / 13" / 15" default scaling
        assert_eq!(
            (a.wing, a.shoulder, a.bottom, a.mark, a.bar_max),
            (40.0, 6.0, 10.0, 16.0, 16.0)
        );
        let b = HudLayout::for_height(38.0); // 16" default scaling
        assert_eq!((b.wing, b.shoulder, b.bottom), (48.0, 7.0, 12.0));
        // Balanced wings: the bar group is exactly as wide as the mark.
        for l in [a, b] {
            assert!(
                (l.bars_width() - l.mark).abs() < 0.01,
                "bars {} vs mark {}",
                l.bars_width(),
                l.mark
            );
            assert!(l.bar_gap >= 1.0 && l.mark < l.wing - 8.0);
        }
        // The notch band drops below the housing.
        assert_eq!(HudLayout::for_notch(32.0).h, 39.0);
        assert_eq!(HudLayout::for_notch(38.0).h, 46.0);
    }

    #[test]
    fn hugs_a_14_inch_notch_symmetrically() {
        // 14" MacBook Pro at default scaling: ~185 × 32 pt notch centred on 1512 pt.
        let notch_x = (1512.0 - 185.0) / 2.0;
        let f = frame(&display(Some((notch_x, 185.0, 32.0))));
        assert_eq!(f.shape, HudShape::Notch { notch_width: 185.0 });
        let (x, y, w, h) = f.rect;
        assert_eq!(
            (y, h),
            (0.0, 39.0),
            "flush with the top edge, a little below the notch"
        );
        assert!((x + w / 2.0 - 756.0).abs() <= 0.5, "centred on the notch");
        assert_eq!(w, 185.0 + 2.0 * (40.0 + 6.0));
    }

    #[test]
    fn island_and_capsule_fallbacks() {
        let island = frame(&display(Some((720.0, 72.0, 32.0))));
        assert!(matches!(island.shape, HudShape::Island { .. }));
        let cap = frame(&display(None));
        assert_eq!(cap.shape, HudShape::Capsule);
        assert_eq!(cap.rect.1, 37.0 + 8.0, "under the menu bar");
        assert_eq!(cap.rect.3, CAPSULE_H);
        let wide = capsule(&display(None), Some(5000.0));
        assert_eq!((wide.rect.0, wide.rect.2), (0.0, 1512.0));
    }

    #[test]
    fn ticker_paces_by_phase_and_stops_when_idle() {
        assert_eq!(tick_for(HudPhase::Listening), Some(FRAME));
        assert_eq!(tick_for(HudPhase::Transcribing), Some(FRAME_WAITING));
        assert_eq!(tick_for(HudPhase::Idle), None);
        // Never faster than the meter's 20 Hz: a faster tick only adds wakeups.
        assert!(FRAME >= Duration::from_millis(50));
    }

    #[test]
    fn palette_is_built_once() {
        assert!(std::ptr::eq(ink(), ink()));
    }

    #[test]
    fn silhouette_builds_for_any_progress() {
        let l = HudLayout::for_height(32.0);
        for (lft, rgt) in [(46.0, 231.0), (86.0, 191.0), (100.0, 101.0)] {
            assert!(silhouette(point(px(0.), px(0.)), lft, rgt, &l).is_some());
        }
    }
}
