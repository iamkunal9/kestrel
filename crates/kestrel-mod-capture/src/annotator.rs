//! Annotator window (design: `KestrelShotAnnotator`): toolbar with Arrow / Box / Redact /
//! Crop / OCR, the image canvas, and a status bar. ⌘Z / ⇧⌘Z undo/redo, ⌘C copy, ⌘S save,
//! Esc / ⌘W close. Created per capture and destroyed on close, which frees the image and
//! its GPU texture.

use crate::annotate::{Doc, Op, Tool, stroke_px};
use crate::geometry::{Rect, bytes_label, fit, size_label};
use crate::overlay::render_image;
use crate::{Origin, Saved, ocr, persist, settings};
use gpui::{
    App, AppContext, Bounds, Context, CursorStyle, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    PathBuilder, Pixels, Point, Render, RenderImage, SharedString, StatefulInteractiveElement,
    Styled, Task, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions, canvas, div,
    point, prelude::FluentBuilder, px, size,
};
use kestrel_platform::capture::{CapturedImage, PixelRect, Rgba};
use kestrel_ui::components::{Tone, badge, icon};
use kestrel_ui::theme::{HAIRLINE, capture as tokens, radius, space};
use kestrel_ui::{Theme, Typography};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

const TOOLBAR_H: f32 = 44.;
const STATUS_H: f32 = 28.;
/// Room for the traffic lights at the left of the toolbar.
const TRAFFIC_W: f32 = 72.;
const MIN_W: f32 = 880.;
const MIN_H: f32 = 360.;
const MAX_SHARE: f32 = 0.85;

fn ink() -> Rgba {
    let c = tokens::ink().to_rgb();
    [c.r, c.g, c.b, c.a]
}

/// Open an annotator for `img`. `saved` = the shot already on disk (reopened from the
/// feed); fresh captures get PII auto-blur (if enabled) and are saved/copied right away.
pub fn open(img: CapturedImage, _origin: Option<Origin>, saved: Option<Saved>, cx: &mut App) {
    kestrel_module_api::shell::close_popover(cx);
    let displays = kestrel_platform::displays();
    let cursor = kestrel_platform::capture::display_under_cursor();
    let d = displays
        .iter()
        .find(|d| Some(d.id) == cursor)
        .or(displays.first())
        .copied();
    let (dw, dh) = d.map_or((1440., 900.), |d| (d.width, d.height));
    let scale = img.scale.max(1.);
    let pad = f32::from(space::LG) * 2.;
    let w = (img.width as f32 / scale + pad).clamp(MIN_W, dw * MAX_SHARE);
    let h = (img.height as f32 / scale + pad + TOOLBAR_H + STATUS_H).clamp(MIN_H, dh * MAX_SHARE);
    let bounds = Bounds {
        origin: point(px((dw - w) / 2.), px((dh - h) / 2.)),
        size: size(px(w), px(h)),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: d.map(|d| gpui::DisplayId::new(u64::from(d.id))),
        titlebar: Some(TitlebarOptions {
            title: Some("Capture Annotator".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(15.))),
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: true,
        // Drawing must not drop to 30 fps in Low Power Mode or while another app is
        // frontmost; the annotator only draws on input (ADR-0051).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        ..Default::default()
    };
    let fresh = saved.is_none();
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| Annotator::new(img, saved, fresh, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(err) = opening.await {
            log::error!("opening annotator: {err:#}");
        }
        cx.update(|cx| cx.activate(true));
    })
    .detach();
}

/// Canvas bounds and points-per-image-pixel, written during paint, read by input.
type CanvasGeometry = Rc<Cell<Option<(Bounds<Pixels>, f32)>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pii {
    Off,
    Scanning,
    Done,
}

pub struct Annotator {
    focus: FocusHandle,
    doc: Doc,
    tool: Tool,
    image: Option<Arc<RenderImage>>,
    render_key: Vec<PixelRect>,
    /// Ops in effect for painting, rebuilt only when the doc's generation changes
    /// (renders run on every mouse move while dragging).
    ops: Rc<[Op]>,
    ops_gen: Option<u64>,
    /// Drag in image pixels.
    drag: Option<((f32, f32), (f32, f32))>,
    /// Canvas bounds and points-per-pixel from the last paint.
    canvas: CanvasGeometry,
    saved: Option<Saved>,
    pii: Pii,
    status: Option<SharedString>,
    busy: bool,
    _tasks: Vec<Task<()>>,
}

