//! Services the app shell provides to modules without modules depending on the app:
//! paste into the previously focused app, open settings, close the popover, flush
//! module data on quit, and the native view of a GPUI window for platform overlay tweaks.

use gpui::{AnyView, App, Global, Task, Window};
use kestrel_platform::{AppInfo, input};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::rc::Rc;
use std::time::Duration;

type OpenSettingsFn = Rc<dyn Fn(Option<&'static str>, &mut App)>;
type AppFn = Rc<dyn Fn(&mut App)>;
type CommandsFn = Rc<dyn Fn(&App) -> Vec<crate::Command>>;
type TelemetryFn = Rc<dyn Fn(&mut Window, &mut App) -> Option<AnyView>>;

/// Installed by `kestrel-app` at startup.
#[derive(Clone)]
pub struct ShellHooks {
    pub open_settings: OpenSettingsFn,
    pub close_popover: AppFn,
    pub toggle_popover: AppFn,
    /// Every runnable command (enabled modules' plus the shell's), as unified search
    /// lists them.
    pub commands: CommandsFn,
    /// The live "CPU · RAM" readout for a window's footer (`None` when the user turned
    /// telemetry off). Ticks only while that window is focused (ADR-0048).
    pub telemetry: TelemetryFn,
    /// Register global shortcuts again (e.g. after the user freed one in System Settings).
    pub sync_hotkeys: AppFn,
}
impl Global for ShellHooks {}

/// Every command available right now (what the popover's unified search lists).
pub fn commands(cx: &App) -> Vec<crate::Command> {
    cx.try_global::<ShellHooks>()
        .map(|h| (h.commands)(cx))
        .unwrap_or_default()
}

/// "0.2% CPU · 11 MB RAM" view for a footer, or `None` (telemetry off, or no shell).
pub fn telemetry_view(window: &mut Window, cx: &mut App) -> Option<AnyView> {
    let hook = cx.try_global::<ShellHooks>()?.telemetry.clone();
    hook(window, cx)
}

pub fn sync_hotkeys(cx: &mut App) {
    if let Some(h) = cx.try_global::<ShellHooks>().cloned() {
        (h.sync_hotkeys)(cx)
    }
}

/// The app that was frontmost before Kestrel took focus (paste target).
#[derive(Default)]
pub struct PreviousApp(pub Option<AppInfo>);
impl Global for PreviousApp {}

/// Call right before Kestrel activates itself.
pub fn remember_frontmost(cx: &mut App) {
    let current = input::frontmost_app().filter(|a| a.pid != std::process::id() as i32);
    if current.is_some() {
        cx.set_global(PreviousApp(current));
    }
}

pub fn previous_app(cx: &App) -> Option<AppInfo> {
    cx.try_global::<PreviousApp>().and_then(|p| p.0.clone())
}

pub fn open_settings(pane: Option<&'static str>, cx: &mut App) {
    if let Some(h) = cx.try_global::<ShellHooks>().cloned() {
        (h.open_settings)(pane, cx)
    }
}

pub fn close_popover(cx: &mut App) {
    if let Some(h) = cx.try_global::<ShellHooks>().cloned() {
        (h.close_popover)(cx)
    }
}

pub fn toggle_popover(cx: &mut App) {
    if let Some(h) = cx.try_global::<ShellHooks>().cloned() {
        (h.toggle_popover)(cx)
    }
}

/// How the pasted text should be treated by clipboard history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteMode {
    /// Leave the text on the clipboard afterwards (normal copy semantics).
    Keep,
    /// Restore the previous clipboard ~300 ms after pasting, if it was plain text and
    /// nothing else has been copied since.
    Restore,
}

/// Why an automatic ⌘V was not sent. The written content stays on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// No app to paste into is known.
    NoTarget,
    /// The target did not come to the front, or another app took focus meanwhile.
    TargetNotFrontmost,
    /// Something else was copied after our write: pasting would insert that instead.
    ClipboardChanged,
    /// Posting the keystroke failed (usually missing Accessibility permission).
    Platform(String),
}

impl std::fmt::Display for PasteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoTarget => f.write_str("no app to paste into"),
            Self::TargetNotFrontmost => f.write_str("the target app is not frontmost"),
            Self::ClipboardChanged => f.write_str("the clipboard changed before pasting"),
            Self::Platform(e) => f.write_str(e),
        }
    }
}

