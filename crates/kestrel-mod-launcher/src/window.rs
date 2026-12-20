//! The ⌘Space launcher window (design: `KestrelSpotlightLauncher`, ADR-0073).
//!
//! Created on open and destroyed on close like the popover (ADR-0012): a borderless
//! pop-up panel centred horizontally in the upper third of the display under the mouse
//! pointer, closed by Esc, a result being opened, or clicking elsewhere. Typing searches
//! on a background thread; each keystroke cancels the previous query.

use crate::results::{self, CAPS, Filter, Row, Section};
use crate::service::{self, IndexState, SearchOutput};
use crate::{HitKind, ID};
use gpui::{
    AnyView, App, AppContext, Bounds, ClipboardItem, Context, DisplayId, FocusHandle, Focusable,
    Global, InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, img,
    point, prelude::FluentBuilder, px, size,
};
use kestrel_core::PreparedQuery;
use kestrel_module_api::{Command, shell};
use kestrel_ui::components::{ButtonKind, button, icon, keycap, muted};
use kestrel_ui::line_edit::{Edit, LineEdit, selection_color};
use kestrel_ui::theme::{HAIRLINE, launcher as tokens, radius, space};
use kestrel_ui::{Theme, Typography};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Hotkey id (also the settings key of its chord).
pub const HOTKEY_ID: &str = "launcher.toggle";
pub const DEFAULT_CHORD: &str = "cmd-space";
/// Commands matched per query (the list shows a few under All).
const MAX_COMMANDS: usize = 30;

#[derive(Default)]
struct WindowState {
    window: Option<WindowHandle<Launcher>>,
    /// `open_window` is async: ignore toggles until the window exists.
    opening: bool,
}
impl Global for WindowState {}

/// Hotkey and command: open, or close if already open.
pub fn toggle(cx: &mut App) {
    if is_open(cx) {
        close(cx);
    } else {
        open(cx);
    }
}

fn is_open(cx: &mut App) -> bool {
    let Some(handle) = cx.default_global::<WindowState>().window else {
        return false;
    };
    handle.update(cx, |_, _, _| ()).is_ok()
}

pub fn close(cx: &mut App) {
    if let Some(handle) = cx.default_global::<WindowState>().window.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        service::window_closed(cx);
    }
}

pub fn open(cx: &mut App) {
    if cx.default_global::<WindowState>().opening || is_open(cx) {
        return;
    }
    Theme::refresh(cx);
    shell::remember_frontmost(cx);
    shell::close_popover(cx);
    service::window_opened(cx);
    // Placement from the display service at show time (ADR-0008).
    let displays = kestrel_platform::displays();
    let active = kestrel_platform::active_display()
        .and_then(|id| displays.iter().find(|d| d.id == id))
        .or(displays.first())
        .copied();
    let win = size(px(tokens::WIDTH), px(tokens::HEIGHT));
    let bounds = match active {
        Some(d) => {
            let x = ((d.width - tokens::WIDTH) / 2.).max(0.);
            let free = (d.height - d.menu_bar_height - tokens::HEIGHT).max(0.);
            let y = d.menu_bar_height + free * tokens::TOP_SHARE;
            Bounds {
                origin: point(px(x), px(y)),
                size: win,
            }
        }
        None => Bounds::centered(None, win, cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: active.map(|d| DisplayId::new(u64::from(d.id))),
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
    cx.default_global::<WindowState>().opening = true;
    let opening = cx.open_window(options, |window, cx| cx.new(|cx| Launcher::new(window, cx)));
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            let state = cx.default_global::<WindowState>();
            state.opening = false;
            match result {
                Ok(handle) => {
                    state.window = Some(handle);
                    cx.activate(true);
                }
                Err(err) => log::error!("opening the launcher: {err:#}"),
            }
        })
    })
    .detach();
}

pub struct Launcher {
    focus: FocusHandle,
    query: String,
    /// Cursor and selection of the search field; `query` mirrors its text.
    edit: LineEdit,
    filter: Filter,
    /// Index among the selectable rows.
    selected: usize,
    /// Results of the last finished search (kept while the next one runs: no flicker).
    output: Option<SearchOutput>,
    commands: Vec<Command>,
    rows: Vec<Row>,
    cancel: Arc<AtomicBool>,
    pending: Option<Task<()>>,
    generation: u64,
    scroll: ScrollHandle,
    telemetry: Option<AnyView>,
    /// Bundle ids of running apps, sampled when the window opens.
    running: HashSet<String>,
    home: PathBuf,
}