impl Annotator {
    fn new(
        img: CapturedImage,
        saved: Option<Saved>,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();
        let doc = Doc::new(img);
        let image = Some(doc.base.render_image());
        let mut this = Self {
            focus,
            doc,
            tool: Tool::Arrow,
            image,
            render_key: Vec::new(),
            ops: Rc::from([]),
            ops_gen: None,
            drag: None,
            canvas: Rc::new(Cell::new(None)),
            saved,
            pii: Pii::Off,
            status: None,
            busy: false,
            _tasks: Vec::new(),
        };
        // QA hook: sample annotations, since synthetic mouse input needs Accessibility.
        if crate::DEV_HOOKS && std::env::var_os("KESTREL_CAPTURE_DEMO").is_some() {
            let (w, h) = (this.doc.base.width as f32, this.doc.base.height as f32);
            this.doc
                .push(Op::Box(Rect::new(w * 0.05, h * 0.1, w * 0.5, h * 0.25)));
            this.doc.push(Op::Arrow {
                from: (w * 0.75, h * 0.6),
                to: (w * 0.56, h * 0.3),
            });
        }
        // QA hook: close by itself after N seconds (footprint-after-close measurements).
        if let Some(secs) = std::env::var("KESTREL_CAPTURE_AUTOCLOSE")
            .ok()
            .filter(|_| crate::DEV_HOOKS)
            .and_then(|v| v.parse::<u64>().ok())
        {
            let t = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(secs))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| this.close(window, cx));
            });
            this._tasks.push(t);
        }
        if fresh {
            let s = settings::get(cx);
            if s.auto_blur {
                this.scan_pii(window, cx);
            } else {
                this.save(s.auto_copy, cx);
            }
        }
        this
    }

    // ------------------------------------------------------------ actions

    /// Helper-process OCR with PII detection; matches become undoable redactions.
    fn scan_pii(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.pii = Pii::Scanning;
        let img = self.doc.base.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ocr::recognize(&img.to_image(), true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pii = Pii::Done;
                match result {
                    Ok(r) => {
                        for p in r.pii_pixels(this.doc.base.width, this.doc.base.height) {
                            this.doc.push(Op::Redact {
                                rect: Rect::from_pixels(p),
                                auto: true,
                            });
                        }
                    }
                    Err(e) => log::warn!("auto-blur: {e}"),
                }
                let copy = settings::get(cx).auto_copy;
                this.save(copy, cx);
                cx.notify();
            });
        });
        self._tasks.push(task);
    }

    /// Export, write to the shot's file (creating it the first time), optionally copy.
    fn save(&mut self, copy: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let doc = self.doc.clone();
        let annotated = self.doc.is_annotated();
        let prev = self.saved.clone();
        let task = cx.spawn(async move |this, cx| {
            let exported = cx
                .background_executor()
                .spawn(async move { doc.export(ink()) })
                .await;
            let result = match exported {
                Ok(img) => {
                    let t = cx.update(|cx| persist(img, annotated, prev, copy, cx));
                    t.await
                }
                Err(e) => Err(e.0),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(saved) => {
                        let name = saved
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        this.status = Some(
                            if copy {
                                format!("Copied · saved {name}")
                            } else {
                                format!("Saved {name}")
                            }
                            .into(),
                        );
                        this.saved = Some(saved);
                    }
                    Err(e) => this.status = Some(format!("Save failed: {e}").into()),
                }
                cx.notify();
            });
        });
        self._tasks.push(task);
    }

    fn pin(&mut self, cx: &mut Context<Self>) {
        match self.doc.export(ink()) {
            Ok(img) => crate::pin::open(img, None, cx),
            Err(e) => self.status = Some(format!("Pin failed: {e}").into()),
        }
    }

    fn ocr(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = Some("Recognizing text…".into());
        let img = self.doc.rendered();
        let view = self.doc.view();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let img = img.crop(view).ok_or("empty image")?;
                    ocr::recognize(&img, false)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.status = Some(match &result {
                    Ok(r) if !r.is_empty() => format!(
                        "Copied {} lines of text ({} OCR)",
                        r.lines.len() + r.codes.len(),
                        r.level
                    )
                    .into(),
                    Ok(_) => "No text found".into(),
                    Err(e) => format!("OCR failed: {e}").into(),
                });
                cx.notify();
                cx.defer(move |cx| crate::show_ocr_result(result, cx));
            });
        });
        self._tasks.push(task);
    }

    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        let changed = if redo {
            self.doc.redo().is_some()
        } else {
            self.doc.undo().is_some()
        };
        if changed {
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, _cx: &mut App) {
        if let Some(img) = self.image.take() {
            let _ = window.drop_image(img);
        }
        // Free the pixels now rather than whenever GPUI releases the view.
        self.doc = Doc::new(CapturedImage::new(0, 0, 1., Vec::new()));
        self.render_key.clear();
        self.ops = Rc::from([]);
        self.ops_gen = None;
        window.remove_window();
    }

    /// Re-render the bitmap only when the set of redactions changed.
    fn sync_image(&mut self, window: &mut Window) {
        let generation = Some(self.doc.generation());
        if self.ops_gen == generation && self.image.is_some() {
            return;
        }
        self.ops = self.doc.ops().into();
        self.ops_gen = generation;
        let key = self.doc.redaction_key();
        if self.doc.base.width == 0 || (key == self.render_key && self.image.is_some()) {
            return;
        }
        if let Some(old) = self.image.take() {
            let _ = window.drop_image(old);
        }
        // No redactions: draw the base buffer itself instead of a copy of it.
        self.image = if key.is_empty() {
            Some(self.doc.base.render_image())
        } else {
            render_image(self.doc.rendered())
        };
        self.render_key = key;
    }

    // ------------------------------------------------------------ input

    fn to_image(&self, p: Point<Pixels>) -> Option<(f32, f32)> {
        let (b, k) = self.canvas.get()?;
        let v = self.doc.view();
        let x = f32::from(p.x - b.origin.x) / k + v.x as f32;
        let y = f32::from(p.y - b.origin.y) / k + v.y as f32;
        Some((
            x.clamp(0., self.doc.base.width as f32),
            y.clamp(0., self.doc.base.height as f32),
        ))
    }

    fn on_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if let Some(p) = self.to_image(ev.position) {
            self.drag = Some((p, p));
            cx.notify();
        }
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let (Some((a, _)), Some(p)) = (self.drag, self.to_image(ev.position)) {
            self.drag = Some((a, p));
            cx.notify();
        }
    }

    fn on_up(&mut self, ev: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((a, b)) = self.drag.take() else {
            return;
        };
        let b = self.to_image(ev.position).unwrap_or(b);
        let min = tokens::MIN_DRAG * self.doc.base.scale.max(1.);
        let img = (self.doc.base.width, self.doc.base.height);
        if let Some(op) = Op::from_drag(self.tool, a, b, img, min) {
            self.doc.push(op);
            self.status = None;
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        match (k.key.as_str(), m.platform, m.shift) {
            ("z", true, shift) => self.undo(shift, cx),
            ("c", true, _) => {
                let copy = true;
                self.save(copy, cx)
            }
            ("s", true, _) => self.save(false, cx),
            ("w", true, _) | ("escape", false, _) => return self.close(window, cx),
            (key, false, _) if !m.control && !m.alt => {
                match Tool::ALL.into_iter().find(|t| t.key() == key) {
                    Some(t) => self.tool = t,
                    None if key == "p" => self.pin(cx),
                    None if key == "o" => self.ocr(cx),
                    None => return,
                }
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // ------------------------------------------------------------ view

    fn status_text(&self) -> SharedString {
        if let Some(s) = &self.status {
            return s.clone();
        }
        let tool = format!("{} tool active", self.tool.label());
        match self.pii {
            Pii::Scanning => format!("{tool} · Scanning for keys and emails…").into(),
            Pii::Done if self.doc.auto_redactions() > 0 => {
                format!("{tool} · PII auto-blur applied").into()
            }
            _ => tool.into(),
        }
    }
}

fn tool_button(
    t: &Theme,
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    let (bg, fg) = if active {
        (c.accent, c.on_accent)
    } else {
        (c.surface_container, c.on_surface)
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(space::XS)
        .px(space::SM)
        .py(px(3.))
        .rounded(radius::SM)
        .border(HAIRLINE)
        .border_color(if active { c.accent } else { c.outline_variant })
        .bg(bg)
        .text_color(fg)
        .t_label_lg()
        .cursor_pointer()
        .when(!active, |d| d.hover(|s| s.bg(c.surface_container_high)))
        .child(icon(icon_name, 14., fg))
        .child(label)
}

impl Render for Annotator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("annotator");
        self.sync_image(window);
        let t = Theme::get(cx);
        let c = t.colors;

        // Fit the visible region into the space between the bars.
        let view = self.doc.view();
        let scale = self.doc.base.scale.max(1.);
        let vp = window.viewport_size();
        let pad = f32::from(space::LG);
        let avail = (
            f32::from(vp.width) - pad * 2.,
            f32::from(vp.height) - TOOLBAR_H - STATUS_H - pad * 2.,
        );
        let zoom = fit((view.w as f32 / scale, view.h as f32 / scale), avail);
        let k = zoom / scale;
        let (cw, ch) = (view.w as f32 * k, view.h as f32 * k);

        let full = (self.doc.base.width as f32, self.doc.base.height as f32);
        // Weak: element closures can outlive the view (GPUI keeps the last frame), and
        // must not keep a full-screen bitmap alive after close.
        let image = self.image.as_ref().map(Arc::downgrade);
        let ops = self.ops.clone();
        let preview = self.drag.and_then(|(a, b)| {
            Op::from_drag(
                self.tool,
                a,
                b,
                (self.doc.base.width, self.doc.base.height),
                1.,
            )
        });
        let stroke = stroke_px(scale);
        let cell = self.canvas.clone();
        let ink = tokens::ink();
        let outline = tokens::selection();
        let scrim = tokens::scrim();

        let canvas_el = canvas(
            move |bounds, _, _| {
                cell.set(Some((bounds, k)));
            },
            move |bounds, _, window, _| {
                let o = bounds.origin;
                let (vx, vy) = (view.x as f32, view.y as f32);
                let at = |p: (f32, f32)| -> Point<Pixels> {
                    point(o.x + px((p.0 - vx) * k), o.y + px((p.1 - vy) * k))
                };
                let image_bounds = Bounds {
                    origin: at((0., 0.)),
                    size: size(px(full.0 * k), px(full.1 * k)),
                };
                if let Some(img) = image.and_then(|w| w.upgrade()) {
                    let _ = window.paint_image(bounds, image_bounds, 0.0.into(), img, 0, false);
                }
                let w = px(stroke * k);
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let draw = |window: &mut Window, op: &Op, live: bool| match op {
                        Op::Arrow { from, to } => {
                            let (shaft, head) = crate::geometry::arrow(*from, *to, stroke);
                            let mut p = PathBuilder::stroke(w);
                            p.move_to(at(*from));
                            p.line_to(at(shaft));
                            if let Ok(path) = p.build() {
                                window.paint_path(path, ink);
                            }
                            let mut h = PathBuilder::fill();
                            h.add_polygon(&head.map(at), true);
                            if let Ok(path) = h.build() {
                                window.paint_path(path, ink);
                            }
                        }
                        Op::Box(r) => {
                            let mut p = PathBuilder::stroke(w);
                            p.add_polygon(&corners(*r).map(at), true);
                            if let Ok(path) = p.build() {
                                window.paint_path(path, ink);
                            }
                        }
                        Op::Redact { rect, .. } if live => {
                            window.paint_quad(gpui::outline(
                                rect_bounds(*rect, &at),
                                ink,
                                gpui::BorderStyle::Dashed,
                            ));
                        }
                        Op::Crop(r) if live => {
                            let b = rect_bounds(*r, &at);
                            window.paint_quad(gpui::fill(bounds, scrim));
                            window.paint_quad(gpui::outline(b, outline, gpui::BorderStyle::Dashed));
                        }
                        _ => {}
                    };
                    for op in ops.iter() {
                        draw(window, op, false);
                    }
                    if let Some(op) = &preview {
                        draw(window, op, true);
                    }
                });
            },
        )
        .size(px(cw))
        .h(px(ch));

        let size_text = {
            let mut s = size_label(view.w, view.h);
            if let Some(saved) = &self.saved {
                s.push_str(" · ");
                s.push_str(&bytes_label(saved.bytes));
            }
            s
        };
        let auto = self.doc.auto_redactions();

        let toolbar = div()
            .h(px(TOOLBAR_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(space::XS)
            .pl(px(TRAFFIC_W))
            .pr(space::MD)
            .bg(c.surface_container_low)
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .w(HAIRLINE)
                    .h(space::LG)
                    .bg(c.outline_variant)
                    .mr(space::XS),
            )
            .children(Tool::ALL.into_iter().map(|tool| {
                let id = match tool {
                    Tool::Arrow => "tool-arrow",
                    Tool::Box => "tool-box",
                    Tool::Redact => "tool-redact",
                    Tool::Crop => "tool-crop",
                };
                tool_button(&t, id, tool.icon(), tool.label(), self.tool == tool).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.tool = tool;
                        this.status = None;
                        cx.notify();
                    }),
                )
            }))
            .child(
                tool_button(&t, "tool-ocr", "scan-text", "OCR", false)
                    .on_click(cx.listener(|this, _, _, cx| this.ocr(cx))),
            )
            // Empty toolbar space drags the window (the title bar is transparent).
            .child(
                div()
                    .id("annotator-drag")
                    .flex_1()
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .when(auto > 0, |d| {
                d.child(badge(&t, "Auto-Redacted", Tone::Neutral))
            })
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .px(space::XS)
                    .child(size_text),
            )
            .child(
                tool_button(&t, "annotator-pin", "pin", "Pin", false)
                    .on_click(cx.listener(|this, _, _, cx| this.pin(cx))),
            )
            .child(
                tool_button(&t, "annotator-copy", "copy", "Copy ⌘C", true)
                    .on_click(cx.listener(|this, _, _, cx| this.save(true, cx))),
            );

        let status = div()
            .h(px(STATUS_H))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(space::MD)
            .bg(c.surface_container_low)
            .border_t(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .t_body_sm()
                    .text_color(c.on_surface_variant)
                    .truncate()
                    .child(self.status_text()),
            )
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .flex_none()
                    .child("Undo ⌘Z · Save ⌘S · OCR ⌃⌥⌘O"),
            );

        div()
            .id("annotator")
            .track_focus(&self.focus)
            // ⌘W (as Esc) and ⌘Q/⌘, from the app's window bindings.
            .key_context(kestrel_ui::actions::CONTEXT)
            .on_action(
                cx.listener(|this, _: &kestrel_ui::actions::CloseWindow, window, cx| {
                    this.close(window, cx)
                }),
            )
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .text_color(c.on_surface)
            .child(toolbar)
            .child(
                div()
                    .id("annotator-stage")
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(c.surface_container_lowest)
                    .child(
                        div()
                            .id("annotator-canvas")
                            .flex_none()
                            .border(HAIRLINE)
                            .border_color(c.outline_variant)
                            .cursor(CursorStyle::Crosshair)
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
                            .on_mouse_move(cx.listener(Self::on_move))
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
                            .child(canvas_el),
                    ),
            )
            .child(status)
    }
}

fn corners(r: Rect) -> [(f32, f32); 4] {
    [
        (r.x, r.y),
        (r.x + r.w, r.y),
        (r.x + r.w, r.y + r.h),
        (r.x, r.y + r.h),
    ]
}

fn rect_bounds(r: Rect, at: &impl Fn((f32, f32)) -> Point<Pixels>) -> Bounds<Pixels> {
    let a = at((r.x, r.y));
    let b = at((r.x + r.w, r.y + r.h));
    Bounds {
        origin: a,
        size: size(b.x - a.x, b.y - a.y),
    }
}
