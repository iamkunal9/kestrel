//! Registers every module's global shortcuts plus the shell's own (⌥Space), honoring
//! user overrides in settings.json, and records conflicts for the settings UI.

use gpui::{App, Global};
use kestrel_module_api::{Hotkey, ModuleRegistry, settings};
use kestrel_platform::{Chord, HotkeyEvent, hotkeys};

pub struct Registered {
    pub hotkey: Hotkey,
    pub chord: Option<Chord>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct AppHotkeys {
    pub list: Vec<Registered>,
}
impl Global for AppHotkeys {}

fn shell_hotkeys() -> Vec<Hotkey> {
    vec![Hotkey::new(
        "app.toggle_popover",
        "Toggle Kestrel popover",
        "alt-space",
        kestrel_module_api::shell::toggle_popover,
    )]
}

/// Re-register everything (startup, module toggles, shortcut edits).
pub fn sync(cx: &mut App) {
    if let Some(old) = cx.try_global::<AppHotkeys>() {
        for i in 0..old.list.len() {
            hotkeys::unregister(i as u32);
        }
    }
    let s = settings(cx);
    let mut all = shell_hotkeys();
    for m in ModuleRegistry::enabled(cx) {
        all.extend(m.hotkeys());
    }
    let list: Vec<Registered> = all
        .into_iter()
        .enumerate()
        .map(|(i, hotkey)| {
            let text = s
                .hotkeys
                .get(hotkey.id)
                .map(String::as_str)
                .unwrap_or(hotkey.default_chord);
            if text.is_empty() {
                return Registered {
                    hotkey,
                    chord: None,
                    error: None,
                };
            }
            let Some(chord) = Chord::parse(text) else {
                return Registered {
                    hotkey,
                    chord: None,
                    error: Some(format!("invalid shortcut “{text}”")),
                };
            };
            let error = hotkeys::register(i as u32, &chord)
                .err()
                .map(|e| e.to_string());
            if let Some(e) = &error {
                log::warn!("hotkey {}: {e}", hotkey.id);
            }
            Registered {
                hotkey,
                chord: Some(chord),
                error,
            }
        })
        .collect();
    let labels = list
        .iter()
        .filter_map(|r: &Registered| r.chord.as_ref().map(|c| (r.hotkey.id, c.label())))
        .collect();
    cx.set_global(kestrel_module_api::shell::HotkeyLabels(labels));
    let errors = list
        .iter()
        .filter_map(|r: &Registered| r.error.clone().map(|e| (r.hotkey.id, e)))
        .collect();
    cx.set_global(kestrel_module_api::shell::HotkeyErrors(errors));
    cx.set_global(AppHotkeys { list });
}

pub fn dispatch(event: HotkeyEvent, cx: &mut App) {
    if !event.pressed {
        return;
    }
    if event.id >= kestrel_module_api::shell::TRANSIENT_HOTKEY_BASE {
        let run = cx
            .try_global::<kestrel_module_api::shell::TransientHotkeys>()
            .and_then(|t| t.handlers.get(&event.id).cloned());
        if let Some(run) = run {
            run(cx);
        }
        return;
    }
    let run = cx
        .try_global::<AppHotkeys>()
        .and_then(|h| h.list.get(event.id as usize))
        .map(|r| r.hotkey.run.clone());
    if let Some(run) = run {
        run(cx);
    }
}

/// What hotkey registration depends on: overrides and disabled modules.
pub fn fingerprint(cx: &App) -> (Vec<(String, String)>, Vec<String>) {
    match kestrel_module_api::settings_ref(cx) {
        Some(s) => (
            s.hotkeys
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            s.disabled_modules.clone(),
        ),
        None => Default::default(),
    }
}
