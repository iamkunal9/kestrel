//! The menu-bar "command deck" (design: `QuipBarMenuPopover`).
//!
//! Lifecycle (ADR-0012): created when the status item is clicked, destroyed on Esc,
//! click-outside or a second click. Nothing about it stays in memory while closed.
//!
//! One glass sheet as tall as its content, in three parts set apart by fill and space:
//! Keep Awake, a strip of quick actions, and recent items (ADR-0077). There is no search
//! field until something is typed.

use crate::commands;
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, DisplayId, Entity, FocusHandle, Focusable,
    Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::FluentBuilder, px,
    size,
};
use kestrel_core::{FeedItem, FeedKind, PreparedQuery, feed::merge_recent, format::relative_age};
use kestrel_module_api::{Command, ModuleRegistry};
use kestrel_platform::StatusClick;
use kestrel_ui::components::{
    action_bar, action_tile, bar_action, icon, icon_button, muted, panel, search_header, shortcut,
};
use kestrel_ui::line_edit::{Edit, LineEdit};
use kestrel_ui::theme::{HAIRLINE, chrome, radius, space};
use kestrel_ui::{Theme, Typography};
use std::time::{Duration, Instant, SystemTime};

const WIDTH: f32 = 340.;
/// Height while searching (the results replace the tools).
/// Padding around the panel's content; groups are concentric with its corners.
const INSET: f32 = 8.;
/// Between the groups above the recent items, and before the recent items themselves:
/// the larger gap is what separates "do something" from "get something back".
const GAP: f32 = 8.;
const SECTION_GAP: f32 = 12.;
const RECENT_HEAD_H: f32 = 28.;
const ROW_H: f32 = 36.;
/// Recent rows visible before the list scrolls.
const FEED_VISIBLE: usize = 4;
/// Gap between the menu bar and the popover.
const DROP: f32 = 6.;
/// Margin kept from display edges.
const EDGE: f32 = 8.;
const MAX_RESULTS: usize = 8;
/// Longest "which tool" note beside a search result, in characters.
const MAX_SOURCE: usize = 16;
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

/// The panel's height for what it shows now. `results` is the number of search hits while
/// searching, so a list never ends in half a row.
fn height(results: Option<usize>, cx: &App) -> f32 {
    let mut h = INSET * 2. + f32::from(chrome::BAR_H);
    if crate::update::popover_banner(&Theme::get(cx), cx).is_some() {
        h += BANNER_H;
    }
    if notice(cx).is_some() {
        h += NOTICE_H;
    }
    if let Some(n) = results {
        return h + f32::from(chrome::SEARCH_H) + n.max(1) as f32 * ROW_H;
    }
    let modules = ModuleRegistry::enabled(cx);
    let cards: Vec<f32> = modules
        .iter()
        .map(|m| m.card_height(cx))
        .filter(|c| *c > 0.)
        .collect();
    h += cards.iter().sum::<f32>();
    let mut groups = cards.len();
    if modules.iter().any(|m| !m.tiles(cx).is_empty()) {
        h += chrome::TILE_H;
        groups += 1;
    }
    h += GAP * groups.saturating_sub(1) as f32;
    // Counted over every kind, so filtering never resizes the panel.
    let recent = modules
        .iter()
        .map(|m| m.recent(FEED_VISIBLE, cx).len())
        .sum::<usize>()
        .min(FEED_VISIBLE);
    if recent > 0 {
        h += SECTION_GAP + RECENT_HEAD_H + recent as f32 * ROW_H;
    }
    h
}

const BANNER_H: f32 = 44.;
const NOTICE_H: f32 = 56.;

/// A startup problem to tell the user about (e.g. the data folder is not writable).
fn notice(cx: &App) -> Option<String> {
    cx.try_global::<crate::AppNotice>()
        .and_then(|n| n.0.clone())
}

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
            size: size(px(WIDTH), px(height(None, cx))),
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

/// The window root: the body above the action bar.
pub struct Popover {
    body: Entity<PopoverBody>,
    /// The height last asked for; the window follows its content.
    height: f32,
}

