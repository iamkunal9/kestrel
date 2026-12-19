//! Services the app shell provides to modules without modules depending on the app:
//! paste into the previously focused app, open settings, close the popover, and the
//! native view of a GPUI window for platform overlay tweaks.

use gpui::{App, Global, Window};
use kestrel_platform::{AppInfo, input};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::rc::Rc;
use std::time::Duration;

type OpenSettingsFn = Rc<dyn Fn(Option<&'static str>, &mut App)>;
type AppFn = Rc<dyn Fn(&mut App)>;

/// Installed by `kestrel-app` at startup.
#[derive(Clone)]
pub struct ShellHooks {
    pub open_settings: OpenSettingsFn,
    pub close_popover: AppFn,
    pub toggle_popover: AppFn,
}
impl Global for ShellHooks {}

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

/// Paste `text` into the previously focused app: write it (marked as Kestrel's own so
/// history does not record a duplicate), re-activate that app, then post ⌘V.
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
    if let Some(app) = &target {
        input::activate_app(app.pid);
    }
    cx.spawn(async move |cx| {
        // Give the target app a moment to become key before the keystroke arrives.
        cx.background_executor()
            .timer(Duration::from_millis(90))
            .await;
        if let Err(err) = input::post_paste() {
            log::warn!("paste: {err}");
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
fn should_restore(written: isize, now: isize) -> bool {
    written == now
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
    #[test]
    fn restore_only_when_clipboard_unchanged() {
        assert!(super::should_restore(41, 41));
        assert!(!super::should_restore(41, 42));
    }
}
