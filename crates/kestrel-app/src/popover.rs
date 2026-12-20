//! The menu-bar "command deck" (design: `QuipBarMenuPopover`).
//!
//! Lifecycle (ADR-0012): created when the status item is clicked, destroyed on Esc,
//! click-outside or a second click. Nothing about it stays in memory while closed.
//!
//! The window root draws only the header; everything below it is a `PopoverBody` view
//! drawn with `Entity::cached`, so the 2 s telemetry tick re-renders the header and not
//! the deck and feed (ADR-0048).

use crate::commands;
use crate::telemetry::{TelemetryFormat, TelemetryModel, TelemetryText};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, DisplayId, Entity, FocusHandle, Focusable,
    Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::FluentBuilder, px,
    size,
};
use kestrel_core::{FeedItem, FeedKind, PreparedQuery, feed::merge_recent, format::relative_age};
use kestrel_module_api::{Command, ModuleRegistry, settings_ref};
use kestrel_platform::StatusClick;
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, icon, icon_button, keycap, muted, segmented,
};
use kestrel_ui::line_edit::{Edit, LineEdit, selection_color};
use kestrel_ui::theme::{HAIRLINE, radius, space};
use kestrel_ui::{Theme, Typography};
use std::time::{Duration, Instant, SystemTime};

const WIDTH: f32 = 416.;
const HEIGHT: f32 = 540.;
/// Gap between the menu bar and the popover.
const DROP: f32 = 6.;
/// Margin kept from display edges.
const EDGE: f32 = 8.;
const MAX_RESULTS: usize = 8;
const FEED_LIMIT: usize = 20;

#[derive(Default)]
struct PopoverState {
    window: Option<WindowHandle<Popover>>,
    /// When the popover last closed itself; a status-item click right after that is the
    /// same click that caused the close and must not reopen it.
    closed_at: Option<Instant>,
    /// A window is being created (open_window is async); ignore toggles until it exists
    /// so a double click cannot open two popovers (review M1).
    opening: bool,
}
impl Global for PopoverState {}

/// Status-item click: close if open, otherwise open anchored under the icon.
pub fn toggle(click: StatusClick, cx: &mut App) {
    let state = cx.default_global::<PopoverState>();
    if state.opening {
        return;
    }
    if state
        .closed_at
        .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
    {
        return;
    }
    if let Some(handle) = state.window.take()
        && handle
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
    {
        return;
    }
    open(click, cx);
}

/// Close the popover if it is open (used by modules via `shell::close_popover`).
pub fn close(cx: &mut App) {
    if let Some(handle) = cx.default_global::<PopoverState>().window.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        mark_closed(None, cx);
    }
}

fn open(click: StatusClick, cx: &mut App) {
    // Pick up accent/appearance changes made in System Settings since the last open.
    Theme::refresh(cx);
    kestrel_module_api::shell::remember_frontmost(cx);
    // Centre under the icon, clamped to the display (ADR-0008).
    let x = (click.button_x + click.button_width / 2. - WIDTH / 2.)
        .clamp(EDGE, (click.display_width - WIDTH - EDGE).max(EDGE));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(x), px(click.menu_bar_bottom + DROP)),
            size: size(px(WIDTH), px(HEIGHT)),
        })),
        display_id: Some(DisplayId::new(u64::from(click.display_id))),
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
    cx.default_global::<PopoverState>().opening = true;
    let opening = cx.open_window(options, |window, cx| cx.new(|cx| Popover::new(window, cx)));
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            let state = cx.default_global::<PopoverState>();
            state.opening = false;
            match result {
                Ok(handle) => {
                    state.window = Some(handle);
                    cx.activate(true);
                }
                Err(err) => log::error!("opening popover: {err:#}"),
            }
        })
    })
    .detach();
}

/// `closing` is the window that closed itself; the stored handle is cleared only if it is
/// that window, so an old popover closing late never forgets a newer one.
fn mark_closed(closing: Option<gpui::AnyWindowHandle>, cx: &mut App) {
    let state = cx.default_global::<PopoverState>();
    let same = match (closing, state.window) {
        (Some(c), Some(w)) => gpui::AnyWindowHandle::from(w) == c,
        _ => true,
    };
    if same {
        state.window = None;
    }
    state.closed_at = Some(Instant::now());
}

/// A search result: a command or a feed item.
#[derive(Clone)]
enum Hit {
    Command(Command),
    Item(FeedItem),
}

/// The window root: header (status badge, telemetry, settings button) above the cached
/// body.
pub struct Popover {
    body: Entity<PopoverBody>,
    telemetry: Option<Entity<TelemetryText>>,
}

