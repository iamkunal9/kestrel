//! Shared access to the persisted `Settings` (ADR-0015).
//!
//! Writes are debounced (~200 ms) and done on the background executor, so toggling a
//! checkbox never blocks the main thread on disk I/O (review M8).
//!
//! Reads on render paths borrow ([`settings_ref`]) or use the typed per-module cache
//! ([`module_settings`]); neither clones the whole `Settings` nor re-parses JSON per
//! frame (ADR-0048).

use gpui::{App, AppContext, Global, Task};
use kestrel_core::Settings;
use serde::de::DeserializeOwned;
use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

const SAVE_DEBOUNCE: Duration = Duration::from_millis(200);

pub struct AppSettings {
    pub settings: Settings,
    pub path: PathBuf,
    pending_save: Option<Task<()>>,
    /// Typed module settings parsed from `settings.modules`, keyed by (module id, type).
    /// Cleared by `update_settings`.
    typed: RefCell<TypedCache>,
}

type TypedCache = HashMap<(&'static str, TypeId), Rc<dyn Any>>;

impl Global for AppSettings {}

impl AppSettings {
    pub fn load(path: PathBuf) -> Self {
        Self {
            settings: Settings::load(&path),
            path,
            pending_save: None,
            typed: RefCell::default(),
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

/// A module's typed settings (`settings.modules[id]`), parsed once and shared until the
/// next `update_settings`. Defaults when the global is missing (tests) or the value does
/// not parse.
pub fn module_settings<T: DeserializeOwned + Default + 'static>(
    id: &'static str,
    cx: &App,
) -> Rc<T> {
    let Some(app) = cx.try_global::<AppSettings>() else {
        return Rc::new(T::default());
    };
    let key = (id, TypeId::of::<T>());
    if let Some(hit) = app.typed.borrow().get(&key)
        && let Ok(typed) = hit.clone().downcast::<T>()
    {
        return typed;
    }
    let typed = Rc::new(app.settings.module::<T>(id));
    app.typed.borrow_mut().insert(key, typed.clone());
    typed
}

/// Mutate, persist (debounced, off the main thread), and re-render open windows.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    if !cx.has_global::<AppSettings>() {
        return;
    }
    let state = cx.global_mut::<AppSettings>();
    f(&mut state.settings);
    state.typed.get_mut().clear();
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