impl Launcher {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Close when another app or window takes focus (click outside).
        cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                forget(window, cx);
                window.remove_window();
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| Theme::refresh(cx))
            .detach();
        // Index opened or rebuilt: run the query again; state changes just redraw.
        cx.observe_global::<service::Service>(|this: &mut Self, cx| {
            if service::generation(cx) != this.generation {
                this.run_query(cx);
            } else {
                cx.notify();
            }
        })
        .detach();
        let query = if crate::DEV_HOOKS {
            std::env::var("KESTREL_LAUNCHER_QUERY").unwrap_or_default()
        } else {
            String::new()
        };
        let mut this = Self {
            focus,
            edit: LineEdit::new(query.clone()),
            query,
            filter: Filter::All,
            selected: 0,
            output: None,
            commands: Vec::new(),
            rows: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            pending: None,
            generation: 0,
            scroll: ScrollHandle::new(),
            telemetry: shell::telemetry_view(window, cx),
            running: kestrel_platform::input::running_bundle_ids()
                .into_iter()
                .collect(),
            home: service::home(),
        };
        this.run_query(cx);
        this
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        forget(window, cx);
        window.remove_window();
    }

    /// Search for the current query: commands now (cheap), apps and files on a
    /// background thread. The previous query is cancelled.
    fn run_query(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.generation = service::generation(cx);
        self.commands = matching_commands(&self.query, cx);
        let query = self.query.clone();
        match service::search(query.clone(), self.cancel.clone(), cx) {
            Some(task) => {
                self.pending = Some(cx.spawn(async move |this, cx| {
                    let out = task.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.query != query {
                            return; // superseded
                        }
                        let apps = out.hits.iter().filter(|h| h.kind == HitKind::App).count();
                        log::info!(
                            "launcher: {}-character query: {} apps, {} files and folders, {} \
                             commands in {:.1} ms",
                            query.chars().count(),
                            apps,
                            out.hits.len() - apps,
                            this.commands.len(),
                            out.elapsed.as_secs_f64() * 1000.0
                        );
                        this.output = Some(out);
                        this.pending = None;
                        this.relayout();
                        cx.notify();
                    });
                }));
            }
            None => {
                self.output = None;
                self.pending = None;
            }
        }
        self.relayout();
        cx.notify();
    }

    fn relayout(&mut self) {
        let kinds: Vec<HitKind> = self
            .output
            .as_ref()
            .map(|o| o.hits.iter().map(|h| h.kind).collect())
            .unwrap_or_default();
        self.rows = results::layout(&kinds, self.commands.len(), self.filter, CAPS);
        let n = results::item_count(&self.rows);
        self.selected = self.selected.min(n.saturating_sub(1));
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.edit.text() != query {
            self.edit.set_text(query.clone());
        }
        if query != self.query {
            self.query = query;
            self.selected = 0;
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.run_query(cx);
        }
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.selected = 0;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.relayout();
        cx.notify();
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = results::item_count(&self.rows);
        self.selected = results::step(self.selected, down, n);
        if let Some(row) = results::row_of_item(&self.rows, self.selected) {
            self.scroll.scroll_to_item(row);
        }
        cx.notify();
    }

    /// ↵ opens (an app is launched or brought forward), ⌘↵ reveals in Finder; a Kestrel
    /// command runs.
    fn activate(&mut self, item: usize, reveal: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = results::row_of_item(&self.rows, item).map(|r| self.rows[r]) else {
            return;
        };
        match row {
            Row::Hit(i) => {
                let Some(hit) = self.output.as_ref().and_then(|o| o.hits.get(i)).cloned() else {
                    return;
                };
                self.close(window, cx);
                log::info!(
                    "launcher: {} a {:?} result",
                    if reveal { "revealed" } else { "opened" },
                    hit.kind
                );
                if !reveal {
                    service::record_open(hit.path.clone(), cx);
                }
                cx.background_spawn(async move {
                    if reveal {
                        kestrel_platform::fsindex::reveal(&hit.path);
                    } else if let Err(e) = kestrel_platform::fsindex::open(&hit.path) {
                        log::warn!("launcher: {e}");
                    }
                })
                .detach();
            }
            Row::Command(i) => {
                let Some(cmd) = self.commands.get(i).cloned() else {
                    return;
                };
                self.close(window, cx);
                log::info!("launcher: ran a Kestrel command");
                (cmd.run)(window, cx);
            }
            Row::Header(_) => {}
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        match k.key.as_str() {
            "escape" => return self.close(window, cx),
            "up" => self.move_selection(false, cx),
            "down" => self.move_selection(true, cx),
            "enter" => return self.activate(self.selected, m.platform, window, cx),
            "tab" => self.set_filter(self.filter.cycle(m.shift), cx),
            key if m.platform && matches!(key, "1" | "2" | "3" | "4") => {
                if let Some(f) = key.parse().ok().and_then(Filter::from_digit) {
                    self.set_filter(f, cx);
                }
            }
            // ⌘K: actions menu, reserved (not built yet).
            "k" if m.platform => {}
            // ⌘W, ⌘Q, ⌘, reach the window_keys bindings; editing keys go to the field.
            key => {
                let edit = self.edit.handle(key, k.key_char.as_deref(), m.into(), || {
                    cx.read_from_clipboard().and_then(|c| c.text())
                });
                match edit {
                    Edit::Unhandled => return,
                    Edit::Copy(t) => cx.write_to_clipboard(ClipboardItem::new_string(t)),
                    Edit::Cut(t) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(t));
                        self.set_query(self.edit.text().to_owned(), cx);
                    }
                    Edit::Changed => self.set_query(self.edit.text().to_owned(), cx),
                    Edit::Moved => {}
                }
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    // ---------------------------------------------------------------- drawing

    fn search_bar(&self, t: &Theme, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let c = t.colors;
        let focused = self.focus.is_focused(window);
        let empty = self.query.is_empty();
        let chord = shell::hotkey_label(HOTKEY_ID, cx).unwrap_or_else(|| "⌘Space".to_owned());
        div()
            .flex()
            .items_center()
            .gap(space::MD)
            .px(space::LG)
            .py(space::MD)
            .bg(c.surface_container_low)
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .flex_none()
                    .size(tokens::LOGO_TILE)
                    .rounded(radius::MD)
                    .bg(c.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("kestrel", tokens::LOGO_ICON, c.on_accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(icon("search", tokens::SEARCH_ICON, c.on_surface_variant))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .t_body_md()
                            // Static caret: no blink timer, so an idle open window costs no
                            // frames.
                            .when(!empty || focused, |d| {
                                d.text_color(c.on_surface).child(
                                    self.edit.view(
                                        focused,
                                        selection_color(c.accent),
                                        div()
                                            .flex_none()
                                            .w(tokens::CARET_W)
                                            .h(tokens::CARET_H)
                                            .bg(c.primary),
                                    ),
                                )
                            })
                            .when(empty, |d| {
                                d.child(
                                    div()
                                        .pl(space::XS)
                                        .truncate()
                                        .text_color(c.on_surface_variant)
                                        .child("Search apps, files, folders, or Kestrel commands…"),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::XS)
                    .child(keycap(t, chord))
                    .child(keycap(t, "Esc")),
            )
    }

    fn chips(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let status = match service::state(cx) {
            Some(IndexState::Ready) => "Instant Index",
            Some(IndexState::Building) => "Indexing…",
            Some(IndexState::Opening) | None => "Opening index…",
            Some(IndexState::Failed(_)) => "Index unavailable",
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::LG)
            .py(space::SM)
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(div().flex().items_center().gap(space::XS).children(
                Filter::ALL.into_iter().map(|f| {
                    let active = f == self.filter;
                    div()
                        .id(("launcher-chip", f.index()))
                        .px(space::MD)
                        .py(tokens::CHIP_PAD_Y)
                        .rounded_full()
                        .t_label_sm()
                        .cursor_pointer()
                        .when(active, |d| d.bg(c.accent).text_color(c.on_accent))
                        .when(!active, |d| {
                            d.bg(c.surface_container)
                                .text_color(c.on_surface_variant)
                                .hover(|s| s.text_color(c.on_surface))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.set_filter(f, cx)))
                        .child(f.label())
                }),
            ))
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .child(status),
            )
    }

    fn list(&mut self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let frame = div()
            .id("launcher-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(space::SM)
            .flex()
            .flex_col()
            .gap(space::XS);
        if self.rows.is_empty() {
            let building = matches!(
                service::state(cx),
                Some(IndexState::Building | IndexState::Opening)
            );
            let text = match (self.query.trim().is_empty(), building) {
                (true, true) => {
                    "Indexing your files… apps and Kestrel commands are searchable now.".to_owned()
                }
                (true, false) => "Type to search apps, files, folders and Kestrel commands.".into(),
                (false, _) if self.pending.is_some() => String::new(),
                (false, true) => format!(
                    "No matches for “{}” yet: files are still being indexed.",
                    self.query.trim()
                ),
                (false, false) => format!("No matches for “{}”", self.query.trim()),
            };
            return frame.child(
                div()
                    .p(space::LG)
                    .flex()
                    .justify_center()
                    .child(muted(t, text).text_color(c.on_surface_variant)),
            );
        }
        let selected_row = results::row_of_item(&self.rows, self.selected);
        let mut item = 0usize;
        let mut children = Vec::with_capacity(self.rows.len());
        for (ix, row) in self.rows.clone().into_iter().enumerate() {
            let el = match row {
                Row::Header(section) => header(t, section).into_any_element(),
                Row::Hit(i) => {
                    let n = item;
                    item += 1;
                    self.hit_row(t, ix, i, n, selected_row == Some(ix), cx)
                        .into_any_element()
                }
                Row::Command(i) => {
                    let n = item;
                    item += 1;
                    self.command_row(t, ix, i, n, selected_row == Some(ix), cx)
                        .into_any_element()
                }
            };
            children.push(el);
        }
        frame.children(children)
    }

    fn hit_row(
        &self,
        t: &Theme,
        ix: usize,
        hit_ix: usize,
        item: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let Some(out) = self.output.as_ref() else {
            return row_frame(t, ix, selected);
        };
        let hit = &out.hits[hit_ix];
        let location = results::tilde(&hit.path, &self.home);
        let (tile, subtitle, hint): (gpui::AnyElement, String, String) = match hit.kind {
            HitKind::App => {
                let running = out.bundle_ids[hit_ix]
                    .as_ref()
                    .is_some_and(|id| self.running.contains(id));
                let entity = cx.entity().downgrade();
                let image = crate::icons::app_icon(
                    &hit.path,
                    move |cx| {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    },
                    cx,
                );
                let tile = match image {
                    Some(image) => img(image)
                        .size(tokens::TILE)
                        .flex_none()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => tile(t, "app-window", c.on_surface_variant).into_any_element(),
                };
                let subtitle = if running {
                    format!("{location} · Running")
                } else {
                    location
                };
                let hint = if selected && running {
                    "Switch ↵"
                } else {
                    "Application"
                };
                (tile, subtitle, hint.to_owned())
            }
            HitKind::Folder => (
                tile(t, "folder", c.action).into_any_element(),
                format!("{location} · Folder"),
                "⌘↵ Reveal".to_owned(),
            ),
            HitKind::Bundle => (
                tile(t, "package", c.on_surface_variant).into_any_element(),
                format!("{location} · Package"),
                "⌘↵ Reveal".to_owned(),
            ),
            HitKind::File => (
                tile(t, "file", c.on_surface_variant).into_any_element(),
                match out.sizes[hit_ix] {
                    Some(bytes) => format!("{location} · {}", results::size_label(bytes)),
                    None => location,
                },
                "File".to_owned(),
            ),
        };
        row_frame(t, ix, selected)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = item;
                this.activate(item, false, window, cx)
            }))
            .child(row_body(t, tile, hit.name.clone().into(), subtitle.into()))
            .child(hint_el(t, hint, selected))
    }

    fn command_row(
        &self,
        t: &Theme,
        ix: usize,
        cmd_ix: usize,
        item: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let cmd = &self.commands[cmd_ix];
        let hint = shell::hotkey_label(cmd.id, cx).unwrap_or_else(|| "Command".to_owned());
        row_frame(t, ix, selected)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = item;
                this.activate(item, false, window, cx)
            }))
            .child(row_body(
                t,
                tile(t, cmd.icon, c.action).into_any_element(),
                cmd.title.clone(),
                cmd.subtitle.clone(),
            ))
            .child(hint_el(t, hint, selected))
    }

    fn footer(&self, t: &Theme) -> impl IntoElement + use<> {
        let c = t.colors;
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::LG)
            .py(space::SM)
            .bg(c.surface_container_low)
            .border_t(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .t_mono_sm()
                    .text_color(c.on_surface_variant)
                    .child("↵ Open · ⌘↵ Reveal · ⌘K Actions"),
            )
            .children(self.telemetry.clone())
    }
}

