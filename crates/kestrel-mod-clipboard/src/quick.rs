//! ⌘⇧V quick-paste panel (design: `KestrelClipboardPopover`): search, filter chips,
//! list + preview, keyboard-first. Created on open, destroyed on close (ADR-0012).
//!
//! Render cost does not grow with history (ADR-0048): the list is a virtualised
//! `uniform_list` (only visible rows are built), rows are shared `Arc<Clip>`s memoised per
//! (history generation, query, filter), and the preview text is built once per clip.

use crate::{
    Clip, ClipId, Filter, Kind, TryGlobalMut, at, clip_settings, delete, icon_for, image_loader,
    kind_label, overview, paste, search, shortcut_label, size_label, title, toggle_pin,
};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement, Render, RenderImage,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    UniformListScrollHandle, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, div, img, prelude::FluentBuilder, px, size, uniform_list,
};
use kestrel_core::format::{clock_12h, relative_age};
use kestrel_module_api::permissions::{granted, refresh_permissions};
use kestrel_module_api::shell;
use kestrel_platform::Permission;
use kestrel_ui::components::{ButtonKind, Tone, badge, button, icon, keycap, muted};
use kestrel_ui::line_edit::{Edit, LineEdit, selection_color};
use kestrel_ui::theme::{HAIRLINE, radius, space};
use kestrel_ui::{Theme, Typography};
use std::sync::Arc;
use std::time::SystemTime;

const WIDTH: f32 = 760.;
const HEIGHT: f32 = 484.;
const LIST_WIDTH: f32 = 300.;
/// Rows rendered at most (search narrows further).
const MAX_ROWS: usize = 100;
/// Characters of text shown in the preview pane.
const PREVIEW_CHARS: usize = 4000;
const INSTANT_KEYS: usize = 5;
/// Longest side, in pixels, of the decoded image preview (the pane is ~460×400 pt).
const PREVIEW_MAX_PX: u32 = 1024;

#[derive(Default)]
struct QuickState(Option<WindowHandle<QuickPaste>>);
impl Global for QuickState {}

/// Hotkey: open, or close if already open.
pub fn toggle(cx: &mut App) {
    if is_open(cx) {
        close(cx);
    } else {
        open(cx);
    }
}

fn is_open(cx: &mut App) -> bool {
    let Some(handle) = cx.default_global::<QuickState>().0 else {
        return false;
    };
    handle.update(cx, |_, _, _| ()).is_ok()
}

pub fn close(cx: &mut App) {
    if let Some(handle) = cx.try_global_mut::<QuickState>().and_then(|s| s.0.take()) {
        let _ = handle.update(cx, |this, window, _| {
            this.release_preview(window);
            window.remove_window()
        });
    }
}

pub fn open(cx: &mut App) {
    if is_open(cx) {
        return;
    }
    shell::remember_frontmost(cx);
    shell::close_popover(cx);
    // The watcher may be stopped (screen was locked); check for a copy right away.
    crate::ensure_watcher(cx);
    crate::poll_once(cx);
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        // No 30 fps cap while inactive or in Low Power Mode (ADR-0049).
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        cx.new(|cx| QuickPaste::new(window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| {
            cx.default_global::<QuickState>().0 = Some(handle);
            cx.activate(true);
        }),
        Err(err) => log::error!("opening quick paste: {err:#}"),
    })
    .detach();
}

pub struct QuickPaste {
    focus: FocusHandle,
    /// The search field (text, cursor, selection).
    query: LineEdit,
    filter: Filter,
    selected: usize,
    scroll: UniformListScrollHandle,
    preview: Preview,
    rows: Rows,
    /// Text pane content for the selected clip, built once per clip.
    preview_text: Option<PreviewText>,
}

/// The filtered, searched rows and the key they were computed for.
#[derive(Default)]
struct Rows {
    /// (history generation, query, filter).
    key: Option<(u64, String, Filter)>,
    clips: Vec<Arc<Clip>>,
}

