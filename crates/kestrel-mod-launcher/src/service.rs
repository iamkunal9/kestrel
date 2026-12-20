//! The index service (ADR-0073): owns the engine, keeps it current with one FSEvents
//! stream, and runs full builds in the helper process.
//!
//! - Start: open the index file (mmap, no crawl). Missing, invalid, built with other
//!   rules, or no longer covered by FSEvents history → build it in the helper; apps,
//!   frecent items and commands stay searchable meanwhile ("Indexing…").
//! - Events: one stream over the index roots and `/Applications`, 5 s latency, flushed
//!   when the launcher opens. Per-folder changes go into the in-memory overlay here;
//!   `RescanAll` or a large overlay start a helper build instead. During a build the
//!   stream is stopped and restarted afterwards from the new file's event position,
//!   which replays everything that happened during the crawl.
//! - Idle: a one-shot timer, reset on every open and close, trims the engine (fuzzy
//!   masks, mapped pages) and the icon cache a minute after the launcher closes.
//! - Quit: the applied event position is saved next to the index when the overlay is
//!   empty, so the next launch replays only what it missed.

use crate::config::{IndexConfig, LauncherSettings, app_dirs};
use crate::worker::{self, WorkerReport};
use crate::{Engine, Followup, Hit, HitKind, Stats, SystemFs, index::IndexMeta};
use gpui::{App, AppContext, Global, Subscription, Task};
use kestrel_module_api::{AppSettings, module_settings};
use kestrel_platform::fsindex::{FsEvent, FsWatch};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant, SystemTime};

pub type SharedEngine = Arc<RwLock<Engine<SystemFs>>>;

/// FSEvents coalescing latency. The launcher flushes the stream when it opens, so a
/// long latency costs no freshness where it matters and keeps background wakeups rare.
const WATCH_LATENCY: Duration = Duration::from_secs(5);
/// Closed this long → trim the engine and drop cached icons.
const TRIM_AFTER: Duration = Duration::from_secs(60);
/// Results asked from the engine per query (the list shows fewer; filters use more).
pub const SEARCH_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub enum IndexState {
    /// Opening the index file at startup.
    Opening,
    /// The helper process is crawling.
    Building,
    Ready,
    /// The last build failed (message has no file names).
    Failed(String),
}

#[derive(Default)]
pub struct Service {
    active: bool,
    pub engine: Option<SharedEngine>,
    pub state: Option<IndexState>,
    config: Option<IndexConfig>,
    watch: Option<Arc<FsWatch>>,
    events: Option<Task<()>>,
    opening: Option<Task<()>>,
    build: Option<Task<()>>,
    rebuild_queued: bool,
    trim: Option<Task<()>>,
    /// Sizes of the open index, refreshed after builds and event batches.
    pub stats: Option<Stats>,
    /// The last helper build this session: its report.
    pub last_build: Option<WorkerReport>,
    /// When the open index file was written.
    pub built_at: Option<SystemTime>,
    /// Bumped whenever searchable content switches (engine opened, index rebuilt), so an
    /// open launcher re-runs its query.
    pub generation: u64,
    /// Pending rebuild after a settings change; replaced on every change (debounce).
    settle: Option<Task<()>>,
    _settings: Option<Subscription>,
}
impl Global for Service {}

/// Wait this long after the last folder, exclusion or hidden-files change before
/// re-indexing, so flipping several switches costs one rebuild, not one each.
const SETTLE: Duration = Duration::from_millis(2500);

struct Paths {
    index: PathBuf,
    frecency: PathBuf,
    position: PathBuf,
}

