//! Shared access to the persisted `Settings` (ADR-0015).
//!
//! Writes are debounced (~200 ms) and done on the background executor, so toggling a
//! checkbox never blocks the main thread on disk I/O (review M8).

use gpui::{App, AppContext, Global, Task};
use kestrel_core::Settings;
use std::path::PathBuf;
use std::time::Duration;

const SAVE_DEBOUNCE: Duration = Duration::from_millis(200);

pub struct AppSettings {
    pub settings: Settings,
    pub path: PathBuf,
    pending_save: Option<Task<()>>,
}

impl Global for AppSettings {}

impl AppSettings {
    pub fn load(path: PathBuf) -> Self {
        Self {
            settings: Settings::load(&path),
            path,
            pending_save: None,
        }
    }
}

/// Current settings, cloned (defaults if the global is not installed, e.g. in tests).
/// Prefer [`settings_ref`] on hot paths.
pub fn settings(cx: &App) -> Settings {
    cx.try_global::<AppSettings>()
        .map(|s| s.settings.clone())
        .unwrap_or_default()
}

/// Borrow the current settings without cloning.
pub fn settings_ref(cx: &App) -> Option<&Settings> {
    cx.try_global::<AppSettings>().map(|s| &s.settings)
}

/// Mutate, persist (debounced, off the main thread), and re-render open windows.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    if !cx.has_global::<AppSettings>() {
        return;
    }
    f(&mut cx.global_mut::<AppSettings>().settings);
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DEBOUNCE).await;
        let Some((snapshot, path)) =
            cx.try_read_global::<AppSettings, _>(|s, _| (s.settings.clone(), s.path.clone()))
        else {
            return;
        };
        let result = cx
            .background_spawn(async move { snapshot.save(&path).map_err(|e| (e, path)) })
            .await;
        if let Err((err, path)) = result {
            log::error!("saving settings to {}: {err}", path.display());
        }
    });
    cx.global_mut::<AppSettings>().pending_save = Some(task);
    cx.refresh_windows();
}

/// Write any pending change immediately (call before quitting).
pub fn flush_settings(cx: &mut App) {
    if let Some(state) = cx
        .has_global::<AppSettings>()
        .then(|| cx.global_mut::<AppSettings>())
    {
        state.pending_save = None;
        if let Err(err) = state.settings.save(&state.path) {
            log::error!("saving settings to {}: {err}", state.path.display());
        }
    }
}