/// How long to wait for the target to become frontmost before giving up.
const ACTIVATE_TIMEOUT: Duration = Duration::from_millis(600);
const ACTIVATE_POLL: Duration = Duration::from_millis(30);
/// Settle time after activation so the target's window is key when ⌘V arrives.
const KEY_SETTLE: Duration = Duration::from_millis(90);

/// Bring `target` to the front and post ⌘V, after the caller wrote to the clipboard
/// (`written` is the change count that write returned). Immediately before posting it
/// checks that `target` is the frontmost app and the clipboard still holds our write;
/// otherwise nothing is posted (ADR-0057). Every Kestrel paste goes through here.
pub fn paste_written(
    written: isize,
    target: Option<AppInfo>,
    cx: &mut App,
) -> Task<Result<(), PasteError>> {
    let Some(target) = target else {
        return Task::ready(Err(PasteError::NoTarget));
    };
    input::activate_app(target.pid);
    cx.spawn(async move |cx| {
        let timer = |d| cx.background_executor().timer(d);
        timer(KEY_SETTLE).await;
        let started = std::time::Instant::now();
        while front_pid() != Some(target.pid) && started.elapsed() < ACTIVATE_TIMEOUT {
            timer(ACTIVATE_POLL).await;
        }
        check_paste(
            target.pid,
            front_pid(),
            written,
            input::pasteboard_change_count(),
        )?;
        input::post_paste().map_err(|e| PasteError::Platform(e.0))
    })
}

fn front_pid() -> Option<i32> {
    input::frontmost_app().map(|a| a.pid)
}

/// The last gate before ⌘V: right app in front, clipboard unchanged since our write.
fn check_paste(
    target: i32,
    front: Option<i32>,
    written: isize,
    now: isize,
) -> Result<(), PasteError> {
    if front != Some(target) {
        return Err(PasteError::TargetNotFrontmost);
    }
    if now != written {
        return Err(PasteError::ClipboardChanged);
    }
    Ok(())
}

/// Paste `text` into the previously focused app: write it (marked as Kestrel's own so
/// history does not record a duplicate), re-activate that app, then post ⌘V through
/// [`paste_written`] (which refuses if focus or the clipboard changed meanwhile; the
/// text then stays copied).
///
/// Restore mode only puts back plain text (≤ 1 MB). Anything richer (images, files, rich
/// text, concealed items) is left alone rather than restored lossily, and the restore
/// is skipped if the clipboard changed again after our write.
pub fn paste_text(text: String, mode: PasteMode, cx: &mut App) {
    let target = previous_app(cx);
    let previous_text = (mode == PasteMode::Restore)
        .then(|| kestrel_platform::clipboard::plain_text(1 << 20))
        .flatten();
    let written = input::write_text(&text, true);
    let paste = paste_written(written, target, cx);
    cx.spawn(async move |cx| {
        if let Err(err) = paste.await {
            log::warn!("paste: {err}; text left on the clipboard");
            return;
        }
        if let Some(prev) = previous_text {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            if should_restore(written, input::pasteboard_change_count()) {
                input::write_text(&prev, true);
            }
        }
    })
    .detach();
}

/// Restore only if the clipboard still holds what we wrote (the user did not copy
/// something else in the meantime).
pub fn should_restore(written: isize, now: isize) -> bool {
    written == now
}

// ---------------------------------------------------------------- quit flush

type FlushFn = Rc<dyn Fn(&mut App) -> Task<()>>;