/// A clip's text and meta line never change after it is recorded (pinning and bumping
/// only touch `pinned` / `last_used`), so the clip id is the cache key.
struct PreviewText {
    id: ClipId,
    meta: SharedString,
    kind: &'static str,
    body: SharedString,
}

/// The selected image clip's preview: a downscaled BGRA thumbnail decoded off the main
/// thread and drawn as a `RenderImage`, so it never enters GPUI's asset cache (which is
/// never evicted) and its texture is dropped when replaced or closed.
enum Preview {
    None,
    Loading(ClipId, #[allow(dead_code)] Task<()>),
    Ready(ClipId, Arc<RenderImage>),
    Missing(ClipId),
}

impl Preview {
    fn id(&self) -> Option<ClipId> {
        match self {
            Preview::None => None,
            Preview::Loading(id, _) | Preview::Ready(id, _) | Preview::Missing(id) => Some(*id),
        }
    }
}

impl QuickPaste {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                if let Some(s) = cx.try_global_mut::<QuickState>() {
                    s.0 = None;
                }
                this.release_preview(window);
                window.remove_window();
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();
        // The auto-paste hint reads the cached Accessibility state; re-check it now.
        refresh_permissions(cx);
        Self {
            focus,
            query: LineEdit::default(),
            filter: Filter::All,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            preview: Preview::None,
            rows: Rows::default(),
            preview_text: None,
        }
    }

    /// Drop the preview and its GPU texture.
    fn release_preview(&mut self, window: &mut Window) {
        if let Preview::Ready(_, image) = std::mem::replace(&mut self.preview, Preview::None) {
            let _ = window.drop_image(image);
        }
    }

