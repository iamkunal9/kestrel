//! Speech engines behind one trait (ADR-0021, ADR-0032). `begin` runs when recording
//! starts so model/locale setup overlaps with speaking; `finish` gets the trimmed 16 kHz
//! clip when the user lets go. Both run on GPUI's background executor, never the main
//! thread.

use crate::settings::{EngineKind, VoiceSettings};
use kestrel_platform::voice;
use std::time::Duration;

pub type EngineResult<T> = Result<T, String>;

/// Keychain item holding the cloud API key, bound to its provider's origin
/// (`cloud::bind_key`, ADR-0059).
pub const KEYCHAIN_SERVICE: &str = if kestrel_platform::flavor::IS_DEV {
    "dev.kestrel.voice.dev"
} else {
    "dev.kestrel.voice"
};
pub const KEYCHAIN_ACCOUNT: &str = "cloud-api-key";

pub trait Transcriber: Send + Sync {
    /// Start one dictation (load a model, reserve a locale, read a key...).
    fn begin(&self) -> EngineResult<Box<dyn Session>>;
}

pub trait Session: Send {
    /// Transcribe the whole clip (16 kHz mono f32). Consumes the session.
    fn finish(self: Box<Self>, pcm: &[f32]) -> EngineResult<String>;
}

/// Everything an engine needs, snapshotted from settings when recording starts.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub kind: EngineKind,
    pub language: Option<String>,
    pub cloud_base_url: String,
    pub cloud_model: String,
    #[cfg_attr(not(feature = "local"), allow(dead_code))]
    pub local_model_path: std::path::PathBuf,
}

impl EngineConfig {
    pub fn from_settings(s: &VoiceSettings) -> Self {
        let spec = crate::models::spec_or_default(&s.local_model);
        Self {
            kind: s.engine,
            language: (!s.language.trim().is_empty()).then(|| s.language.trim().to_owned()),
            cloud_base_url: s.cloud_base_url.clone(),
            cloud_model: s.cloud_model.clone(),
            local_model_path: crate::models::path(spec),
        }
    }

    pub fn transcriber(&self) -> Box<dyn Transcriber> {
        match self.kind {
            EngineKind::Apple => Box::new(Apple {
                locale: self.language.clone(),
            }),
            EngineKind::Cloud => Box::new(Cloud {
                base_url: self.cloud_base_url.clone(),
                model: self.cloud_model.clone(),
                language: self.language.clone(),
            }),
            #[cfg(feature = "local")]
            EngineKind::Local => Box::new(crate::local::Local {
                model: self.local_model_path.clone(),
                language: self.language.clone(),
            }),
            #[cfg(not(feature = "local"))]
            EngineKind::Local => Box::new(Unavailable(
                "this build has no local speech engine (cargo feature `local`)",
            )),
        }
    }
}

/// Short label for the popover card ("Apple · On-device").
pub fn engine_label(s: &VoiceSettings) -> String {
    match s.engine {
        EngineKind::Apple => "Apple · On-device".into(),
        EngineKind::Local => format!(
            "Local · {}",
            crate::models::spec_or_default(&s.local_model).name
        ),
        EngineKind::Cloud => format!("Cloud · {}", s.cloud_model),
    }
}

#[cfg(not(feature = "local"))]
struct Unavailable(&'static str);
#[cfg(not(feature = "local"))]
impl Transcriber for Unavailable {
    fn begin(&self) -> EngineResult<Box<dyn Session>> {
        Err(self.0.into())
    }
}

// ------------------------------------------------------------------ Apple on-device

struct Apple {
    locale: Option<String>,
}

struct AppleSession(voice::SpeechSession);

impl Transcriber for Apple {
    fn begin(&self) -> EngineResult<Box<dyn Session>> {
        if voice::speech_engine() == voice::SpeechEngine::Unavailable {
            return Err("on-device speech recognition is unavailable on this Mac".into());
        }
        voice::SpeechSession::begin(self.locale.as_deref())
            .map(|s| Box::new(AppleSession(s)) as Box<dyn Session>)
            .map_err(|e| e.to_string())
    }
}

impl Session for AppleSession {
    fn finish(self: Box<Self>, pcm: &[f32]) -> EngineResult<String> {
        let mut s = self.0;
        s.feed(pcm);
        s.finish(Duration::from_secs(30)).map_err(|e| e.to_string())
    }
}

// ------------------------------------------------------------------ cloud

struct Cloud {
    base_url: String,
    model: String,
    language: Option<String>,
}

struct CloudSession {
    url: String,
    key: String,
    model: String,
    language: Option<String>,
}

impl Transcriber for Cloud {
    fn begin(&self) -> EngineResult<Box<dyn Session>> {
        // Checked here too: settings.json can be edited by hand.
        let origin = crate::cloud::origin(&self.base_url).map_err(|e| format!("cloud: {e}"))?;
        let stored = voice::secret_get(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT);
        let key = match crate::cloud::stored_key(stored.as_deref(), &origin) {
            crate::cloud::StoredKey::Ready(key) => key,
            crate::cloud::StoredKey::Missing => {
                return Err("add a cloud API key in Settings › Voice".into());
            }
            crate::cloud::StoredKey::OtherProvider => {
                return Err(
                    "the saved API key is for another provider: enter it again in Settings › Voice"
                        .into(),
                );
            }
        };
        Ok(Box::new(CloudSession {
            url: crate::cloud::endpoint(&self.base_url),
            key,
            model: self.model.clone(),
            language: self.language.clone(),
        }))
    }
}

impl Session for CloudSession {
    fn finish(self: Box<Self>, pcm: &[f32]) -> EngineResult<String> {
        let wav = crate::cloud::wav(pcm);
        // The language field wants ISO-639-1 ("en"), not a locale ("en_US").
        let lang = self
            .language
            .as_deref()
            .map(|l| l.split(['_', '-']).next().unwrap_or(l).to_owned());
        let mut fields = vec![("model", self.model.as_str()), ("response_format", "json")];
        if let Some(l) = lang.as_deref() {
            fields.push(("language", l));
        }
        let boundary = format!("kestrel-{:016x}", rand_u64());
        let (body, content_type) = crate::cloud::multipart(&boundary, &fields, "audio.wav", &wav);
        let req = voice::HttpRequest {
            method: "POST",
            url: self.url,
            headers: vec![
                ("Authorization".into(), format!("Bearer {}", self.key)),
                ("Content-Type".into(), content_type),
            ],
            body,
            timeout: Duration::from_secs(60),
            // Never re-send the key to wherever a redirect points (ADR-0070).
            follow_redirects: false,
        };
        let resp = voice::http_send(&req, None, None).map_err(|e| e.to_string())?;
        crate::cloud::parse_response(resp.status, &resp.body)
    }
}

fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    );
    h.finish()
}

/// Engine output → text to paste: trim, collapse whitespace and drop whisper's
/// `[BLANK_AUDIO]`-style markers (parentheses are kept: users dictate those).
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0;
    for ch in text.chars() {
        match ch {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_engine_artifacts() {
        assert_eq!(clean("  [BLANK_AUDIO] hello   world "), "hello world");
        assert_eq!(clean("see (above)"), "see (above)");
        assert_eq!(clean("Fine."), "Fine.");
    }
}
