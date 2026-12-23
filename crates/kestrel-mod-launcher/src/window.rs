//! The ⌘Space launcher window (design: `KestrelSpotlightLauncher`, ADR-0073).
//!
//! Created on open and destroyed on close like the popover (ADR-0012): a borderless
//! pop-up panel centred horizontally in the upper third of the display under the mouse
//! pointer, closed by Esc, a result being opened, or clicking elsewhere. Typing searches
//! on a background thread; each keystroke cancels the previous query.

use crate::results::{self, Action, CAPS, Filter, Row, Section};
use crate::service::{self, IndexState, SearchOutput};
use crate::{HitKind, ID};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, DisplayId, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, img,
    point, prelude::FluentBuilder, px, size,
};
use kestrel_core::PreparedQuery;
use kestrel_module_api::{Command, shell};
use kestrel_ui::components::{
    action_bar, bar_action, icon_tile, muted, panel, search_header, shortcut,
};
use kestrel_ui::line_edit::{Edit, LineEdit};
use kestrel_ui::theme::{HAIRLINE, chrome, launcher as tokens, radius, space};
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
/// Commands offered before anything is typed, below the most used items (ADR-0075).
const SUGGESTED: [&str; 6] = [
    "awake.stop",
    "awake.start_indefinite",
    "capture.area",
    "capture.ocr",
    "voice.start",
    "clipboard.open",
];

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
    let win = size(px(tokens::WIDTH), px(height(false, cx)));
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

/// Small until something is typed: it covers less of the user's work, and the short list
/// of suggestions looks deliberate rather than empty.
fn height(grown: bool, cx: &App) -> f32 {
    let list = if grown {
        tokens::HEIGHT
    } else {
        tokens::COMPACT
    };
    let hint = if crate::launcher_settings(cx).wants_folder_hint() {
        tokens::HINT_H
    } else {
        0.
    };
    list + hint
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
    /// Bundle ids of running apps, sampled when the window opens.
    running: HashSet<String>,
    home: PathBuf,
    /// Highlighted line of the open ⌘K actions menu.
    actions: Option<usize>,
    /// The window has grown to its full height (it does so once, on the first key).
    grown: bool,
    /// The height last asked for.
    height: f32,
}

impl Launcher {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        shell::glass_panel(window, radius::PANEL, Theme::get(cx).is_dark);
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
            running: kestrel_platform::input::running_bundle_ids()
                .into_iter()
                .collect(),
            home: service::home(),
            actions: None,
            grown: false,
            height: height(false, cx),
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
        // The rows change under it, so an open menu would act on something else.
        self.actions = None;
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

    /// The selected row, if any.
    fn current(&self) -> Option<Row> {
        results::row_of_item(&self.rows, self.selected).map(|r| self.rows[r])
    }

