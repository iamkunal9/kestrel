//! Small non-activating result card under the menu bar ("Copied 12 lines", errors).
//! Closes itself after a few seconds or on click; one at a time.

use gpui::{
    App, AppContext, Bounds, Context, DisplayId, Global, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point,
    px, size,
};
use kestrel_ui::components::{icon_tile, panel};
use kestrel_ui::theme::{chrome, radius, space};
use kestrel_ui::{Theme, Typography};
use std::time::Duration;

const WIDTH: f32 = 380.;
const MAX_BODY_LINES: usize = 6;

#[derive(Default)]
struct ToastState(Option<WindowHandle<Toast>>);
impl Global for ToastState {}

pub fn show(
    icon_name: &'static str,
    title: impl Into<SharedString>,
    body: impl Into<String>,
    secs: u64,
    cx: &mut App,
) {
    if let Some(old) = cx.default_global::<ToastState>().0.take() {
        let _ = old.update(cx, |_, window, _| window.remove_window());
    }
    let displays = kestrel_platform::displays();
    let id = kestrel_platform::capture::display_under_cursor();
    let Some(d) = displays
        .iter()
        .find(|d| Some(d.id) == id)
        .or(displays.first())
        .copied()
    else {
        return;
    };
    let body: String = body.into();
    let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    let more = lines.len().saturating_sub(MAX_BODY_LINES);
    let mut shown = lines[..lines.len().min(MAX_BODY_LINES)].join("\n");
    if more > 0 {
        shown.push_str(&format!("\n… {more} more"));
    }
    let n = shown.lines().count() as f32;
    // Padding + title row + one mono line (14 px, DESIGN.md mono-sm) per body line.
    let height =
        f32::from(space::MD) * 2. + 20. + 17. * n + if n > 0. { f32::from(space::XS) } else { 0. };
    let title = title.into();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(
                px((d.width - WIDTH) / 2.),
                px(d.menu_bar_height + f32::from(space::SM)),
            ),
            size: size(px(WIDTH), px(height)),
        })),
        display_id: Some(DisplayId::new(u64::from(d.id))),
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
        kestrel_module_api::shell::glass_panel(window, radius::PANEL, Theme::get(cx).is_dark);
        cx.new(|cx| {
            let timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
                let _ = this.update(cx, |_, cx| {
                    cx.defer(|cx| {
                        if let Some(h) = cx.default_global::<ToastState>().0.take() {
                            let _ = h.update(cx, |_, window, _| window.remove_window());
                        }
                    })
                });
            });
            Toast {
                icon: icon_name,
                title,
                body: shown.into(),
                _timer: timer,
            }
        })
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| cx.default_global::<ToastState>().0 = Some(handle)),
        Err(err) => log::error!("opening toast: {err:#}"),
    })
    .detach();
}

pub struct Toast {
    icon: &'static str,
    title: SharedString,
    body: SharedString,
    _timer: Task<()>,
}

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let c = t.colors;
        panel(&t)
            .id("capture-toast")
            .flex_row()
            .gap(px(10.))
            .p(space::MD)
            .cursor_pointer()
            .on_click(|_, window, _| window.remove_window())
            .child(icon_tile(&t, self.icon, chrome::TILE_MD))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .t_label_lg()
                            .text_color(c.on_surface)
                            .truncate()
                            .child(self.title.clone()),
                    )
                    .children(self.body.lines().map(|line| {
                        div()
                            .t_body_sm()
                            .text_color(c.on_surface_variant)
                            .truncate()
                            .child(line.to_owned())
                    })),
            )
    }
}