impl Popover {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| PopoverBody::new(window, cx));

        // Close when another app or window takes focus (click outside).
        cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                mark_closed(Some(window.window_handle()), cx);
                window.remove_window();
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();

        let show_metrics = settings_ref(cx).is_some_and(|s| s.show_metrics);
        let telemetry = show_metrics.then(|| {
            let model = cx.new(|cx| TelemetryModel::new(window, cx));
            cx.new(|cx| TelemetryText::new(model, TelemetryFormat::CpuMem, cx))
        });
        Self { body, telemetry }
    }

    fn header(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let status = ModuleRegistry::enabled(cx)
            .iter()
            .find_map(|m| m.status(cx));
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .bg(if t.is_dark {
                c.surface_container_low
            } else {
                c.surface_container_lowest
            })
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .size(px(28.))
                            .rounded(radius::DEFAULT)
                            .bg(c.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("kestrel", 16., c.on_accent)),
                    )
                    .child(
                        div()
                            .t_title_md()
                            .text_color(c.on_surface)
                            .child(kestrel_platform::flavor::APP_NAME),
                    )
                    .child(match status {
                        Some(text) => badge(t, text, Tone::Accent),
                        None => badge(t, "Ready", Tone::Neutral),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .children(self.telemetry.clone())
                    .child(
                        icon_button(t, "open-settings", "sliders")
                            .tooltip(kestrel_ui::components::tooltip("Settings  ⌘,"))
                            .on_click(cx.listener(|_, _, window, cx| {
                                mark_closed(Some(window.window_handle()), cx);
                                window.remove_window();
                                crate::settings_window::open(None, cx);
                            })),
                    )
                    // Quit lives in plain sight (also: right-click the menu-bar icon, ⌘Q).
                    .child(
                        icon_button(t, "quit-app", "power")
                            .tooltip(kestrel_ui::components::tooltip("Quit Kestrel  ⌘Q"))
                            .on_click(|_, _, cx| kestrel_module_api::shell::quit_by_user(cx)),
                    ),
            )
    }
}

/// Search, module deck, feed / results and footer: everything that does not change on a
/// telemetry tick.
pub struct PopoverBody {
    focus: FocusHandle,
    /// The search field (text, cursor, selection).
    query: LineEdit,
    tab: usize,
    selected: usize,
    /// Search results for the query they were computed for; rebuilt when it changes,
    /// never per frame.
    hits: Option<(String, Vec<Hit>)>,
}