fn paths() -> Paths {
    let dir = kestrel_platform::data_dir().join("launcher");
    Paths {
        index: dir.join("index.bin"),
        frecency: dir.join("frecency.json"),
        position: dir.join("position.json"),
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn current_config(cx: &App) -> IndexConfig {
    module_settings::<LauncherSettings>(crate::ID, cx).index_config(&home())
}

pub fn read(e: &SharedEngine) -> RwLockReadGuard<'_, Engine<SystemFs>> {
    e.read().unwrap_or_else(|p| p.into_inner())
}

fn write(e: &SharedEngine) -> RwLockWriteGuard<'_, Engine<SystemFs>> {
    e.write().unwrap_or_else(|p| p.into_inner())
}

fn service(cx: &mut App) -> Option<&mut Service> {
    cx.has_global::<Service>()
        .then(|| cx.global_mut::<Service>())
        .filter(|s| s.active)
}

pub fn state(cx: &App) -> Option<IndexState> {
    cx.try_global::<Service>().and_then(|s| s.state.clone())
}

pub fn generation(cx: &App) -> u64 {
    cx.try_global::<Service>().map_or(0, |s| s.generation)
}

/// Module enabled: open the index and start watching (or building).
pub fn activate(cx: &mut App) {
    if cx.try_global::<Service>().is_some_and(|s| s.active) {
        return;
    }
    // Rebuild when the protected-folder switches or exclusions change.
    let settings = cx.observe_global::<AppSettings>(|cx| {
        let now = current_config(cx);
        let changed = cx
            .try_global::<Service>()
            .is_some_and(|s| s.active && s.config.as_ref() != Some(&now));
        if !changed {
            return;
        }
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(SETTLE).await;
            cx.update(|cx| {
                // Still different once things settled (a switch flipped back cancels it).
                let now = current_config(cx);
                if service(cx).is_some_and(|s| s.config.as_ref() != Some(&now)) {
                    log::info!("launcher: index settings changed");
                    restart(cx);
                }
                if let Some(s) = service(cx) {
                    s.settle = None;
                }
            });
        });
        if let Some(s) = service(cx) {
            s.settle = Some(task);
        }
    });
    cx.set_global(Service {
        active: true,
        _settings: Some(settings),
        ..Default::default()
    });
    kestrel_module_api::shell::on_quit_flush(
        crate::ID,
        |cx| {
            save_position(cx);
            Task::ready(())
        },
        cx,
    );
    open_engine(cx);
}

/// Module disabled or app quitting: stop everything and free the index.
pub fn suspend(cx: &mut App) {
    if !cx.has_global::<Service>() {
        return;
    }
    save_position(cx);
    // Dropping the tasks cancels them; the watch stops on drop. A running helper keeps
    // going and leaves a finished file for next time.
    cx.set_global(Service::default());
    crate::icons::clear(cx);
}

fn restart(cx: &mut App) {
    if let Some(s) = service(cx) {
        s.watch = None;
        s.events = None;
        s.engine = None;
        s.stats = None;
    }
    open_engine(cx);
}

fn open_engine(cx: &mut App) {
    let config = current_config(cx);
    let Some(s) = service(cx) else { return };
    s.config = Some(config.clone());
    s.state = Some(IndexState::Opening);
    let task = cx.spawn(async move |cx| {
        let started = Instant::now();
        let p = paths();
        let (engine, reason) = cx
            .background_spawn(async move {
                let (mut e, reason) = Engine::open(
                    &p.index,
                    config.roots.clone(),
                    config.rules(),
                    SystemFs::default(),
                );
                e.load_frecency(&p.frecency);
                if reason.is_none()
                    && let Some(id) = saved_position(&p.position, e.meta())
                {
                    e.resume_from_saved(id);
                }
                (e, reason)
            })
            .await;
        cx.update(|cx| {
            let stats = engine.stats();
            let built_at = engine
                .has_index()
                .then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(engine.meta().created));
            let Some(s) = service(cx) else { return };
            s.built_at = built_at;
            s.opening = None;
            s.engine = Some(Arc::new(RwLock::new(engine)));
            s.generation += 1;
            log::info!(
                "launcher: index opened in {:.0} ms ({} entries, {:.1} MB mapped)",
                started.elapsed().as_secs_f64() * 1000.0,
                stats.entries,
                stats.file_bytes as f64 / 1e6
            );
            match reason {
                Some(why) => {
                    log::info!("launcher: index needs a build ({why:?})");
                    start_build(cx);
                }
                None => {
                    s.stats = Some(stats);
                    s.state = Some(IndexState::Ready);
                    start_watch(cx);
                }
            }
            cx.refresh_windows();
        });
    });
    if let Some(s) = service(cx) {
        s.opening = Some(task);
    }
}

