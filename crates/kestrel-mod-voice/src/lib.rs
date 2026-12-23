//! Hold-fn voice dictation (Wispr Flow replacement; ADR-0016, ADR-0021, ADR-0032).
//!
//! Hold fn (or press the toggle shortcut) → the mic opens and a notch HUD shows live
//! levels → release → the clip is trimmed, transcribed by the chosen engine (Apple
//! on-device by default, the local tstt engine, or an OpenAI-compatible cloud) and
//! pasted at the cursor. Nothing runs while idle except the fn event tap.

mod cloud;
mod dictation;
mod dsp;
mod engine;
mod globe;
mod hud;
#[cfg(feature = "local")]
mod local;
mod models;
mod press;
mod settings;
mod view;

use gpui::{AnyElement, App, SharedString, Window};
use kestrel_core::{FeedItem, FeedKind};
use kestrel_module_api::{Command, Hotkey, Module, Permission, Tile};

pub use settings::{EngineKind, ID, VoiceSettings};

pub const TOGGLE_HOTKEY: &str = "voice.toggle";
pub const TOGGLE_DEFAULT: &str = "ctrl-alt-space";

#[derive(Default)]
pub struct VoiceModule;

const KEYWORDS: &[&str] = &[
    "dictate",
    "dictation",
    "voice",
    "speech",
    "transcribe",
    "wispr",
];

fn title_for(text: &str) -> String {
    const MAX: usize = 60;
    if text.chars().count() <= MAX {
        return text.to_owned();
    }
    let cut: String = text.chars().take(MAX).collect();
    format!("{}…", cut.trim_end())
}

impl Module for VoiceModule {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Voice"
    }
    fn settings_label(&self) -> &'static str {
        "Voice & Models"
    }
    fn icon(&self) -> &'static str {
        "mic"
    }

    fn activate(&self, cx: &mut App) {
        dictation::activate(cx);
        #[cfg(any(debug_assertions, feature = "dev-hooks"))]
        dictation::dev_hook(cx);
    }

    fn suspend(&self, cx: &mut App) {
        dictation::suspend(cx);
    }

    fn tiles(&self, cx: &App) -> Vec<Tile> {
        let live = dictation::is_listening(cx);
        vec![Tile {
            id: "voice-dictate",
            icon: "mic",
            label: if live { "Stop" } else { "Dictate" },
            live,
            run: |cx| {
                kestrel_module_api::shell::close_popover(cx);
                dictation::toggle(cx);
            },
        }]
    }

    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::pane_view(window, cx)
    }

    fn status(&self, cx: &App) -> Option<SharedString> {
        dictation::status_text(cx).map(|s| format!("Voice · {s}").into())
    }

    fn hotkeys(&self) -> Vec<Hotkey> {
        vec![Hotkey::new(
            TOGGLE_HOTKEY,
            "Start / stop dictation",
            TOGGLE_DEFAULT,
            dictation::toggle,
        )]
    }

    fn permissions(&self) -> &'static [Permission] {
        // Input Monitoring: listen-only fn tap; Accessibility: paste with ⌘V (and the
        // fn tap's fallback when Input Monitoring is not granted; ADR-0041).
        &[
            Permission::Microphone,
            Permission::InputMonitoring,
            Permission::Accessibility,
        ]
    }

    fn commands(&self, cx: &App) -> Vec<Command> {
        let listening = dictation::is_listening(cx);
        let mut cmds = vec![
            Command::new(
                "voice.start",
                if listening {
                    "Stop dictation"
                } else {
                    "Start dictation"
                },
                "mic",
                |_, cx| dictation::toggle(cx),
            )
            .subtitle("Voice")
            .keywords(KEYWORDS),
        ];
        if dictation::can_retry(cx) {
            cmds.push(
                Command::new("voice.retry", "Retry last dictation", "mic", |_, cx| {
                    dictation::retry(cx)
                })
                .subtitle("Voice · the failed recording is kept for a minute")
                .keywords(KEYWORDS),
            );
        }
        if let Some(last) = dictation::with_history(cx, |h| h.front().map(|d| d.text.clone())) {
            cmds.push(
                Command::new(
                    "voice.copy_last",
                    "Copy last dictation",
                    "clipboard",
                    |_, cx| dictation::copy_last(cx),
                )
                .subtitle(title_for(&last))
                .keywords(KEYWORDS),
            );
        }
        cmds
    }

    fn recent(&self, limit: usize, cx: &App) -> Vec<FeedItem> {
        dictation::with_history(cx, |h| {
            h.iter()
                .take(limit)
                .map(|d| FeedItem {
                    module: ID,
                    key: d.key,
                    kind: FeedKind::Voice,
                    icon: "mic",
                    title: title_for(&d.text),
                    subtitle: format!("Kestrel Voice · {} chars", d.text.chars().count()),
                    at: d.at,
                    pinned: false,
                })
                .collect()
        })
    }

    fn open_item(&self, key: u64, _window: &mut Window, cx: &mut App) {
        dictation::paste_again(key, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_transcripts_get_short_titles() {
        assert_eq!(title_for("short"), "short");
        let long = "word ".repeat(30);
        let t = title_for(&long);
        assert!(t.ends_with('…') && t.chars().count() <= 61);
    }
}
