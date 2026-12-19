//! Pinned screenshot: a borderless always-on-top card showing the image where it was
//! captured. Drag to move, Esc or double-click to close (frees the image).

use crate::Origin;
use crate::overlay::render_image;
use gpui::{
    App, AppContext, Bounds, Context, DisplayId, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, RenderImage, Styled, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div, point, px,
    size,
};
use kestrel_platform::OverlayLevel;
use kestrel_platform::capture::CapturedImage;
use kestrel_ui::Theme;
use kestrel_ui::theme::HAIRLINE;
use std::sync::Arc;

/// Largest share of the display a pin may cover.
const MAX_SHARE: f32 = 0.8;

pub fn open(img: CapturedImage, origin: Option<Origin>, cx: &mut App) {
    let displays = kestrel_platform::displays();
    let display_id = origin
        .map(|o| o.display)
        .or_else(kestrel_platform::capture::display_under_cursor);
    let Some(d) = displays
        .iter()
        .find(|d| Some(d.id) == display_id)
        .or(displays.first())
        .copied()
    else {
        return;
    };
    let scale = img.scale.max(1.);
    let (mut w, mut h) = (img.width as f32 / scale, img.height as f32 / scale);
    let k = (d.width * MAX_SHARE / w)
        .min(d.height * MAX_SHARE / h)
        .min(1.);
    w *= k;
    h *= k;
    // Same place as the capture when it fits, else centred.
    let (x, y) = match origin {
        Some(o) if o.display == d.id && k >= 1. => (o.rect.x, o.rect.y),
        _ => ((d.width - w) / 2., (d.height - h) / 2.),
    };
    let Some(image) = render_image(img) else {
        return;
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        })),
        display_id: Some(DisplayId::new(u64::from(d.id))),
        titlebar: None,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Opaque,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        // Draws only on input; never throttle a drag to 30 fps (ADR-0051).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        if let Some(view) = kestrel_module_api::shell::native_view(window) {
            kestrel_platform::configure_overlay(view, d.id, (x, y, w, h), OverlayLevel::Floating);
        }
        cx.new(|cx| Pin::new(image, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(err) = opening.await {
            log::error!("opening pin: {err:#}");
        }
        cx.update(|cx| cx.activate(true));
    })
    .detach();
}

pub struct Pin {
    image: Option<Arc<RenderImage>>,
    focus: FocusHandle,
}

impl Pin {
    fn new(image: Arc<RenderImage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            image: Some(image),
            focus,
        }
    }

    fn close(&mut self, window: &mut Window, _cx: &mut App) {
        if let Some(img) = self.image.take() {
            let _ = window.drop_image(img);
        }
        window.remove_window();
    }
}

impl Render for Pin {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        // Weak: element closures can outlive the view (GPUI keeps the last frame), and
        // must not keep a full-screen bitmap alive after close.
        let image = self.image.as_ref().map(Arc::downgrade);
        div()
            .id("capture-pin")
            .track_focus(&self.focus)
            .key_context(kestrel_ui::actions::CONTEXT)
            .on_action(
                cx.listener(|this, _: &kestrel_ui::actions::CloseWindow, window, cx| {
                    this.close(window, cx)
                }),
            )
            .size_full()
            .border(HAIRLINE)
            .border_color(t.colors.outline_variant)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count >= 2 {
                        this.close(window, cx);
                    } else {
                        window.start_window_move();
                    }
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if let Some(img) = image.and_then(|w| w.upgrade()) {
                            let _ = window.paint_image(bounds, bounds, 0.0.into(), img, 0, false);
                        }
                    },
                )
                .size_full(),
            )
    }
}