/// Rebuild the index in the helper process (also the user's "Rebuild" button).
pub fn start_build(cx: &mut App) {
    let Some(s) = service(cx) else { return };
    if s.build.is_some() {
        s.rebuild_queued = true;
        return;
    }
    if s.opening.is_some() {
        // The engine is not open yet; it builds by itself if needed.
        return;
    }
    let Some(config) = s.config.clone() else {
        return;
    };
    // The new file's event position replays whatever happens during the crawl.
    s.watch = None;
    s.events = None;
    s.state = Some(IndexState::Building);
    let index = paths().index;
    let task = cx.spawn(async move |cx| {
        log::info!("launcher: index build started in the helper process");
        let cfg = config.clone();
        let result = cx
            .background_spawn(async move { worker::run_worker(&index, &cfg) })
            .await;
        // Switch only if the settings did not change meanwhile.
        let engine = cx.update(|cx| {
            cx.try_global::<Service>()
                .filter(|s| s.active && s.config.as_ref() == Some(&config))
                .and_then(|s| s.engine.clone())
        });
        let reloaded = match (&result, engine) {
            (Ok(_), Some(engine)) => Some(
                cx.background_spawn(async move {
                    let mut e = write(&engine);
                    e.reload().map(|()| e.stats())
                })
                .await,
            ),
            _ => None,
        };
        cx.update(|cx| finish_build(result, reloaded, cx));
    });
    if let Some(s) = service(cx) {
        s.build = Some(task);
    }
    cx.refresh_windows();
}

fn finish_build(
    result: Result<WorkerReport, String>,
    reloaded: Option<Result<Stats, crate::BuildReason>>,
    cx: &mut App,
) {
    let Some(s) = service(cx) else { return };
    s.build = None;
    match (result, reloaded) {
        (Ok(report), Some(Ok(stats))) => {
            log::info!(
                "launcher: helper built the index: {} entries ({} crawled, {} unreadable \
                 folders) in {:.1} s, helper peak {:.0} MB; app maps {:.1} MB",
                report.entries,
                report.crawled,
                report.unreadable_dirs,
                report.secs,
                report.peak_bytes as f64 / 1e6,
                stats.file_bytes as f64 / 1e6
            );
            s.stats = Some(stats);
            s.state = Some(IndexState::Ready);
            s.last_build = Some(report);
            s.built_at = Some(SystemTime::now());
            s.generation += 1;
        }
        (Ok(_), Some(Err(why))) => {
            log::warn!("launcher: the new index file cannot be used ({why:?})");
            s.state = Some(IndexState::Failed(
                "The new index could not be opened".into(),
            ));
        }
        (Ok(_), None) => log::info!("launcher: settings changed during the build"),
        (Err(e), _) => {
            log::warn!("launcher: index build failed: {e}");
            s.state = Some(IndexState::Failed(e));
        }
    }
    if s.rebuild_queued {
        s.rebuild_queued = false;
        start_build(cx);
    } else {
        start_watch(cx);
    }
    cx.refresh_windows();
}

