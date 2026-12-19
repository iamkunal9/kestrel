//! Freeze-then-select area overlay (ADR-0028): every display is captured first, then one
//! borderless GPUI window per display covers it completely (menu bar and notch included)
//! showing the frozen frame. Drag selects, click / Enter takes the whole display, Esc
//! cancels. All windows and frozen frames are released as soon as a choice is made.

use crate::geometry::{Rect, crop_bgra, selection_to_pixels, size_label};
use crate::{Origin, Purpose};
use gpui::{
    App, AppContext, Bounds, Context, CursorStyle, DisplayId, FocusHandle, Global,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, RenderImage, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div, fill, point, px, size,
};
use kestrel_platform::capture::CapturedImage;
use kestrel_platform::{DisplayGeometry, OverlayLevel};
use kestrel_ui::Typography;
use kestrel_ui::theme::{HAIRLINE, capture as tokens, radius, space};
use std::sync::Arc;

#[derive(Default)]
struct Selecting {
    active: bool,
    purpose: Option<Purpose>,
    windows: Vec<WindowHandle<Overlay>>,
    /// Overlay windows still being created.
    opening: usize,
}
impl Global for Selecting {}

pub fn is_active(cx: &App) -> bool {
    cx.try_global::<Selecting>().is_some_and(|s| s.active)
}

/// BGRA frame → GPUI image (moves the buffer, no copy).
pub fn render_image(img: CapturedImage) -> Option<Arc<RenderImage>> {
    let buf = image::RgbaImage::from_raw(img.width, img.height, img.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// Capture every display, then show the selection overlays.
pub fn start(purpose: Purpose, cx: &mut App) {
    if is_active(cx) {
        return;
    }
    kestrel_module_api::shell::close_popover(cx);
    let displays = kestrel_platform::displays();
    if displays.is_empty() {
        return;
    }
    let state = cx.default_global::<Selecting>();
    state.active = true;
    state.purpose = Some(purpose);
    let focus_display = kestrel_platform::capture::display_under_cursor();
    // Start every capture at once; they complete on SCK's queue.
    // Each capture times out on its own (`CAPTURE_TIMEOUT`), so `active` always clears.
    let pending: Vec<_> = displays
        .iter()
        .map(|d| (*d, crate::capture_async(d.id, cx)))
        .collect();
    cx.spawn(async move |cx| {
        let mut frames = Vec::new();
        let mut error = None;
        for (d, rx) in pending {
            match rx.await {
                Ok(img) => frames.push((d, img)),
                Err(e) => error = Some(e),
            }
        }
        cx.update(|cx| {
            if frames.is_empty() {
                cx.default_global::<Selecting>().active = false;
                crate::capture_failed(error, cx);
                return;
            }
            let focus = focus_display
                .filter(|id| frames.iter().any(|(d, _)| d.id == *id))
                .unwrap_or(frames[0].0.id);
            cx.default_global::<Selecting>().opening = frames.len();
            for (d, img) in frames {
                open_overlay(d, img, d.id == focus, cx);
            }
            cx.activate(true);
        });
    })
    .detach();
}

fn open_overlay(d: DisplayGeometry, img: CapturedImage, focused: bool, cx: &mut App) {
    let img_px = (img.width, img.height);
    let Some(image) = render_image(img) else {
        overlay_failed(cx);
        return;
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(d.width), px(d.height)),
        })),
        display_id: Some(DisplayId::new(u64::from(d.id))),
        titlebar: None,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Opaque,
        focus: focused,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        // Selection drags must not drop to 30 fps on the inactive displays or in Low
        // Power Mode; the overlay only draws on input (ADR-0051).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        if let Some(view) = kestrel_module_api::shell::native_view(window) {
            kestrel_platform::configure_overlay(
                view,
                d.id,
                (0., 0., d.width, d.height),
                OverlayLevel::Selection,
            );
        }
        cx.new(|cx| Overlay::new(d, image, img_px, focused, window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| {
            let state = cx.default_global::<Selecting>();
            state.opening = state.opening.saturating_sub(1);
            if state.active {
                state.windows.push(handle);
            } else {
                // Selection already ended (Esc on another display): close at once.
                let _ = handle.update(cx, |this, window, _| this.close(window));
            }
        }),
        Err(err) => {
            log::error!("opening capture overlay: {err:#}");
            cx.update(overlay_failed);
        }
    })
    .detach();
}

