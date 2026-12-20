//! `modules.voice` in settings.json (ADR-0015). The cloud API key is NOT here: it lives in
//! the Keychain (ADR-0032).

use gpui::App;
use kestrel_module_api::{settings, update_settings};
use serde::{Deserialize, Serialize};

pub const ID: &str = "voice";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    /// Apple SpeechTranscriber (macOS 26+), SFSpeechRecognizer on older systems.
    #[default]
    Apple,
    /// The vendored tstt engine (ADR-0068). Settings saved before it say "whisper".
    #[serde(alias = "whisper")]
    Local,
    /// OpenAI-compatible `/audio/transcriptions`.
    Cloud,
}

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_CLOUD_MODEL: &str = "gpt-4o-mini-transcribe";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceSettings {
    pub engine: EngineKind,
    /// Hold fn (Globe) to dictate, release to paste.
    pub hold_fn: bool,
    /// Put the previous clipboard text back after pasting the dictation.
    pub restore_clipboard: bool,
    /// Catalogue id of the local model to use. An id that is no longer in the catalogue
    /// (e.g. a whisper model from before ADR-0068) falls back to the first entry.
    #[serde(alias = "whisper_model")]
    pub local_model: String,
    pub cloud_base_url: String,
    pub cloud_model: String,
    /// BCP-47-ish locale like "en_US"; empty = the system language.
    pub language: String,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            engine: EngineKind::Apple,
            hold_fn: true,
            restore_clipboard: false,
            local_model: crate::models::CATALOG[0].id.to_owned(),
            cloud_base_url: DEFAULT_BASE_URL.to_owned(),
            cloud_model: DEFAULT_CLOUD_MODEL.to_owned(),
            language: String::new(),
        }
    }
}

pub fn voice_settings(cx: &App) -> VoiceSettings {
    settings(cx).module(ID)
}

pub fn set_voice_settings(cx: &mut App, f: impl FnOnce(&mut VoiceSettings)) {
    let mut s = voice_settings(cx);
    f(&mut s);
    update_settings(cx, |all| all.set_module(ID, &s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_json() {
        let s = VoiceSettings {
            engine: EngineKind::Cloud,
            hold_fn: false,
            restore_clipboard: true,
            local_model: "cohere-nano-q8".into(),
            cloud_base_url: "https://api.groq.com/openai/v1".into(),
            cloud_model: "whisper-large-v3-turbo".into(),
            language: "en_GB".into(),
        };
        let mut all = kestrel_core::Settings::default();
        all.set_module(ID, &s);
        let json = serde_json::to_string(&all).unwrap();
        let back: kestrel_core::Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.module::<VoiceSettings>(ID), s);
        assert_eq!(
            kestrel_core::Settings::default().module::<VoiceSettings>(ID),
            VoiceSettings::default()
        );
        // Older files missing new fields still load with defaults.
        all.modules
            .insert(ID.into(), serde_json::json!({"engine": "whisper"}));
        let partial = all.module::<VoiceSettings>(ID);
        assert_eq!(partial.engine, EngineKind::Local);
        assert!(partial.hold_fn);
    }
}