impl Popover {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        kestrel_module_api::shell::glass_panel(window, radius::PANEL, Theme::get(cx).is_dark);
        let body = cx.new(|cx| PopoverBody::new(window, cx));
        // The bar's action depends on whether a search is running.
        cx.observe(&body, |_, _, cx| cx.notify()).detach();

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
        Self {
            body,
            height: height(None, cx),
        }
    }

    /// Settings on the left, how to search on the right. Quit is one right-click on the
    /// menu-bar icon away, or ⌘Q.
    fn footer(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let searching = self.body.read(cx).searching();
        let body = self.body.clone();
        let settings = icon_button(t, "open-settings", "sliders")
            .tooltip(kestrel_ui::components::tooltip("Settings  ⌘,"))
            .on_click(move |_, window, cx| {
                body.update(cx, |b, cx| b.close(window, cx));
                crate::settings_window::open(None, cx);
            });
        let body = self.body.clone();
        action_bar(t)
            .border_0()
            .pl(space::SM)
            .child(settings)
            .child(if searching {
                bar_action(t, "run-hit", "Open", "↵", true)
                    .on_click(move |_, window, cx| {
                        body.update(cx, |b, cx| b.run_hit(b.selected, window, cx))
                    })
                    .into_any_element()
            } else {
                div()
                    .pr(space::SM)
                    .t_body_sm()
                    .text_color(t.colors.on_surface_faint)
                    .child("Type to search")
                    .into_any_element()
            })
    }
}

/// The first enabled module's main action.
fn primary_action(cx: &App) -> Option<Command> {
    ModuleRegistry::enabled(cx)
        .iter()
        .find_map(|m| m.primary_action(cx))
}

/// Tools and recent items; typing turns it into a search.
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
        for m in ModuleRegistry::enabled(cx) {
            m.panel_opened(window, cx);
        }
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

    fn searching(&self) -> bool {
        !self.query.text().trim().is_empty()
    }

    fn run_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = primary_action(cx) {
            self.close(window, cx);
            (action.run)(window, cx);
        }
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
        let searching = self.searching();
        match k.key.as_str() {
            "escape" if searching => self.query.clear(),
            "escape" => return self.close(window, cx),
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(MAX_RESULTS - 1),
            "enter" if searching => return self.run_hit(self.selected, window, cx),
            "enter" => return self.run_primary(window, cx),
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
        let focused = self.focus.is_focused(window);
        search_header(t, &self.query, focused, "")
    }

    /// Each tool's own group, then one strip of quick actions.
    fn deck(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let modules = ModuleRegistry::enabled(cx);
        let cards: Vec<_> = modules.iter().filter_map(|m| m.card(window, cx)).collect();
        let tiles: Vec<_> = modules.iter().flat_map(|m| m.tiles(cx)).collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(GAP))
            .children(cards)
            .when(!tiles.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(GAP))
                        .children(tiles.into_iter().map(|tile| {
                            action_tile(t, tile.id, tile.icon, tile.label, tile.live)
                                .on_click(move |_, _, cx| (tile.run)(cx))
                        })),
                )
            })
    }

    /// "Recent", with a filter per kind; a lone kind needs none.
    fn recent_header(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let current = self.tab;
        let modules = ModuleRegistry::enabled(cx);
        let kinds: Vec<FeedKind> = modules
            .iter()
            .flat_map(|m| m.recent(1, cx))
            .map(|i| i.kind)
            .collect();
        let filters: Vec<_> = FeedKind::TABS
            .iter()
            .enumerate()
            .filter_map(|(i, k)| k.filter(|k| kinds.contains(k)).map(|k| (i, k)))
            .collect();
        // Something the user should know about the list, e.g. "Clipboard paused".
        let status = modules
            .iter()
            .filter(|m| m.card_height(cx) == 0.)
            .find_map(|m| m.status(cx));
        let label = FeedKind::TABS[current].map_or("Recent", |k| FeedKind::tab_label(Some(k)));
        div()
            .mt(px(SECTION_GAP))
            .h(px(RECENT_HEAD_H))
            .pl(px(10.))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .child(
                div()
                    .t_label_sm()
                    .text_color(c.on_surface_variant)
                    .child(match status {
                        Some(s) => SharedString::from(format!("{label} · {s}")),
                        None => label.into(),
                    }),
            )
            .when(filters.len() > 1, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .children(filters.into_iter().map(|(i, kind)| {
                            let on = i == current;
                            let name = match kind {
                                FeedKind::Clip => "clipboard",
                                FeedKind::Voice => "mic",
                                FeedKind::Shot => "image",
                                FeedKind::Command => "command",
                            };
                            div()
                                .id(("feed-filter", i))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(radius::DEFAULT)
                                .cursor_pointer()
                                .when(on, |d| d.bg(c.surface_container_high))
                                .when(!on, |d| d.hover(|s| s.bg(c.surface_container)))
                                .tooltip(kestrel_ui::components::tooltip(FeedKind::tab_label(
                                    Some(kind),
                                )))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // A second click shows everything again.
                                    this.tab = if this.tab == i { 0 } else { i };
                                    cx.notify();
                                }))
                                .child(icon(
                                    name,
                                    14.,
                                    if on { c.on_surface } else { c.on_surface_faint },
                                ))
                        })),
                )
            })
    }

    fn feed_list(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let items = self.feed(cx);
        let frame = div().id("feed").flex_1().min_h_0().overflow_y_scroll();
        // ↵ pastes the newest clip: mark which row that is.
        let main = primary_action(cx)
            .and_then(|_| items.iter().position(|i| i.kind == FeedKind::Clip))
            .filter(|_| self.tab == 0);
        let now = SystemTime::now();
        frame.children(items.into_iter().enumerate().map(|(i, item)| {
            let target = item.clone();
            let note = if main == Some(i) {
                "↵".to_owned()
            } else {
                relative_age(item.at, now)
            };
            row(t, ("feed-row", i))
                .hover(|s| s.bg(c.surface_container))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close(window, cx);
                    open_item(&target, window, cx);
                }))
                .child(row_text(t, item.icon, item.title.into()))
                .child(shortcut(t, note))
        }))
    }

    fn results(&mut self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let hits = self.hits(cx).to_vec();
        let selected = self.selected.min(hits.len().saturating_sub(1));
        let list = div().id("results").flex_1().min_h_0().overflow_y_scroll();
        if hits.is_empty() {
            return list.child(div().p(space::LG).flex().justify_center().child(muted(
                t,
                format!("No matches for “{}”", self.query.text().trim()),
            )));
        }
        list.children(hits.into_iter().enumerate().map(|(i, hit)| {
            let (icon_name, title, from): (_, SharedString, String) = match &hit {
                Hit::Command(cmd) => (cmd.icon, cmd.title.clone(), cmd.subtitle.to_string()),
                Hit::Item(item) => (item.icon, item.title.clone().into(), item.subtitle.clone()),
            };
            // "Keep Awake · 15m" repeats the title: the tool's name is enough.
            // Longer notes would squeeze the title out.
            let from = match from.split(" · ").next() {
                Some(f) if f.chars().count() <= MAX_SOURCE => f.to_owned(),
                _ => String::new(),
            };
            row(t, ("result", i))
                .when(i == selected, |d| d.bg(c.surface_container_high))
                .hover(|s| s.bg(c.surface_container))
                .on_click(cx.listener(move |this, _, window, cx| this.run_hit(i, window, cx)))
                .child(row_text(t, icon_name, title))
                .child(shortcut(t, from))
        }))
    }
}