fn start_watch(cx: &mut App) {
    let Some(s) = service(cx) else { return };
    let (Some(engine), Some(config)) = (s.engine.clone(), s.config.clone()) else {
        return;
    };
    let since = {
        let e = read(&engine);
        if !e.has_index() {
            return;
        }
        e.resume_from()
    };
    let (watch_paths, exclude) = config.watch_plan();
    let (tx, rx) = async_channel::unbounded();
    let watch = match FsWatch::start_excluding(&watch_paths, &exclude, since, WATCH_LATENCY, tx) {
        Ok(w) => Arc::new(w),
        Err(e) => {
            log::warn!("launcher: cannot watch for file changes: {e}");
            return;
        }
    };
    log::info!(
        "launcher: watching {} paths ({} excluded){}",
        watch_paths.len(),
        exclude.len(),
        if since.is_some() {
            ", replaying changes since the index was saved"
        } else {
            ""
        }
    );
    let apps = app_dirs(&config.home).to_vec();
    let events = cx.spawn({
        let watch = watch.clone();
        async move |cx| {
            while let Ok(first) = rx.recv().await {
                // Everything up to `upto` was queued before we read it (the stream sends,
                // then records the id), so after draining it is all applied.
                let upto = watch.last_event_id();
                let mut batch = vec![first];
                while let Ok(e) = rx.try_recv() {
                    batch.push(e);
                }
                let engine = engine.clone();
                let apps = apps.clone();
                let (followup, stats) = cx
                    .background_spawn(async move { apply_batch(&engine, batch, &apps, upto) })
                    .await;
                let stop = cx.update(|cx| {
                    if let Some(s) = service(cx) {
                        s.stats = Some(stats);
                    }
                    if followup == Followup::None {
                        return false;
                    }
                    log::info!(
                        "launcher: {}; rebuilding in the helper process",
                        match followup {
                            Followup::Compact => "overlay is large",
                            _ => "file events were dropped",
                        }
                    );
                    start_build(cx);
                    true
                });
                if stop {
                    break;
                }
            }
        }
    });
    if let Some(s) = service(cx) {
        s.watch = Some(watch);
        s.events = Some(events);
    }
}

fn apply_batch(
    engine: &SharedEngine,
    batch: Vec<FsEvent>,
    app_dirs: &[PathBuf],
    upto: u64,
) -> (Followup, Stats) {
    let started = Instant::now();
    let n = batch.len();
    let mut e = write(engine);
    let mut apps_changed = false;
    let mut followup = Followup::None;
    for ev in batch {
        if let FsEvent::Changed { dir, .. } = &ev
            && app_dirs.iter().any(|a| dir.starts_with(a))
        {
            apps_changed = true;
        }
        if ev == FsEvent::HistoryDone {
            log::debug!("launcher: event replay done");
        }
        match e.apply_change(ev) {
            Followup::None => {}
            Followup::Rebuild => followup = Followup::Rebuild,
            Followup::Compact if followup == Followup::None => followup = Followup::Compact,
            Followup::Compact => {}
        }
    }
    if apps_changed {
        e.reload_apps();
    }
    e.set_last_event_id(upto);
    let stats = e.stats();
    log::debug!(
        "launcher: applied {n} file events in {:.1} ms ({} overlay changes{})",
        started.elapsed().as_secs_f64() * 1000.0,
        stats.overlay_changes,
        if apps_changed { ", apps reloaded" } else { "" }
    );
    (followup, stats)
}

/// The launcher window opened: deliver pending file events now, cancel the trim.
pub fn window_opened(cx: &mut App) {
    if let Some(s) = service(cx) {
        s.trim = None;
        if let Some(w) = &s.watch {
            w.flush();
        }
    }
}

/// The launcher window closed: trim in a minute unless it opens again.
pub fn window_closed(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(TRIM_AFTER).await;
        let engine = cx.update(|cx| cx.try_global::<Service>().and_then(|s| s.engine.clone()));
        if let Some(engine) = engine {
            cx.background_spawn(async move { write(&engine).trim() })
                .await;
        }
        cx.update(|cx| {
            crate::icons::clear(cx);
            if let Some(s) = service(cx) {
                s.trim = None;
            }
        });
        log::debug!("launcher: trimmed after being closed for a minute");
    });
    if let Some(s) = service(cx) {
        s.trim = Some(task);
    }
}

