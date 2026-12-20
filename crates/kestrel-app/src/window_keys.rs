//! ⌘W, ⌘Q and ⌘, for every Kestrel window (settings, onboarding, popover, annotator,
//! pins). An accessory app has no menu bar, so AppKit provides none of these.
//!
//! Quit and Open Settings are handled here, app-wide. [`CloseWindow`] must be handled by
//! each window's view: while an action is dispatched its window is checked out of the
//! app, so an app-level handler cannot reach (and close) it.

use crate::{popover, settings_window};
use gpui::{App, KeyBinding};
use kestrel_ui::actions::{CloseWindow, OpenSettings, Quit};

/// Where the bindings apply: inside a Kestrel window, unless a shortcut is being recorded.
const PREDICATE: &str = "KestrelWindow && !KestrelRecording";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-w", CloseWindow, Some(PREDICATE)),
        KeyBinding::new("cmd-q", Quit, Some(PREDICATE)),
        KeyBinding::new("cmd-,", OpenSettings, Some(PREDICATE)),
    ]);
    cx.on_action(|_: &Quit, cx| kestrel_module_api::shell::quit_by_user(cx));
    cx.on_action(|_: &OpenSettings, cx| {
        popover::close(cx);
        settings_window::open(None, cx);
    });
}

#[cfg(test)]
mod tests {
    use gpui::{KeyBindingContextPredicate, KeyContext};

    #[test]
    fn bindings_apply_in_kestrel_windows_except_while_recording() {
        let p = KeyBindingContextPredicate::parse(super::PREDICATE).unwrap();
        let window = KeyContext::parse(kestrel_ui::actions::CONTEXT).unwrap();
        let recording = KeyContext::parse(&format!(
            "{} {}",
            kestrel_ui::actions::CONTEXT,
            kestrel_ui::actions::RECORDING
        ))
        .unwrap();
        assert!(p.eval(std::slice::from_ref(&window)));
        assert!(!p.eval(&[window.clone(), recording]));
        assert!(!p.eval(&[]));
    }
}