/// "Desktop, Documents and Downloads aren't searched yet" with a button that turns them on.
/// They are off by default so the launcher never triggers permission prompts by itself;
/// clicking here is when macOS asks (ADR-0073).
fn folder_hint(t: &Theme, cx: &App) -> Option<impl IntoElement + use<>> {
    if !crate::launcher_settings(cx).wants_folder_hint() {
        return None;
    }
    let c = t.colors;
    Some(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::LG)
            .py(space::SM)
            .bg(c.surface_container)
            .border_t(HAIRLINE)
            .border_color(c.outline_variant)
            .child(muted(
                t,
                "Desktop, Documents and Downloads aren't searched yet.",
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        button(
                            t,
                            "launcher-folders-later",
                            "Not now",
                            ButtonKind::Secondary,
                        )
                        .on_click(|_, _, cx| {
                            crate::set_launcher_settings(cx, |s| s.folder_hint_dismissed = true)
                        }),
                    )
                    .child(
                        button(t, "launcher-folders-on", "Search them", ButtonKind::Primary)
                            .on_click(|_, _, cx| {
                                crate::set_launcher_settings(cx, |s| {
                                    for p in crate::config::COMMON {
                                        s.set(p, true);
                                    }
                                })
                            }),
                    ),
            ),
    )
}