/// An overlay could not be shown; if none is left, end the selection.
fn overlay_failed(cx: &mut App) {
    let state = cx.default_global::<Selecting>();
    state.opening = state.opening.saturating_sub(1);
    if state.opening == 0 && state.windows.is_empty() && state.active {
        finish(None, cx);
    }
}

/// End the selection: close every overlay and route the chosen pixels (if any).
fn finish(choice: Option<(CapturedImage, Origin)>, cx: &mut App) {
    let state = cx.default_global::<Selecting>();
    state.active = false;
    let purpose = state.purpose.take().unwrap_or(Purpose::Capture);
    for handle in std::mem::take(&mut state.windows) {
        let _ = handle.update(cx, |this, window, _| this.close(window));
    }
    if let Some((img, origin)) = choice {
        crate::on_selected(img, origin, purpose, cx);
    }
}

pub struct Overlay {
    display: DisplayGeometry,
    image: Option<Arc<RenderImage>>,
    img_px: (u32, u32),
    drag: Option<((f32, f32), (f32, f32))>,
    mouse: Option<(f32, f32)>,
    focus: FocusHandle,
}

impl Overlay {
    fn new(
        display: DisplayGeometry,
        image: Arc<RenderImage>,
        img_px: (u32, u32),
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        if focused {
            window.focus(&focus, cx);
            dev_auto_select(cx);
        }
        Self {
            display,
            image: Some(image),
            img_px,
            drag: None,
            mouse: None,
            focus,
        }
    }

    fn close(&mut self, window: &mut Window) {
        if let Some(img) = self.image.take() {
            let _ = window.drop_image(img);
        }
        window.remove_window();
    }

    fn bounds(&self) -> (f32, f32) {
        (self.display.width, self.display.height)
    }

    fn selection(&self) -> Option<Rect> {
        self.drag
            .map(|(a, b)| Rect::from_drag(a, b, self.bounds()))
            .filter(|r| !r.is_click(tokens::MIN_DRAG))
    }

    /// Crop `sel` (display points; `None` = whole display) out of the frozen frame.
    fn choose(&mut self, sel: Option<Rect>, cx: &mut Context<Self>) {
        let full = Rect::new(0., 0., self.display.width, self.display.height);
        let sel = sel.unwrap_or(full);
        let (w, h) = self.img_px;
        let px = selection_to_pixels(sel, self.bounds(), w, h);
        let choice = self.image.as_ref().and_then(|img| {
            let bytes = img.as_bytes(0)?;
            if px.w == 0 || px.h == 0 {
                return None;
            }
            let scale = w as f32 / self.display.width.max(1.);
            let out = CapturedImage::new(px.w, px.h, scale, crop_bgra(bytes, w, px));
            Some((
                out,
                Origin {
                    display: self.display.id,
                    rect: sel,
                },
            ))
        });
        cx.defer(move |cx| finish(choice, cx));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => cx.defer(|cx| finish(None, cx)),
            "enter" => {
                let sel = self.selection();
                self.choose(sel, cx)
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.drag = Some((p, p));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let p = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.mouse = Some(p);
        if let Some((a, _)) = self.drag
            && ev.pressed_button == Some(MouseButton::Left)
        {
            self.drag = Some((a, p));
        }
        cx.notify();
    }

    fn on_up(&mut self, ev: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((a, _)) = self.drag else {
            return;
        };
        let p = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.drag = Some((a, p));
        // A click (no real drag) takes the whole display, like Shottr.
        let sel = self.selection();
        self.choose(sel, cx);
    }
}

/// QA hook (`KESTREL_CAPTURE_SELECT=x,y,w,h` in display points): show that selection,
/// then take it after a moment, so the pipeline can be exercised without synthetic input.
fn dev_auto_select(cx: &mut Context<Overlay>) {
    if !crate::DEV_HOOKS {
        return;
    }
    let Ok(spec) = std::env::var("KESTREL_CAPTURE_SELECT") else {
        return;
    };
    let v: Vec<f32> = spec
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    let [x, y, w, h] = v[..] else {
        return;
    };
    cx.spawn(async move |this, cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(1500))
            .await;
        let _ = this.update(cx, |this, cx| {
            this.drag = Some(((x, y), (x + w, y + h)));
            cx.notify();
        });
        cx.background_executor()
            .timer(std::time::Duration::from_millis(1500))
            .await;
        let _ = this.update(cx, |this, cx| {
            let sel = this.selection();
            this.choose(sel, cx);
        });
    })
    .detach();
}