    /// Show `id`'s image: replace (and free) the previous preview, decode off-thread.
    fn load_preview(&mut self, id: ClipId, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.id() == Some(id) {
            return;
        }
        self.release_preview(window);
        let Some(load) = image_loader(id, cx) else {
            self.preview = Preview::Missing(id);
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    let png = load()?;
                    let (w, h, bgra) =
                        kestrel_platform::clipboard::thumbnail(&png, PREVIEW_MAX_PX)?;
                    let buf = image::RgbaImage::from_raw(w, h, bgra)?;
                    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if matches!(this.preview, Preview::Loading(i, _) if i == id) {
                    this.preview = match image {
                        Some(img) => Preview::Ready(id, img),
                        None => Preview::Missing(id),
                    };
                    cx.notify();
                }
            });
        });
        self.preview = Preview::Loading(id, task);
    }

    /// Recompute the rows only when the history, query or filter changed.
    fn refresh_rows(&mut self, cx: &App) {
        let generation = crate::generation(cx);
        let fresh = self.rows.key.as_ref().is_some_and(|(g, q, f)| {
            *g == generation && q == self.query.text() && *f == self.filter
        });
        if !fresh {
            let q = self.query.text().to_owned();
            self.rows.clips = search(self.filter, &q, MAX_ROWS, cx);
            self.rows.key = Some((generation, q, self.filter));
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = cx.try_global_mut::<QuickState>() {
            s.0 = None;
        }
        self.release_preview(window);
        window.remove_window();
    }

    fn paste_row(
        &mut self,
        index: usize,
        plain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_rows(cx);
        let Some(id) = self.rows.clips.get(index).map(|c| c.id) else {
            return;
        };
        self.dismiss(window, cx);
        paste(id, plain.then_some(true), cx);
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        self.refresh_rows(cx);
        let count = self.rows.clips.len();
        let current = self.rows.clips.get(self.selected).map(|c| c.id);
        match k.key.as_str() {
            "escape" if !self.query.is_empty() => {
                self.query.clear();
                self.selected = 0;
            }
            "escape" => return self.dismiss(window, cx),
            "up" => self.select(self.selected.saturating_sub(1)),
            "down" => self.select((self.selected + 1).min(count.saturating_sub(1))),
            "enter" => return self.paste_row(self.selected, m.shift, window, cx),
            "tab" => {
                let i = Filter::ALL
                    .iter()
                    .position(|f| *f == self.filter)
                    .unwrap_or(0);
                let n = Filter::ALL.len();
                self.filter = Filter::ALL[if m.shift {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                }];
                self.selected = 0;
            }
            "p" if m.platform => {
                if let Some(id) = current {
                    toggle_pin(id, cx);
                }
            }
            // ⌘⌫ deletes the highlighted clip, unless search text is selected (⌘A ⌘⌫
            // must clear the search, not delete a clip).
            "backspace" if m.platform && self.query.selection().is_none() => {
                if let Some(id) = current {
                    delete(id, cx);
                    self.selected = self.selected.min(count.saturating_sub(2));
                }
            }
            key if m.platform && key.len() == 1 && key.parse::<usize>().is_ok() => {
                match key.parse::<usize>() {
                    Ok(n @ 1..=INSTANT_KEYS) => {
                        return self.paste_row(n - 1, m.shift, window, cx);
                    }
                    _ => return,
                }
            }
            // Editing keys go to the field; other ⌘ keys reach window_keys.
            key => match self.query.handle(key, k.key_char.as_deref(), m.into(), || {
                cx.read_from_clipboard().and_then(|c| c.text())
            }) {
                Edit::Unhandled => return,
                Edit::Copy(t) => cx.write_to_clipboard(ClipboardItem::new_string(t)),
                Edit::Cut(t) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                    self.selected = 0;
                }
                Edit::Changed => self.selected = 0,
                Edit::Moved => {}
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn header(
        &self,
        t: &Theme,
        total: usize,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let focused = self.focus.is_focused(window);
        let empty = self.query.is_empty();
        div()
            .flex()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .size(px(28.))
                    .flex_none()
                    .rounded(radius::DEFAULT)
                    .bg(c.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("kestrel", 16., c.on_accent)),
            )
            .child(icon("search", 16., c.on_surface_variant))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .t_body_md()
                    .when(!empty || focused, |d| {
                        d.text_color(c.on_surface).child(self.query.view(
                            focused,
                            selection_color(c.accent),
                            div().flex_none().w(px(1.5)).h(px(15.)).bg(c.primary),
                        ))
                    })
                    .when(empty, |d| {
                        d.child(
                            div()
                                .pl(px(2.))
                                .truncate()
                                .text_color(c.on_surface_variant)
                                .child(format!("Search {total} clips…")),
                        )
                    }),
            )
            .child(keycap(t, shortcut_label(cx)))
            .child(keycap(t, "Esc"))
    }

    fn filter_bar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let target = match shell::previous_app(cx) {
            _ if !granted(Permission::Accessibility, cx) => {
                "Copy only · grant Accessibility to auto-paste".to_owned()
            }
            Some(app) => format!("Auto-paste to {}", app.name),
            None => "Copy to clipboard".to_owned(),
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .flex()
                    .gap(space::XS)
                    .children(Filter::ALL.iter().enumerate().map(|(i, f)| {
                        let f = *f;
                        let active = f == self.filter;
                        div()
                            .id(("qp-chip", i))
                            .px(space::SM)
                            .py(space::XS)
                            .rounded(radius::DEFAULT)
                            .t_label_sm()
                            .cursor_pointer()
                            .when(active, |d| d.bg(c.accent).text_color(c.on_accent))
                            .when(!active, |d| {
                                d.bg(c.surface_container)
                                    .text_color(c.on_surface)
                                    .hover(|s| s.bg(c.surface_container_high))
                            })
                            .child(f.label())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter = f;
                                this.selected = 0;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .truncate()
                    .child(target),
            )
    }

    fn list(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let c = t.colors;
        if self.rows.clips.is_empty() {
            let msg = if self.query.text().trim().is_empty() {
                "Nothing copied yet"
            } else {
                "No matching clips"
            };
            return div()
                .w(px(LIST_WIDTH))
                .flex_none()
                .h_full()
                .border_r(HAIRLINE)
                .border_color(c.outline_variant)
                .p(space::SM)
                .child(div().p(space::MD).child(muted(t, msg)))
                .into_any_element();
        }
        // Only the visible rows are built (one measured row sets the height for all).
        uniform_list(
            "qp-list",
            self.rows.clips.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                let t = Theme::get(cx);
                let now = SystemTime::now();
                range
                    .filter_map(|i| {
                        let clip = this.rows.clips.get(i)?.clone();
                        Some(this.row(&t, i, &clip, now, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .w(px(LIST_WIDTH))
        .flex_none()
        .h_full()
        .border_r(HAIRLINE)
        .border_color(c.outline_variant)
        .p(space::SM)
        .into_any_element()
    }

    fn row(
        &self,
        t: &Theme,
        i: usize,
        clip: &Clip,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let active = i == self.selected;
        let meta = if clip.pinned {
            format!("{} · Pinned", clip.app_name)
        } else {
            format!(
                "{} · {}",
                clip.app_name,
                ago(relative_age(at(clip.last_used), now))
            )
        };
        // Spacing between rows lives inside the row: uniform_list items have no gap.
        div().pb(space::XS).child(
            div()
                .id(("qp-row", i))
                .flex()
                .items_start()
                .gap(space::SM)
                .px(space::SM)
                .py(space::XS)
                .rounded(radius::MD)
                .border(HAIRLINE)
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(c.surface_container_high).border_color(c.outline)
                })
                .when(!active, |d| {
                    d.border_color(gpui::transparent_black())
                        .hover(|s| s.bg(c.surface_container))
                })
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    if e.click_count() >= 2 {
                        this.paste_row(i, false, window, cx);
                    } else {
                        this.selected = i;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .pt(px(2.))
                        .child(icon(icon_for(clip), 14., c.on_surface_variant)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .t_label_lg()
                                .text_color(c.on_surface)
                                .truncate()
                                .child(title(clip)),
                        )
                        .child(
                            div()
                                .t_mono_sm()
                                .text_color(c.on_surface_variant)
                                .truncate()
                                .child(meta),
                        ),
                )
                .children((i < INSTANT_KEYS).then(|| {
                    div()
                        .flex_none()
                        .t_mono_sm()
                        .text_color(c.on_surface_variant)
                        .child(format!("⌘{}", i + 1))
                })),
        )
    }

    /// The selected clip's preview text and meta line, rebuilt only for a new clip.
    fn preview_text(&mut self, clip: &Clip) -> &PreviewText {
        if self.preview_text.as_ref().is_none_or(|p| p.id != clip.id) {
            let (h, m) = kestrel_platform::local_hour_minute(at(clip.created));
            let meta = format!(
                "{} · {} · {}",
                clip.app_name,
                size_label(clip),
                clock_12h(h, m)
            );
            let body = if clip.kind == Kind::Image || clip.concealed {
                SharedString::default()
            } else {
                clip.text
                    .chars()
                    .take(PREVIEW_CHARS)
                    .collect::<String>()
                    .into()
            };
            self.preview_text = Some(PreviewText {
                id: clip.id,
                meta: meta.into(),
                kind: kind_label(clip),
                body,
            });
        }
        self.preview_text.as_ref().expect("just filled")
    }

    fn preview(
        &mut self,
        t: &Theme,
        clip: Option<&Clip>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(space::MD)
            .flex()
            .flex_col()
            .gap(space::SM);
        let Some(clip) = clip else {
            return pane.child(muted(t, "Copy something and it shows up here."));
        };
        let text = self.preview_text(clip);
        let (meta, kind, preview_body) = (text.meta.clone(), text.kind, text.body.clone());

        let body = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded(radius::MD)
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface_container_lowest)
            .p(space::MD);
        let body = if clip.kind == Kind::Image {
            match &self.preview {
                Preview::Ready(id, image) if *id == clip.id => body.child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                ),
                Preview::Missing(id) if *id == clip.id => {
                    body.child(muted(t, "Image data is unavailable"))
                }
                _ => body,
            }
        } else if clip.concealed {
            body.child(muted(
                t,
                "Concealed (from a password manager) · expires within 60 s",
            ))
        } else {
            body.child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface)
                    .whitespace_normal()
                    .child(preview_body),
            )
        };

        let pin_label = if clip.pinned {
            "Unpin ⌘P"
        } else {
            "Pin ⌘P"
        };
        let id = clip.id;
        pane.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(badge(t, kind, Tone::Neutral))
                .child(
                    div()
                        .t_mono_sm()
                        .text_color(c.on_surface_variant)
                        .truncate()
                        .child(meta),
                ),
        )
        .child(body)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt(space::SM)
                .border_t(HAIRLINE)
                .border_color(c.outline_variant)
                .child(
                    div()
                        .flex()
                        .gap(space::SM)
                        .child(
                            button(t, "qp-paste", "Paste ↩", ButtonKind::Primary).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    let i = this.selected;
                                    this.paste_row(i, false, window, cx)
                                }),
                            ),
                        )
                        .child(
                            button(t, "qp-plain", "Plain ⇧↩", ButtonKind::Secondary).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    let i = this.selected;
                                    this.paste_row(i, true, window, cx)
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(space::SM)
                        .child(
                            button(t, "qp-pin", pin_label, ButtonKind::Secondary)
                                .on_click(move |_, _, cx| toggle_pin(id, cx)),
                        )
                        .child(
                            button(t, "qp-delete", "Delete ⌘⌫", ButtonKind::Secondary)
                                .text_color(c.error)
                                .on_click(move |_, _, cx| delete(id, cx)),
                        ),
                ),
        )
    }

    fn footer(&self, t: &Theme, cx: &App) -> impl IntoElement + use<> {
        let c = t.colors;
        let o = overview(cx);
        let s = clip_settings(cx);
        let right = match o.notice {
            Some(n) => n.to_string(),
            None => format!(
                "{} / {} clips · {:.1} MB RAM",
                o.count,
                s.history_limit,
                f64::from(s.ram_ceiling_kb) / 1024.0
            ),
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_t(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .child("↑↓ Navigate · ↩ Paste · ⌘1-5 Instant Paste · Tab Filter"),
            )
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .truncate()
                    .child(right),
            )
    }
}

/// "1m" → "1m ago", "now" stays.
fn ago(age: String) -> String {
    if age == "now" {
        age
    } else {
        format!("{age} ago")
    }
}

impl Focusable for QuickPaste {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for QuickPaste {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("quick-paste");
        let t = Theme::get(cx);
        let c = t.colors;
        self.refresh_rows(cx);
        self.selected = self.selected.min(self.rows.clips.len().saturating_sub(1));
        let selected = self.rows.clips.get(self.selected).cloned();
        let total = overview(cx).count;
        let header = self.header(&t, total, window, cx);
        let filters = self.filter_bar(&t, cx);
        let list = self.list(&t, cx);
        match &selected {
            Some(clip) if clip.kind == Kind::Image => self.load_preview(clip.id, window, cx),
            _ => self.release_preview(window),
        }
        let preview = self.preview(&t, selected.as_deref(), cx);
        let footer = self.footer(&t, cx);
        div()
            .id("quick-paste")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(radius::LG)
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface)
            .text_color(c.on_surface)
            .t_body_md()
            .child(header)
            .child(filters)
            .child(div().flex_1().min_h_0().flex().child(list).child(preview))
            .child(footer)
    }
}
