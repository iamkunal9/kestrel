//! Shared access to the persisted `Settings` (ADR-0015).

use gpui::{App, Global};
use kestrel_core::Settings;
use std::path::PathBuf;

pub struct AppSettings {
    pub settings: Settings,
    pub path: PathBuf,
}

impl Global for AppSettings {}

impl AppSettings {
    pub fn load(path: PathBuf) -> Self {
        Self {
            settings: Settings::load(&path),
            path,
        }
    }
}

/// Current settings (defaults if the global is not installed, e.g. in tests).
pub fn settings(cx: &App) -> Settings {
    cx.try_global::<AppSettings>()
        .map(|s| s.settings.clone())
        .unwrap_or_default()
}

/// Mutate, persist, and re-render open windows.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    if !cx.has_global::<AppSettings>() {
        return;
    }
    let state = cx.global_mut::<AppSettings>();
    f(&mut state.settings);
    if let Err(err) = state.settings.save(&state.path) {
        log::error!("saving settings to {}: {err}", state.path.display());
    }
    cx.refresh_windows();
}