/// One line of the recent list or the search results.
fn row(t: &Theme, id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(ROW_H))
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .px(px(10.))
        .rounded(radius::MD)
        .cursor_pointer()
        .text_color(t.colors.on_surface)
}

/// Icon and title, truncating.
fn row_text(t: &Theme, icon_name: &str, title: SharedString) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_w_0()
        .child(icon(icon_name, 15., t.colors.on_surface_variant))
        .child(div().t_body_md().truncate().child(title))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("popover");
        let t = Theme::get(cx);
        let hits = self
            .body
            .update(cx, |b, cx| b.searching().then(|| b.hits(cx).len()));
        let wanted = height(hits, cx);
        if wanted != self.height {
            self.height = wanted;
            window.resize(size(px(WIDTH), px(wanted)));
        }
        let footer = self.footer(&t, cx);
        let update = crate::update::popover_banner(&t, cx);
        panel(&t)
            .id("popover")
            .children(update)
            // Reused as is unless the body itself was notified or windows were refreshed.
            .child(
                self.body
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
            )
            .child(footer)
    }
}

impl Render for PopoverBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("popover-body");
        let t = Theme::get(cx);
        let content = div().flex_1().min_h_0().flex().flex_col().p(px(INSET));
        let (search, content) = if self.searching() {
            (
                Some(self.search_field(&t, window)),
                content.child(self.results(&t, cx)),
            )
        } else {
            let deck = self.deck(&t, window, cx);
            let any_recent = ModuleRegistry::enabled(cx)
                .iter()
                .any(|m| !m.recent(1, cx).is_empty());
            let content = content.child(deck).when(any_recent, |d| {
                d.child(self.recent_header(&t, cx))
                    .child(self.feed_list(&t, cx))
            });
            (None, content)
        };
        let notice = notice(cx).map(|text| {
            div()
                .px(space::LG)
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
            .children(search)
            .child(content)
    }
}
