//! App settings persisted as `settings.json` (ADR-0015).
//!
//! The shell owns a few typed fields; every module stores its own section as free-form
//! JSON under `modules.<id>`, so adding a module never touches this schema.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub appearance: Appearance,
    /// "Show live CPU and RAM telemetry in popover header".
    pub show_metrics: bool,
    /// Tint selection and buttons with the macOS accent colour (default: neutral graphite).
    pub use_system_accent: bool,
    pub launch_at_login: bool,
    /// First-run welcome window was shown (ADR-0039).
    pub onboarded: bool,
    /// Check GitHub Releases for a signed update about once a day (ADR-0064).
    pub check_for_updates: bool,
    /// Unix time (s) of the last successful update check.
    pub last_update_check: u64,
    /// Module ids the user switched off.
    pub disabled_modules: Vec<String>,
    /// User-chosen global shortcuts, hotkey id → chord ("cmd-shift-v"); "" disables.
    pub hotkeys: BTreeMap<String, String>,
    /// Per-module settings, keyed by module id.
    pub modules: BTreeMap<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            appearance: Appearance::System,
            show_metrics: true,
            use_system_accent: false,
            launch_at_login: false,
            onboarded: false,
            check_for_updates: true,
            last_update_check: 0,
            disabled_modules: Vec::new(),
            hotkeys: BTreeMap::new(),
            modules: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Missing or unreadable files yield defaults; a corrupt file is kept aside as
    /// `settings.json.bad` instead of being overwritten silently.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(s) => s.migrate(),
            Err(_) => {
                // Keep a copy of what we could not read, then salvage field by field so one
                // hand-edited typo does not reset everything (review M8).
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = std::fs::copy(path, path.with_extension(format!("json.bad-{stamp}")));
                Self::salvage(&bytes).migrate()
            }
        }
    }

    /// Best-effort recovery: every field that still parses keeps its value.
    fn salvage(bytes: &[u8]) -> Self {
        let mut s = Self::default();
        let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(bytes)
        else {
            return s;
        };
        macro_rules! field {
            ($name:ident) => {
                if let Some(v) = map.get(stringify!($name))
                    && let Ok(parsed) = serde_json::from_value(v.clone())
                {
                    s.$name = parsed;
                }
            };
        }
        field!(appearance);
        field!(show_metrics);
        field!(use_system_accent);
        field!(launch_at_login);
        field!(onboarded);
        field!(check_for_updates);
        field!(last_update_check);
        field!(disabled_modules);
        field!(hotkeys);
        field!(modules);
        s
    }

    /// Atomic write: temp file + rename, so a crash never leaves half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, path)
    }

    fn migrate(mut self) -> Self {
        // No older schema exists yet; future migrations switch on `self.version`.
        self.version = SCHEMA_VERSION;
        self
    }

    pub fn module<T: for<'de> Deserialize<'de> + Default>(&self, id: &str) -> T {
        self.modules
            .get(id)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }

    pub fn set_module<T: Serialize>(&mut self, id: &str, value: &T) {
        if let Ok(v) = serde_json::to_value(value) {
            self.modules.insert(id.to_owned(), v);
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        !self.disabled_modules.iter().any(|d| d == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Demo {
        minutes: u32,
    }

    #[test]
    fn round_trips_and_keeps_module_sections() {
        let dir = std::env::temp_dir().join(format!("kestrel-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.set_module("awake", &Demo { minutes: 60 });
        s.appearance = Appearance::Dark;
        s.save(&path).unwrap();
        let back = Settings::load(&path);
        assert_eq!(back, s);
        assert_eq!(back.module::<Demo>("awake"), Demo { minutes: 60 });
        assert_eq!(back.module::<Demo>("missing"), Demo::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_bad_field_keeps_the_rest() {
        let dir =
            std::env::temp_dir().join(format!("kestrel-settings-salvage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            br#"{"appearance":"dark","show_metrics":"yes please","hotkeys":{"a":"cmd-k"}}"#,
        )
        .unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.appearance, Appearance::Dark);
        assert!(s.show_metrics, "bad field falls back to its default");
        assert_eq!(s.hotkeys.get("a").map(String::as_str), Some("cmd-k"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_file_falls_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("kestrel-settings-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.bad-")
            });
        assert!(kept, "unreadable file is kept aside");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