/// The window is going away: forget its handle and start the idle-trim timer.
fn forget(window: &Window, cx: &mut App) {
    let state = cx.default_global::<WindowState>();
    if state
        .window
        .is_some_and(|w| gpui::AnyWindowHandle::from(w) == window.window_handle())
    {
        state.window = None;
    }
    service::window_closed(cx);
}

/// Kestrel commands matching `query`, best first (none for an empty query).
fn matching_commands(query: &str, cx: &App) -> Vec<Command> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let q = PreparedQuery::new(query);
    let mut scored: Vec<(i32, Command)> = shell::commands(cx)
        .into_iter()
        .filter(|c| !c.id.starts_with(ID))
        .filter_map(|c| q.score(&c.haystack()).map(|m| (m.score, c)))
        .collect();
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    scored
        .into_iter()
        .take(MAX_COMMANDS)
        .map(|(_, c)| c)
        .collect()
}

fn header(t: &Theme, section: Section) -> impl IntoElement {
    div()
        .px(space::MD)
        .pt(space::XS)
        .t_label_sm()
        .text_color(t.colors.on_surface_variant)
        .child(section.title())
}

fn row_frame(t: &Theme, ix: usize, selected: bool) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(("launcher-row", ix))
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .px(space::MD)
        .py(space::SM)
        .rounded(radius::LG)
        .border(HAIRLINE)
        .cursor_pointer()
        .when(selected, |d| {
            d.bg(c.surface_container).border_color(c.action)
        })
        .when(!selected, |d| {
            d.border_color(gpui::transparent_black())
                .hover(|s| s.bg(c.surface_container_low))
        })
}