    /// What can be done with the selected row; the first is what ↵ does.
    fn available(&self) -> &'static [Action] {
        self.current().map_or(&[], Action::of)
    }

    /// Run `action` on the selected row and close.
    fn perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.available().contains(&action) {
            return;
        }
        match self.current() {
            Some(Row::Hit(i)) => {
                let Some(hit) = self.output.as_ref().and_then(|o| o.hits.get(i)).cloned() else {
                    return;
                };
                self.close(window, cx);
                log::info!("launcher: {action:?} on a {:?} result", hit.kind);
                match action {
                    Action::Open | Action::Run => {
                        service::record_open(hit.path.clone(), cx);
                        cx.background_spawn(async move {
                            if let Err(e) = kestrel_platform::fsindex::open(&hit.path) {
                                log::warn!("launcher: {e}");
                            }
                        })
                        .detach();
                    }
                    Action::Reveal => cx
                        .background_spawn(async move {
                            kestrel_platform::fsindex::reveal(&hit.path);
                        })
                        .detach(),
                    Action::CopyPath => cx.write_to_clipboard(ClipboardItem::new_string(
                        hit.path.display().to_string(),
                    )),
                    Action::CopyName => cx.write_to_clipboard(ClipboardItem::new_string(hit.name)),
                }
            }
            Some(Row::Command(i)) => {
                let Some(cmd) = self.commands.get(i).cloned() else {
                    return;
                };
                self.close(window, cx);
                log::info!("launcher: ran a Kestrel command");
                (cmd.run)(window, cx);
            }
            Some(Row::Header(_)) | None => {}
        }
    }

    /// ↵ on the selected row.
    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(&action) = self.available().first() {
            self.perform(action, window, cx);
        }
    }

    fn toggle_actions(&mut self, cx: &mut Context<Self>) {
        self.actions = match self.actions {
            None if !self.available().is_empty() => Some(0),
            _ => None,
        };
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        let key = k.key.as_str();
        // Shortcuts that work with the actions menu open or closed.
        match key {
            "k" if m.platform => {
                self.toggle_actions(cx);
                return cx.stop_propagation();
            }
            "enter" if m.platform => {
                cx.stop_propagation();
                return self.perform(Action::Reveal, window, cx);
            }
            "c" if m.platform && m.shift => {
                cx.stop_propagation();
                return self.perform(Action::CopyPath, window, cx);
            }
            _ => {}
        }
        // The open menu takes the keyboard, except ⌘ keys (⌘W, ⌘Q, ⌘,).
        if let Some(at) = self.actions {
            if m.platform {
                return;
            }
            let list = self.available();
            match key {
                "up" => self.actions = Some(results::step(at, false, list.len())),
                "down" => self.actions = Some(results::step(at, true, list.len())),
                "enter" => {
                    if let Some(&action) = list.get(at) {
                        self.perform(action, window, cx);
                    }
                }
                "escape" => self.actions = None,
                _ => {}
            }
            cx.stop_propagation();
            return cx.notify();
        }
        match key {
            "escape" => return self.close(window, cx),
            "up" => self.move_selection(false, cx),
            "down" => self.move_selection(true, cx),
            "enter" => return self.activate(window, cx),
            "tab" => self.set_filter(self.filter.cycle(m.shift), cx),
            key if m.platform && matches!(key, "1" | "2" | "3" | "4") => {
                if let Some(f) = key.parse().ok().and_then(Filter::from_digit) {
                    self.set_filter(f, cx);
                }
            }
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

    /// Index state (only while it is not ready) and the scope Tab cycles through.
    fn scope(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = t.colors;
        let status = match service::state(cx) {
            Some(IndexState::Ready) => None,
            Some(IndexState::Building) => Some("Indexing files…"),
            Some(IndexState::Opening) | None => Some("Opening index…"),
            Some(IndexState::Failed(_)) => Some("Index unavailable"),
        };
        div()
            .flex()
            .items_center()
            .gap(space::SM)
            .min_w_0()
            .child(
                bar_action(
                    t,
                    "launcher-scope",
                    self.filter.label(),
                    "Tab",
                    self.filter != Filter::All,
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_filter(this.filter.cycle(false), cx)),
                ),
            )
            .children(status.map(|s| div().t_body_sm().text_color(c.on_surface_variant).child(s)))
    }

    fn list(&mut self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let frame = div()
            .id("launcher-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(space::SM)
            .flex()
            .flex_col();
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
                    .child(muted(t, text)),
            );
        }
        let selected_row = results::row_of_item(&self.rows, self.selected);
        let mut item = 0usize;
        let mut children = Vec::with_capacity(self.rows.len());
        for (ix, row) in self.rows.clone().into_iter().enumerate() {
            let el = match row {
                Row::Header(Section::Commands) if self.query.trim().is_empty() => {
                    header(t, "Suggestions").into_any_element()
                }
                Row::Header(section) => header(t, section.title()).into_any_element(),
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
        let Some(out) = self.output.as_ref() else {
            return row_frame(t, ix, selected);
        };
        let hit = &out.hits[hit_ix];
        let location = hit
            .path
            .parent()
            .map(|p| results::tilde(p, &self.home))
            .unwrap_or_default();
        // The Mac's own icon for every item: it says what kind of thing this is.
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
                .size(px(tokens::TILE))
                .flex_none()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => icon_tile(
                t,
                match hit.kind {
                    HitKind::App => "app-window",
                    HitKind::Folder => "folder",
                    HitKind::Bundle => "package",
                    HitKind::File => "file",
                },
                tokens::TILE,
            )
            .into_any_element(),
        };
        let running = out.bundle_ids[hit_ix]
            .as_ref()
            .is_some_and(|id| self.running.contains(id));
        // Apps sit in a handful of well-known folders: their location is noise.
        let detail = match (hit.kind, running) {
            (HitKind::App, true) => "Running".to_owned(),
            (HitKind::App, false) => String::new(),
            _ => location,
        };
        row_frame(t, ix, selected)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = item;
                this.activate(window, cx)
            }))
            .child(row_body(
                t,
                tile,
                hit.name.clone().into(),
                detail.into(),
                selected,
            ))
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
        let cmd = &self.commands[cmd_ix];
        let hint = shell::hotkey_label(cmd.id, cx).map(|keys| shortcut(t, keys));
        row_frame(t, ix, selected)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = item;
                this.activate(window, cx)
            }))
            .child(row_body(
                t,
                icon_tile(t, cmd.icon, tokens::TILE).into_any_element(),
                cmd.title.clone(),
                SharedString::default(),
                selected,
            ))
            .children(hint)
    }

    fn footer(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let main = self.available().first().copied();
        action_bar(t)
            .pl(space::SM)
            .child(self.scope(t, cx))
            .children(main.map(|a| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(
                        bar_action(t, "launcher-main", a.label(), a.keys(), true)
                            .on_click(cx.listener(|this, _, window, cx| this.activate(window, cx))),
                    )
                    .child(
                        bar_action(t, "launcher-actions", "Actions", "⌘K", false)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_actions(cx))),
                    )
            }))
    }

    /// The ⌘K menu, floating above the action bar.
    fn actions_menu(&self, t: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let at = self.actions?;
        let c = t.colors;
        let list = self.available();
        Some(
            div()
                .id("launcher-actions-menu")
                .occlude()
                .absolute()
                .right(space::SM)
                .bottom(chrome::BAR_H + space::SM)
                .w(tokens::ACTIONS_W)
                .p(space::XS)
                .flex()
                .flex_col()
                .rounded(radius::LG)
                .border(HAIRLINE)
                .border_color(c.outline_variant)
                .bg(c.raised)
                .shadow_lg()
                .children(list.iter().enumerate().map(|(i, &action)| {
                    div()
                        .id(("launcher-action", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(space::SM)
                        .py(px(7.))
                        .rounded(radius::MD)
                        .cursor_pointer()
                        .t_label_lg()
                        .text_color(c.on_surface)
                        .when(i == at, |d| d.bg(c.surface_container_high))
                        .hover(|s| s.bg(c.surface_container_high))
                        .on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.perform(action, window, cx)
                            }),
                        )
                        .child(action.label())
                        .child(shortcut(t, action.keys()))
                })),
        )
    }
}