impl Render for Overlay {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("capture-overlay");
        // Weak: element closures can outlive the view (GPUI keeps the last frame), and
        // must not keep a full-screen bitmap alive after close.
        let image = self.image.as_ref().map(Arc::downgrade);
        let sel = self.selection();
        let mouse = if self.drag.is_none() {
            self.mouse
        } else {
            None
        };
        let label = sel.map(|r| {
            let p = selection_to_pixels(r, self.bounds(), self.img_px.0, self.img_px.1);
            // Label sits one gap below the selection, or above it near the bottom edge.
            let gap = f32::from(space::SM);
            let label_h = f32::from(space::XL);
            let below = r.y + r.h + gap + label_h < self.display.height;
            let top = if below {
                r.y + r.h + gap
            } else {
                (r.y - gap - label_h).max(gap)
            };
            (size_label(p.w, p.h), r.x, top)
        });
        let scrim = tokens::scrim();
        let line = tokens::selection();
        div()
            .id("capture-overlay")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .cursor(CursorStyle::Crosshair)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if let Some(img) = image.and_then(|w| w.upgrade()) {
                            let _ = window.paint_image(bounds, bounds, 0.0.into(), img, 0, false);
                        }
                        let o = bounds.origin;
                        let (w, h) = (bounds.size.width, bounds.size.height);
                        let rect = |x: f32, y: f32, rw: f32, rh: f32| Bounds {
                            origin: point(o.x + px(x), o.y + px(y)),
                            size: size(px(rw.max(0.)), px(rh.max(0.))),
                        };
                        match sel {
                            Some(r) => {
                                let (fw, fh) = (f32::from(w), f32::from(h));
                                // Dim everything outside the selection.
                                window.paint_quad(fill(rect(0., 0., fw, r.y), scrim));
                                window.paint_quad(fill(
                                    rect(0., r.y + r.h, fw, fh - r.y - r.h),
                                    scrim,
                                ));
                                window.paint_quad(fill(rect(0., r.y, r.x, r.h), scrim));
                                window.paint_quad(fill(
                                    rect(r.x + r.w, r.y, fw - r.x - r.w, r.h),
                                    scrim,
                                ));
                                window.paint_quad(gpui::outline(
                                    rect(r.x, r.y, r.w, r.h),
                                    line,
                                    gpui::BorderStyle::Solid,
                                ));
                            }
                            None => {
                                window.paint_quad(fill(bounds, scrim));
                                if let Some((mx, my)) = mouse {
                                    let t = f32::from(HAIRLINE);
                                    window.paint_quad(fill(
                                        rect(0., my, f32::from(w), t),
                                        line.opacity(0.6),
                                    ));
                                    window.paint_quad(fill(
                                        rect(mx, 0., t, f32::from(h)),
                                        line.opacity(0.6),
                                    ));
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
            .children(label.map(|(text, x, y)| {
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .px(space::SM)
                    .py(space::XS)
                    .rounded(radius::SM)
                    .bg(tokens::label_bg())
                    .text_color(line)
                    .t_mono_sm()
                    .child(text)
            }))
    }
}