/// Work modules must finish before the process exits (queued disk writes).
#[derive(Default)]
struct QuitFlushers(Vec<(&'static str, FlushFn)>);
impl Global for QuitFlushers {}

/// Register (or replace, by `id`) a flush that runs when the app quits. The returned
/// task should complete once the module's pending writes are durable.
pub fn on_quit_flush(
    id: &'static str,
    flush: impl Fn(&mut App) -> Task<()> + 'static,
    cx: &mut App,
) {
    let list = &mut cx.default_global::<QuitFlushers>().0;
    list.retain(|(k, _)| *k != id);
    list.push((id, Rc::new(flush)));
}

/// Quit because the user asked to: modules drop state they would otherwise restore at
/// the next launch, then the app quits (ADR-0066). Update relaunches and logouts quit
/// through `App::quit` directly and keep that state.
pub fn quit_by_user(cx: &mut App) {
    for module in crate::ModuleRegistry::enabled(cx) {
        module.quit_requested(cx);
    }
    cx.quit();
}

/// Start every registered flush; the future completes when all have. The shell awaits
/// it from `on_app_quit` (GPUI bounds quit handlers by its shutdown timeout).
pub fn flush_for_quit(cx: &mut App) -> impl std::future::Future<Output = ()> + use<> {
    let flushers: Vec<FlushFn> = cx
        .try_global::<QuitFlushers>()
        .map(|f| f.0.iter().map(|(_, f)| f.clone()).collect())
        .unwrap_or_default();
    let tasks: Vec<Task<()>> = flushers.iter().map(|f| f(cx)).collect();
    async move {
        for t in tasks {
            t.await;
        }
    }
}

/// The AppKit `NSView*` (or platform equivalent) behind a GPUI window.
pub fn native_view(window: &Window) -> Option<*mut std::ffi::c_void> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr()),
        _ => None,
    }
}

/// Current label of each registered hotkey id (e.g. "clipboard.quick_paste" → "⇧⌘V"),
/// published by the shell so cards can show the user's actual binding.
#[derive(Default)]
pub struct HotkeyLabels(pub std::collections::BTreeMap<&'static str, String>);
impl Global for HotkeyLabels {}

pub fn hotkey_label(id: &str, cx: &App) -> Option<String> {
    cx.try_global::<HotkeyLabels>()?.0.get(id).cloned()
}

/// Why a registered hotkey id could not be bound (e.g. "⌘Space is already used by
/// another app"), published by the shell after every registration pass.
#[derive(Default)]
pub struct HotkeyErrors(pub std::collections::BTreeMap<&'static str, String>);
impl Global for HotkeyErrors {}

pub fn hotkey_error(id: &str, cx: &App) -> Option<String> {
    cx.try_global::<HotkeyErrors>()?.0.get(id).cloned()
}

/// Short-lived global shortcuts (e.g. Esc while dictating). Ids live above the range the
/// shell uses for registered module hotkeys.
#[derive(Default)]
pub struct TransientHotkeys {
    next: u32,
    pub handlers: std::collections::BTreeMap<u32, AppFn>,
}
impl Global for TransientHotkeys {}

pub const TRANSIENT_HOTKEY_BASE: u32 = 10_000;

/// Grab `chord` (e.g. "escape") globally until [`release_hotkey`]. Returns the id, or
/// `None` if another app owns it.
pub fn grab_hotkey(chord: &str, run: impl Fn(&mut App) + 'static, cx: &mut App) -> Option<u32> {
    let chord = kestrel_platform::Chord::parse(chord)?;
    let state = cx.default_global::<TransientHotkeys>();
    state.next = state.next.wrapping_add(1) % 10_000;
    let id = TRANSIENT_HOTKEY_BASE + state.next;
    if let Err(err) = kestrel_platform::hotkeys::register(id, &chord) {
        log::warn!("transient hotkey {}: {err}", chord.label());
        return None;
    }
    cx.default_global::<TransientHotkeys>()
        .handlers
        .insert(id, Rc::new(run));
    Some(id)
}

pub fn release_hotkey(id: u32, cx: &mut App) {
    kestrel_platform::hotkeys::unregister(id);
    if cx.has_global::<TransientHotkeys>() {
        cx.global_mut::<TransientHotkeys>().handlers.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_only_when_clipboard_unchanged() {
        assert!(should_restore(41, 41));
        assert!(!should_restore(41, 42));
    }

    #[test]
    fn paste_only_into_frontmost_target_with_our_clipboard() {
        assert_eq!(check_paste(7, Some(7), 41, 41), Ok(()));
        assert_eq!(
            check_paste(7, Some(8), 41, 41),
            Err(PasteError::TargetNotFrontmost)
        );
        assert_eq!(
            check_paste(7, None, 41, 41),
            Err(PasteError::TargetNotFrontmost)
        );
        assert_eq!(
            check_paste(7, Some(7), 41, 42),
            Err(PasteError::ClipboardChanged)
        );
    }
}