impl PopoverBody {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            focus,
            query: LineEdit::default(),
            tab: 0,
            selected: 0,
            hits: None,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        mark_closed(Some(window.window_handle()), cx);
        window.remove_window();
    }

    /// The cached hits for the current query (computed once per query change).
    fn hits(&mut self, cx: &App) -> &[Hit] {
        if self
            .hits
            .as_ref()
            .is_none_or(|(q, _)| q != self.query.text())
        {
            let q = self.query.text().to_owned();
            self.hits = Some((q.clone(), compute_hits(&q, cx)));
        }
        self.hits.as_ref().map(|(_, h)| h.as_slice()).unwrap_or(&[])
    }

    fn feed(&self, cx: &App) -> Vec<FeedItem> {
        let kind = FeedKind::TABS[self.tab];
        let items = ModuleRegistry::enabled(cx)
            .iter()
            .flat_map(|m| m.recent(FEED_LIMIT, cx))
            .collect();
        merge_recent(items, kind, FEED_LIMIT)
    }

    fn run_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.hits(cx).get(index).cloned() else {
            return;
        };
        self.close(window, cx);
        match hit {
            Hit::Command(c) => (c.run)(window, cx),
            Hit::Item(item) => open_item(&item, window, cx),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        let searching = !self.query.text().trim().is_empty();
        match k.key.as_str() {
            "escape" if searching => self.query.clear(),
            "escape" => return self.close(window, cx),
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(MAX_RESULTS - 1),
            "enter" if searching => return self.run_hit(self.selected, window, cx),
            "tab" if !searching => {
                let n = FeedKind::TABS.len();
                self.tab = if m.shift {
                    (self.tab + n - 1) % n
                } else {
                    (self.tab + 1) % n
                };
            }
            // ⌘1–⌘9 open the feed's rows (the keycaps shown on each row).
            key if m.platform
                && !searching
                && matches!(key, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") =>
            {
                let Some(item) = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| self.feed(cx).into_iter().nth(n - 1))
                else {
                    return;
                };
                self.close(window, cx);
                return open_item(&item, window, cx);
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

    // ------------------------------------------------------------ sections

    fn search_field(&self, t: &Theme, window: &Window) -> impl IntoElement + use<> {
        let c = t.colors;
        let focused = self.focus.is_focused(window);
        let empty = self.query.is_empty();
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(space::SM)
            .px(space::SM)
            .py(px(6.))
            .rounded(radius::DEFAULT)
            .bg(c.surface_container_lowest)
            .border(HAIRLINE)
            .border_color(if focused {
                c.outline
            } else {
                c.outline_variant
            })
            .child(icon("search", 16., c.on_surface_variant))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .t_body_md()
                    // Static caret: no blink timer, so an idle open popover costs no frames.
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
                                .child("Search clips, voice, shots, or run command…"),
                        )
                    }),
            )
            .child(keycap(t, "⌘K"))
    }

    fn deck(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards: Vec<_> = ModuleRegistry::enabled(cx)
            .into_iter()
            .filter(|m| m.has_card())
            .map(|m| m.card(window, cx))
            .collect();
        let mut rows = Vec::new();
        let mut it = cards.into_iter();
        while let Some(a) = it.next() {
            let b = it.next();
            rows.push(
                div()
                    .flex()
                    .gap(space::SM)
                    .child(div().flex_1().min_w_0().flex().flex_col().child(a))
                    .child(div().flex_1().min_w_0().flex().flex_col().children(b)),
            );
        }
        div().flex().flex_col().gap(space::SM).children(rows)
    }

    fn tabs(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity().downgrade();
        segmented(
            t,
            "feed-tab",
            FeedKind::TABS.iter().map(|k| FeedKind::tab_label(*k)),
            self.tab,
            move |i| {
                let entity = entity.clone();
                Box::new(move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.tab = i;
                        cx.notify();
                    });
                })
            },
        )
    }

    fn feed_list(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let items = self.feed(cx);
        let frame = div()
            .id("feed")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .rounded(radius::DEFAULT)
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface_container_low);
        if items.is_empty() {
            let what = match FeedKind::TABS[self.tab] {
                Some(FeedKind::Clip) => "Copied text, links and images",
                Some(FeedKind::Voice) => "Dictations",
                Some(FeedKind::Shot) => "Screenshots",
                _ => "Copies, dictations and captures",
            };
            return frame.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(space::XS)
                    .p(space::LG)
                    .child(icon("clipboard", 20., c.outline))
                    .child(
                        div()
                            .t_title_md()
                            .text_color(c.on_surface)
                            .child("Nothing here yet"),
                    )
                    .child(muted(t, format!("{what} will appear here."))),
            );
        }
        let now = SystemTime::now();
        frame.children(items.into_iter().enumerate().map(|(i, item)| {
            let shortcut = (i < 9).then(|| keycap(t, format!("⌘{}", i + 1)));
            let target = item.clone();
            div()
                .id(("feed-row", i))
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .px(space::MD)
                .py(space::SM)
                .when(i > 0, |d| {
                    d.border_t(HAIRLINE).border_color(c.outline_variant)
                })
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_container))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close(window, cx);
                    open_item(&target, window, cx);
                }))
                .child(row_text(
                    t,
                    item.icon,
                    item.title.into(),
                    item.subtitle.into(),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .flex_none()
                        .child(
                            div()
                                .t_mono_sm()
                                .text_color(c.on_surface_variant)
                                .child(relative_age(item.at, now)),
                        )
                        .children(shortcut),
                )
        }))
    }

    fn results(&mut self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let hits = self.hits(cx).to_vec();
        let selected = self.selected.min(hits.len().saturating_sub(1));
        let list = div()
            .id("results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .rounded(radius::DEFAULT)
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface_container_low);
        if hits.is_empty() {
            return list.child(div().p(space::LG).flex().justify_center().child(muted(
                t,
                format!("No matches for “{}”", self.query.text().trim()),
            )));
        }
        list.children(hits.into_iter().enumerate().map(|(i, hit)| {
            let (icon_name, title, subtitle): (&str, SharedString, SharedString) = match &hit {
                Hit::Command(cmd) => (cmd.icon, cmd.title.clone(), cmd.subtitle.clone()),
                Hit::Item(item) => (
                    item.icon,
                    item.title.clone().into(),
                    item.subtitle.clone().into(),
                ),
            };
            let active = i == selected;
            div()
                .id(("result", i))
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .px(space::MD)
                .py(space::SM)
                .when(i > 0, |d| {
                    d.border_t(HAIRLINE).border_color(c.outline_variant)
                })
                .when(active, |d| d.bg(c.surface_container_high))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_container))
                .on_click(cx.listener(move |this, _, window, cx| this.run_hit(i, window, cx)))
                .child(row_text(t, icon_name, title, subtitle))
                .children(active.then(|| keycap(t, "↩")))
        }))
    }

    fn footer(
        &self,
        t: &Theme,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let hint = if searching {
            "↑↓ Select · ↩ Run"
        } else {
            "Tab Filter · ⌘, Settings"
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(space::MD)
            .py(space::SM)
            .border_t(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(if t.is_dark {
                c.surface_container_low
            } else {
                c.surface_container_lowest
            })
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .child(hint),
            )
            // The first enabled module offering a primary action (clipboard: Paste Latest).
            .child(
                match ModuleRegistry::enabled(cx)
                    .iter()
                    .find_map(|m| m.primary_action(cx))
                {
                    Some(action) => button(
                        t,
                        "primary-action",
                        action.title.clone(),
                        ButtonKind::Primary,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close(window, cx);
                        (action.run)(window, cx);
                    })),
                    None => button(t, "primary-action", "Paste Latest", ButtonKind::Primary)
                        .opacity(0.4)
                        .cursor_default(),
                },
            )
    }
}