/// What a query found, with the extra row details looked up off the main thread.
pub struct SearchOutput {
    pub hits: Vec<Hit>,
    /// Bundle id of each app hit (running-state check), `None` for other kinds.
    pub bundle_ids: Vec<Option<String>>,
    /// Size of each file hit.
    pub sizes: Vec<Option<u64>>,
    pub elapsed: Duration,
}

/// Search on the background executor; `None` until the engine is open.
pub fn search(query: String, cancel: Arc<AtomicBool>, cx: &App) -> Option<Task<SearchOutput>> {
    let engine = cx.try_global::<Service>()?.engine.clone()?;
    Some(cx.background_spawn(async move {
        let started = Instant::now();
        let e = read(&engine);
        let hits = e.search(&query, SEARCH_LIMIT, &cancel);
        let bundle_ids = hits
            .iter()
            .map(|h| {
                (h.kind == HitKind::App)
                    .then(|| e.app_bundle_id(&h.path).map(str::to_owned))
                    .flatten()
            })
            .collect();
        drop(e);
        let sizes = hits
            .iter()
            .map(|h| {
                (h.kind == HitKind::File)
                    .then(|| std::fs::metadata(&h.path).ok().map(|m| m.len()))
                    .flatten()
            })
            .collect();
        SearchOutput {
            hits,
            bundle_ids,
            sizes,
            elapsed: started.elapsed(),
        }
    }))
}

/// Count an open for ranking (frecency file write happens off the main thread).
pub fn record_open(path: PathBuf, cx: &App) {
    let Some(engine) = cx.try_global::<Service>().and_then(|s| s.engine.clone()) else {
        return;
    };
    cx.background_spawn(async move { write(&engine).record_open(&path) })
        .detach();
}

/// Event position saved at quit, valid only for the index file it was saved with.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SavedPosition {
    created: u64,
    rules_hash: u64,
    last_event_id: u64,
}

fn saved_position(path: &Path, meta: &IndexMeta) -> Option<u64> {
    let saved: SavedPosition = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (saved.created == meta.created && saved.rules_hash == meta.rules_hash)
        .then_some(saved.last_event_id)
}

/// At quit: with an empty overlay the file plus the applied event position describe the
/// index exactly; otherwise forget any saved position so the next launch replays from
/// the file's own (older) position and rebuilds the overlay.
fn save_position(cx: &App) {
    let Some(engine) = cx.try_global::<Service>().and_then(|s| s.engine.clone()) else {
        return;
    };
    let e = read(&engine);
    let path = paths().position;
    if e.has_index() && e.stats().overlay_changes == 0 {
        let m = e.meta();
        let pos = SavedPosition {
            created: m.created,
            rules_hash: m.rules_hash,
            last_event_id: e.last_event_id(),
        };
        if let Ok(json) = serde_json::to_vec(&pos)
            && let Err(err) = std::fs::write(&path, json)
        {
            log::warn!("launcher: saving the event position: {err}");
        }
    } else {
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_position_only_applies_to_its_own_file() {
        let dir = std::env::temp_dir().join(format!("kestrel-pos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("position.json");
        let pos = SavedPosition {
            created: 7,
            rules_hash: 9,
            last_event_id: 1234,
        };
        std::fs::write(&path, serde_json::to_vec(&pos).unwrap()).unwrap();
        let meta = |created, rules_hash| IndexMeta {
            created,
            rules_hash,
            ..Default::default()
        };
        assert_eq!(saved_position(&path, &meta(7, 9)), Some(1234));
        assert_eq!(saved_position(&path, &meta(8, 9)), None, "rebuilt since");
        assert_eq!(saved_position(&path, &meta(7, 1)), None, "other rules");
        assert_eq!(saved_position(&dir.join("missing"), &meta(7, 9)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