/// "Desktop, Documents and Downloads aren't searched yet" with a button that turns them on.
/// They are off by default so the launcher never triggers permission prompts by itself;
/// clicking here is when macOS asks (ADR-0073).
fn folder_hint(t: &Theme, cx: &App) -> Option<impl IntoElement + use<>> {
    if !crate::launcher_settings(cx).wants_folder_hint() {
        return None;
    }
    Some(
        div()
            .h(px(tokens::HINT_H))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .pl(space::LG)
            .pr(space::SM)
            .child(muted(t, "Also search Desktop, Documents and Downloads?"))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(
                        bar_action(t, "launcher-folders-later", "Not Now", "", false).on_click(
                            |_, _, cx| {
                                crate::set_launcher_settings(cx, |s| s.folder_hint_dismissed = true)
                            },
                        ),
                    )
                    .child(
                        bar_action(t, "launcher-folders-on", "Turn On", "", true).on_click(
                            |_, _, cx| {
                                crate::set_launcher_settings(cx, |s| {
                                    for p in crate::config::COMMON {
                                        s.set(p, true);
                                    }
                                })
                            },
                        ),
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

/// Kestrel commands matching `query`, best first; a few suggestions for an empty query.
fn matching_commands(query: &str, cx: &App) -> Vec<Command> {
    if query.trim().is_empty() {
        let mut all = shell::commands(cx);
        all.retain(|c| SUGGESTED.contains(&c.id));
        all.sort_by_key(|c| SUGGESTED.iter().position(|id| *id == c.id));
        // While a session runs, offer to end it rather than to start another.
        if all.iter().any(|c| c.id == "awake.stop") {
            all.retain(|c| c.id != "awake.start_indefinite");
        }
        return all;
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

fn header(t: &Theme, title: &'static str) -> impl IntoElement {
    div()
        .px(space::SM)
        .pt(space::SM)
        .pb(space::XS)
        .t_label_sm()
        .text_color(t.colors.on_surface_variant)
        .child(title)
}

fn row_frame(t: &Theme, ix: usize, selected: bool) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(("launcher-row", ix))
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .px(space::SM)
        .py(px(7.))
        .rounded(radius::LG)
        .cursor_pointer()
        .when(selected, |d| d.bg(c.surface_container_high))
        .when(!selected, |d| d.hover(|s| s.bg(c.surface_container)))
}

/// Icon, name, and the location dimmed on the same line.
fn row_body(
    t: &Theme,
    tile: gpui::AnyElement,
    title: SharedString,
    detail: SharedString,
    selected: bool,
) -> impl IntoElement {
    let c = t.colors;
    div()
        .flex()
        .flex_1()
        .items_center()
        .gap(space::MD)
        .min_w_0()
        .child(tile)
        .child(
            div()
                .flex_none()
                .max_w(tokens::NAME_MAX)
                .t_label_lg()
                .text_color(c.on_surface)
                .truncate()
                .child(title),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                muted(t, detail)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    // Secondary text is too faint on the selection fill.
                    .when(selected, |d| d.text_color(c.on_surface)),
            )
        })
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
        // Grows once and stays: no jitter as results come and go.
        self.grown |= !self.query.is_empty();
        let wanted = height(self.grown, cx);
        if wanted != self.height {
            self.height = wanted;
            window.resize(size(px(tokens::WIDTH), px(wanted)));
        }
        let search = search_header(
            &t,
            &self.edit,
            self.focus.is_focused(window),
            "Search apps, files and commands…",
        );
        let list = self.list(&t, cx);
        let footer = self.footer(&t, cx);
        let menu = self.actions_menu(&t, cx);
        panel(&t)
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
            .child(search)
            .child(list)
            .children(folder_hint(&t, cx))
            .child(footer)
            .children(menu)
    }
}