/// Icon + title + mono subtitle, truncating.
fn row_text(
    t: &Theme,
    icon_name: &str,
    title: SharedString,
    subtitle: SharedString,
) -> impl IntoElement {
    let c = t.colors;
    div()
        .flex()
        .items_center()
        .gap(space::SM)
        .min_w_0()
        .child(icon(icon_name, 16., c.on_surface_variant))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .t_title_md()
                        .text_color(c.on_surface)
                        .truncate()
                        .child(title),
                )
                .when(!subtitle.is_empty(), |d| {
                    d.child(
                        div()
                            .t_mono_sm()
                            .text_color(c.on_surface_variant)
                            .truncate()
                            .child(subtitle),
                    )
                }),
        )
}

/// Commands and recent items matching `query`, best first. The query is prepared once
/// for every candidate.
fn compute_hits(query: &str, cx: &App) -> Vec<Hit> {
    let q = PreparedQuery::new(query);
    let mut scored: Vec<(i32, Hit)> = commands::all(cx)
        .into_iter()
        .filter_map(|c| q.score(&c.haystack()).map(|m| (m.score, Hit::Command(c))))
        .collect();
    let mut text = String::new();
    for module in ModuleRegistry::enabled(cx) {
        for item in module.recent(200, cx) {
            text.clear();
            text.push_str(&item.title);
            text.push(' ');
            text.push_str(&item.subtitle);
            if let Some(m) = q.score(&text) {
                scored.push((m.score, Hit::Item(item)));
            }
        }
    }
    scored.sort_by_key(|h| std::cmp::Reverse(h.0));
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, h)| h)
        .collect()
}

fn open_item(item: &FeedItem, window: &mut Window, cx: &mut App) {
    if let Some(module) = ModuleRegistry::get(item.module, cx) {
        module.open_item(item.key, window, cx);
    }
}

impl Focusable for Popover {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.body.read(cx).focus.clone()
    }
}

impl Render for Popover {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("popover");
        let t = Theme::get(cx);
        let c = t.colors;
        let header = self.header(&t, cx);
        let update = crate::update::popover_banner(&t, cx);
        div()
            .id("popover")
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
            .children(update)
            // Reused as is unless the body itself was notified or windows were refreshed.
            .child(
                self.body
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
            )
    }
}

impl Render for PopoverBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("popover-body");
        let t = Theme::get(cx);
        let searching = !self.query.text().trim().is_empty();
        let search = self.search_field(&t, window);
        let body = if searching {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.results(&t, cx))
        } else {
            let deck = self.deck(window, cx);
            let tabs = self.tabs(&t, cx);
            let feed = self.feed_list(&t, cx);
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(deck)
                .child(tabs)
                .child(feed)
        };
        let notice = cx
            .try_global::<crate::AppNotice>()
            .and_then(|n| n.0.clone())
            .map(|text| {
                div()
                    .px(space::MD)
                    .py(space::SM)
                    .border_b(HAIRLINE)
                    .border_color(t.colors.outline_variant)
                    .t_body_sm()
                    .text_color(t.colors.error)
                    .child(text)
            });
        div()
            .id("popover-body")
            .track_focus(&self.focus)
            // ⌘W/⌘Q/⌘, (window_keys); ⌘W closes like Esc.
            .key_context(kestrel_ui::actions::CONTEXT)
            .on_action(
                cx.listener(|this, _: &kestrel_ui::actions::CloseWindow, window, cx| {
                    this.close(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &kestrel_ui::actions::OpenSettings, window, cx| {
                    this.close(window, cx);
                    crate::settings_window::open(None, cx);
                }),
            )
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .children(notice)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::MD)
                    .child(search)
                    .child(body),
            )
            .child(self.footer(&t, searching, cx))
    }
}