fn tile(t: &Theme, name: &str, color: gpui::Hsla) -> gpui::Div {
    div()
        .flex_none()
        .size(tokens::TILE)
        .rounded(radius::MD)
        .bg(t.colors.surface_container)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, tokens::TILE_ICON, color))
}

fn row_body(
    t: &Theme,
    tile: gpui::AnyElement,
    title: SharedString,
    subtitle: SharedString,
) -> impl IntoElement {
    let c = t.colors;
    div()
        .flex()
        .items_center()
        .gap(space::MD)
        .min_w_0()
        .child(tile)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .t_label_lg()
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

/// Right-hand hint; the selected row's is an accent badge.
fn hint_el(t: &Theme, text: String, selected: bool) -> impl IntoElement {
    let c = t.colors;
    div()
        .flex_none()
        .t_mono_sm()
        .when(selected, |d| {
            d.px(space::SM)
                .py(tokens::CHIP_PAD_Y)
                .rounded(radius::SM)
                .bg(c.accent)
                .text_color(c.on_accent)
        })
        .when(!selected, |d| d.text_color(c.on_surface_variant))
        .child(text)
}

impl Focusable for Launcher {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = kestrel_ui::RenderTimer::start("launcher");
        let t = Theme::get(cx);
        let c = t.colors;
        let search = self.search_bar(&t, window, cx);
        let chips = self.chips(&t, cx);
        let list = self.list(&t, cx);
        div()
            .id("launcher")
            .track_focus(&self.focus)
            // ⌘W/⌘Q/⌘, (window_keys); ⌘W closes like Esc.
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
            .overflow_hidden()
            .rounded(radius::XL)
            .border(HAIRLINE)
            .border_color(c.outline_variant)
            .bg(c.surface)
            .text_color(c.on_surface)
            .t_body_md()
            .child(search)
            .child(chips)
            .child(list)
            .children(folder_hint(&t, cx))
            .child(self.footer(&t))
    }
}
