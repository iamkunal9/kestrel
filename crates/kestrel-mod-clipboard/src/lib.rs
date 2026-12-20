//! Clipboard history (Flycut replacement, ADR-0018, ADR-0024).
//!
//! - **Watcher:** one adaptive GPUI timer reads only the pasteboard change count
//!   (250 ms for 3 s after a copy, 1 s normally, 3 s after a minute without input),
//!   plus one immediate check when another app becomes frontmost, when the popover or
//!   quick paste opens, and on unlock (ADR-0057). It stops while recording is paused or
//!   the screen is locked (lock / unlock notifications, no polling of the session).
//!   Content is read only when the count changes, and processed off the main thread.
//! - **History:** `store::History` (ring + pins + byte budget), classified and
//!   searchable; concealed clips stay in RAM and expire after 60 s.
//! - **Persistence:** encrypted append-only log + encrypted blobs under the data dir,
//!   written by one background task; the key lives in the Keychain. Without a key
//!   history is RAM-only — never plaintext on disk.
//! - **UI:** popover card, feed items, ⌘⇧V quick-paste panel, settings pane.

mod classify;
mod persist;
mod quick;
mod store;
mod urlclean;
mod view;

use gpui::{AnyElement, AnyWindowHandle, App, Global, SharedString, Task, Window};
use kestrel_core::{FeedItem, FeedKind};
use kestrel_module_api::shell;
use kestrel_module_api::{Command, Hotkey, Module, Permission, module_settings, update_settings};
use kestrel_platform::clipboard::{self as pb, Access, KeychainError, Payload};
use persist::{Crypto, Rec};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
pub use store::{Clip, ClipId, Filter, Kind};
use store::{History, Limits, NewClip};

pub const ID: &str = "clipboard";
pub const QUICK_PASTE: &str = "clipboard.quick_paste";
/// Separate item for dev builds (ADR-0071): they keep their own history and key.
const KEYCHAIN_SERVICE: &str = if kestrel_platform::flavor::IS_DEV {
    "Kestrel Dev Clipboard History"
} else {
    "Kestrel Clipboard History"
};
const KEYCHAIN_ACCOUNT: &str = "history-key";
/// Text above this stays in RAM only as a prefix; the full body goes to a blob.
const INLINE_CAP: usize = 16 * 1024;
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Text (and the RTF/HTML read as its fallback) above this is not recorded (ADR-0043).
const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
/// Keychain retries after a locked keychain / dismissed prompt; later attempts happen
/// when the popover opens or from the Retry button.
const KEY_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];
const MAX_RICH_BYTES: usize = 2 * 1024 * 1024;
const CONCEALED_TTL_SECS: i64 = 60;

// ------------------------------------------------------------------ settings

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoredApp {
    pub bundle_id: String,
    pub name: String,
}

/// Persisted under `modules.clipboard` in settings.json.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardSettings {
    pub history_limit: u32,
    pub pinned_slots: u32,
    pub ram_ceiling_kb: u32,
    /// "Paste as plain text by default (strip rich HTML)".
    pub paste_plain: bool,
    pub strip_tracking: bool,
    /// Record concealed (password) clips in RAM for 60 s; off = never record them.
    pub expire_concealed: bool,
    /// Put the previous clipboard back after a Kestrel paste.
    pub restore_after_paste: bool,
    /// Keep unpinned history across restarts (pinned clips always persist).
    pub persist_history: bool,
    pub retention_days: u32,
    pub ignored_apps: Vec<IgnoredApp>,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        let app = |id: &str, name: &str| IgnoredApp {
            bundle_id: id.into(),
            name: name.into(),
        };
        Self {
            history_limit: 200,
            pinned_slots: 10,
            ram_ceiling_kb: 4096,
            paste_plain: true,
            strip_tracking: true,
            expire_concealed: true,
            restore_after_paste: false,
            persist_history: true,
            retention_days: 7,
            ignored_apps: vec![
                app("com.1password.1password", "1Password"),
                app("com.agilebits.onepassword7", "1Password 7"),
                app("com.bitwarden.desktop", "Bitwarden"),
                app("com.apple.keychainaccess", "Keychain Access"),
                app("com.apple.Passwords", "Passwords"),
            ],
        }
    }
}

impl ClipboardSettings {
    fn limits(&self) -> Limits {
        Limits {
            max_items: self.history_limit.max(1) as usize,
            max_pinned: self.pinned_slots as usize,
            ram_bytes: self.ram_ceiling_kb.max(256) as usize * 1024,
        }
    }
    fn retention_secs(&self) -> Option<i64> {
        (self.retention_days > 0).then(|| i64::from(self.retention_days) * 86_400)
    }
}

/// Current settings (parsed once, shared until the next change; ADR-0048).
pub fn clip_settings(cx: &App) -> Rc<ClipboardSettings> {
    module_settings(ID, cx)
}

pub fn set_clip_settings(cx: &mut App, f: impl FnOnce(&mut ClipboardSettings)) {
    let before = clip_settings(cx);
    let mut s = (*before).clone();
    f(&mut s);
    update_settings(cx, |all| all.set_module(ID, &s));
    apply_settings(&before, &s, cx);
}

// ------------------------------------------------------------------ state

/// Where history is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Storage {
    Loading,
    /// Encrypted on disk, key in the Keychain.
    Encrypted,
    /// RAM only (no key); the reason is shown in settings.
    MemoryOnly(String),
}

/// Completion of a durable operation: `Err` carries the message to show.
type Ack = async_channel::Sender<Result<(), String>>;

enum Op {
    Rec(Rec),
    Rewrite(Vec<Arc<Clip>>),
    Blob(String, Vec<u8>),
    DeleteBlobs(Vec<String>),
    Gc(HashSet<String>),
    /// Delete the log, blobs and backups ("Clear All").
    Wipe(Option<Ack>),
    /// Record a keep-pinned clear, delete the cleared clips' blobs and the backups.
    ClearUnpinned(Vec<String>, Option<Ack>),
    /// Everything queued before this is on disk.
    Flush(async_channel::Sender<()>),
}

/// Distinguishes start/stop cycles of the module, so a load from a previous cycle is
/// ignored.
static SESSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct ClipState {
    history: History,
    storage: Storage,
    /// This start of the module (see `SESSIONS`).
    session: u64,
    /// Bumped by every clear: background work started before it is discarded.
    epoch: u64,
    /// A clear made while no writer exists (loading, no key, unreadable log): applied
    /// before loaded clips are shown. `Some(true)` = everything, including pins.
    pending_clear: Option<bool>,
    /// The log exists but could not be read or decrypted: nothing may be written,
    /// compacted or cleaned up until it can (or "Clear All" deletes it).
    log_blocked: bool,
    /// Screen locked or session switched away: no pasteboard reads.
    locked: bool,
    /// The key failure may clear up (keychain locked, prompt dismissed): retry offered.
    retryable: bool,
    /// A key + log load is running.
    loading: bool,
    /// Automatic retries used (see `KEY_RETRY_DELAYS`).
    key_retries: usize,
    /// The one extra retry on the next popover open has been used.
    popover_retry_used: bool,
    crypto: Option<Arc<Crypto>>,
    blob_dir: PathBuf,
    writer: Option<async_channel::Sender<Op>>,
    appends: usize,
    last_change: isize,
    last_copy: Option<Instant>,
    last_prune: Instant,
    paused: bool,
    access: Access,
    /// Transient message for the quick-paste footer / settings ("Pinned slots full").
    notice: Option<SharedString>,
    /// The popover window the card was last drawn in (an immediate check on open).
    popover: Option<AnyWindowHandle>,
    /// The watcher loop is running (it stops itself while paused or locked).
    watching: bool,
    _watcher: Option<Task<()>>,
    _session: Option<(pb::SessionWatch, Task<()>)>,
    _writer_errors: Option<Task<()>>,
    /// Re-reads the pasteboard privacy setting whenever permissions are re-checked
    /// (settings window opened or focused), instead of on every settings render.
    _access_refresh: Option<gpui::Subscription>,
}

impl Global for ClipState {}

/// `App::global_mut` that tolerates a missing global (module not active).
pub(crate) trait TryGlobalMut {
    fn try_global_mut<G: Global>(&mut self) -> Option<&mut G>;
}

impl TryGlobalMut for App {
    fn try_global_mut<G: Global>(&mut self) -> Option<&mut G> {
        if self.has_global::<G>() {
            Some(self.global_mut::<G>())
        } else {
            None
        }
    }
}

fn state(cx: &App) -> Option<&ClipState> {
    cx.try_global::<ClipState>()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Snapshot for views.
pub struct Overview {
    pub count: usize,
    pub pinned: usize,
    pub bytes: usize,
    pub storage: Storage,
    /// RAM-only because of a keychain state that may clear up: offer "Retry".
    pub retryable: bool,
    pub paused: bool,
    pub access: Access,
    pub notice: Option<SharedString>,
}

pub fn overview(cx: &App) -> Overview {
    match state(cx) {
        Some(s) => Overview {
            count: s.history.len(),
            pinned: s.history.pinned_count(),
            bytes: s.history.bytes(),
            storage: s.storage.clone(),
            retryable: s.retryable && !s.loading,
            paused: s.paused,
            access: s.access,
            notice: s.notice.clone(),
        },
        None => Overview {
            count: 0,
            pinned: 0,
            bytes: 0,
            storage: Storage::Loading,
            retryable: false,
            paused: false,
            access: Access::Unsupported,
            notice: None,
        },
    }
}

/// Changes whenever the history changes; views key memoised rows on it.
pub fn generation(cx: &App) -> u64 {
    state(cx).map_or(0, |s| s.history.generation())
}

/// Clips for the quick-paste list (filtered + searched), shared with the history.
pub fn search(filter: Filter, query: &str, limit: usize, cx: &App) -> Vec<Arc<Clip>> {
    state(cx)
        .map(|s| {
            s.history
                .search(filter, query)
                .into_iter()
                .take(limit)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

pub fn get(id: ClipId, cx: &App) -> Option<Arc<Clip>> {
    state(cx)?.history.get(id).cloned()
}

// ------------------------------------------------------------------ lifecycle

fn start(cx: &mut App) {
    if state(cx).is_some() {
        return;
    }
    let s = clip_settings(cx);
    let dir = kestrel_platform::data_dir();
    cx.set_global(ClipState {
        history: History::new(s.limits()),
        storage: Storage::Loading,
        session: SESSIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        epoch: 0,
        pending_clear: None,
        log_blocked: false,
        // One probe at start; lock / unlock notifications keep it current.
        locked: pb::screen_locked(),
        retryable: false,
        loading: false,
        key_retries: 0,
        popover_retry_used: false,
        crypto: None,
        blob_dir: dir.join("clips"),
        writer: None,
        appends: 0,
        last_change: pb::change_count(),
        last_copy: None,
        last_prune: Instant::now(),
        paused: false,
        access: pb::access(),
        notice: None,
        popover: None,
        watching: false,
        _watcher: None,
        _session: None,
        _writer_errors: None,
        _access_refresh: None,
    });
    if state(cx).is_some_and(|s| s.access == Access::AlwaysDeny) {
        log::warn!("clipboard: pasteboard access is denied in Privacy & Security");
    }
    // Lock / unlock, wake and app switches (ADR-0057): the watcher stops while locked
    // instead of polling the session, and checks at once when another app comes forward.
    let (tx, rx) = async_channel::unbounded::<pb::SessionEvent>();
    let session = pb::SessionWatch::start(tx);
    let resume = cx.spawn(async move |cx| {
        while let Ok(event) = rx.recv().await {
            cx.update(|cx| on_session_event(event, cx));
        }
    });
    kestrel_module_api::shell::on_quit_flush(ID, flush, cx);
    let access_refresh = kestrel_module_api::permissions::on_permissions_changed(cx, |cx| {
        let before = state(cx).map(|s| s.access);
        refresh_access(cx);
        if state(cx).map(|s| s.access) != before {
            cx.refresh_windows();
        }
    });
    if let Some(st) = cx.try_global_mut::<ClipState>() {
        st._session = Some((session, resume));
        st._access_refresh = Some(access_refresh);
    }
    load_storage(cx);
    ensure_watcher(cx);
}

/// Start the adaptive watcher loop unless it is already running.
fn ensure_watcher(cx: &mut App) {
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    if st.watching {
        return;
    }
    st.watching = true;
    let task = cx.spawn(async move |cx| {
        while let Some(next) = cx.update(tick) {
            cx.background_executor().timer(next).await;
        }
    });
    if let Some(st) = cx.try_global_mut::<ClipState>() {
        st._watcher = Some(task);
    }
}

/// Why storage could not be opened.
enum LoadFailure {
    Key(KeychainError),
    /// The key is fine but the log can't be read or decrypted: it is left untouched.
    Log(persist::LoadError),
}

type Loaded = Result<(Arc<Crypto>, persist::Store, Vec<Clip>), LoadFailure>;

/// Key + log load off the main thread: the Keychain may block on a prompt.
fn load_storage(cx: &mut App) {
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    if st.loading || st.storage == Storage::Encrypted {
        return;
    }
    st.loading = true;
    let session = st.session;
    let dir = kestrel_platform::data_dir();
    let load = cx.background_executor().spawn(async move {
        let key = if std::env::var_os("KESTREL_NO_KEYCHAIN").is_some() {
            Err(KeychainError {
                message: "KESTREL_NO_KEYCHAIN is set".into(),
                retryable: false,
            })
        } else {
            pb::keychain_key(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
        };
        let key = key.map_err(LoadFailure::Key)?;
        let crypto = Arc::new(Crypto::new(&key));
        let mut store = persist::Store::new(dir, crypto.clone());
        let started = Instant::now();
        let clips = store.load().map_err(LoadFailure::Log)?;
        log::info!(
            "clipboard: loaded {} clips in {:.1?}",
            clips.len(),
            started.elapsed()
        );
        Ok((crypto, store, clips))
    });
    cx.spawn(async move |cx| {
        let loaded = load.await;
        cx.update(|cx| {
            if state(cx).is_some_and(|s| s.session == session) {
                finish_loading(loaded, cx);
            }
        });
    })
    .detach();
}

/// Try the Keychain again now (Retry button, popover open) if the last failure may
/// have cleared up.
pub fn retry_storage(cx: &mut App) {
    if state(cx).is_some_and(|s| s.retryable && matches!(s.storage, Storage::MemoryOnly(_))) {
        load_storage(cx);
        cx.refresh_windows();
    }
}

/// Clips recorded in RAM while the key was unavailable, appended after the loaded ones
/// with fresh ids (skipping content the log already has).
fn merge_ram_clips(mut loaded: Vec<Clip>, ram: Vec<Clip>) -> Vec<Clip> {
    let mut next = loaded.iter().map(|c| c.id + 1).max().unwrap_or(1);
    for mut c in ram {
        if loaded.iter().any(|l| l.hash == c.hash && l.kind == c.kind) {
            continue;
        }
        c.id = next;
        next += 1;
        loaded.push(c);
    }
    loaded
}

fn finish_loading(loaded: Loaded, cx: &mut App) {
    let settings = clip_settings(cx);
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    st.loading = false;
    match loaded {
        Ok((crypto, mut store, mut clips)) => {
            st.log_blocked = false;
            // A clear made while loading applies to what was on disk before it.
            let pending = st.pending_clear.take();
            apply_pending_clear(&mut clips, pending);
            let ram: Vec<Clip> = st.history.iter().map(|c| (**c).clone()).collect();
            // Compact only when it removes something: records the log no longer needs,
            // or clips from RAM that are not on disk yet. Rewriting (and fsyncing) the
            // whole log on every launch is wasted I/O (ADR-0048).
            let records = store.appended;
            let on_disk = clips.len();
            let had_ram = !ram.is_empty();
            let evicted = st.history.restore(merge_ram_clips(clips, ram));
            let pruned = st
                .history
                .prune(now(), settings.retention_secs(), CONCEALED_TTL_SECS);
            // Content-free diagnostic: lets a restart be checked from the log alone.
            log::info!(
                "clipboard: loaded {on_disk} clips from disk; history holds {} after merge and retention",
                st.history.iter().count()
            );
            let worthwhile = pending.is_some()
                || had_ram
                || !evicted.is_empty()
                || !pruned.is_empty()
                || records > on_disk + 32;
            let (tx, rx) = async_channel::unbounded::<Op>();
            let (err_tx, err_rx) = async_channel::unbounded::<String>();
            cx.background_executor()
                .spawn(async move {
                    while let Ok(op) = rx.recv().await {
                        apply_op(&mut store, op, &err_tx);
                    }
                })
                .detach();
            let errors = cx.spawn(async move |cx| {
                while let Ok(err) = err_rx.recv().await {
                    cx.update(|cx| set_notice(cx, format!("History is not being saved: {err}")));
                }
            });
            let st = cx.global_mut::<ClipState>();
            st.crypto = Some(crypto);
            st.writer = Some(tx);
            st._writer_errors = Some(errors);
            st.storage = Storage::Encrypted;
            st.retryable = false;
            match pending {
                Some(true) => send(cx, Op::Wipe(None)),
                Some(false) => send(cx, Op::ClearUnpinned(Vec::new(), None)),
                None => {}
            }
            if worthwhile {
                compact(cx);
            } else {
                cx.global_mut::<ClipState>().appends = records.saturating_sub(on_disk);
                gc_blobs(cx);
            }
            // Copies made while loading were left unread (blobs need the key).
            poll_once(cx);
        }
        Err(LoadFailure::Log(e)) => {
            log::warn!("clipboard: history is RAM-only ({e}); the file is left untouched");
            st.log_blocked = true;
            st.retryable = matches!(e, persist::LoadError::Io(_));
            st.storage = Storage::MemoryOnly(format!(
                "{e}; it is left untouched. Clear All + Pins deletes it and starts over"
            ));
            if st.pending_clear == Some(true) {
                wipe_without_key(cx);
            }
            poll_once(cx);
        }
        Err(LoadFailure::Key(e)) => {
            log::warn!("clipboard: history is RAM-only ({e})");
            st.storage = Storage::MemoryOnly(e.message);
            st.retryable = e.retryable;
            let wipe = st.pending_clear == Some(true);
            if e.retryable && st.key_retries < KEY_RETRY_DELAYS.len() {
                let delay = KEY_RETRY_DELAYS[st.key_retries];
                st.key_retries += 1;
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(delay).await;
                    cx.update(retry_storage);
                })
                .detach();
            }
            if wipe {
                wipe_without_key(cx);
            }
            poll_once(cx);
        }
    }
    cx.refresh_windows();
}

/// Apply a clear made before storage opened to the clips loaded from disk.
fn apply_pending_clear(clips: &mut Vec<Clip>, pending: Option<bool>) {
    match pending {
        Some(true) => clips.clear(),
        Some(false) => clips.retain(|c| c.pinned),
        None => {}
    }
}

/// "Clear All" without a writer: delete the files directly (no key needed). Storage
/// counts as busy meanwhile so no load reads the log while it is being deleted; a
/// blocked log is reloaded (now empty) afterwards.
fn wipe_without_key(cx: &mut App) {
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    st.pending_clear = None;
    st.loading = true;
    let session = st.session;
    let dir = kestrel_platform::data_dir();
    let wipe = cx
        .background_executor()
        .spawn(async move { persist::wipe_files(&dir) });
    cx.spawn(async move |cx| {
        let result = wipe.await;
        cx.update(|cx| {
            let Some(st) = cx
                .try_global_mut::<ClipState>()
                .filter(|s| s.session == session)
            else {
                return;
            };
            st.loading = false;
            let reload = st.log_blocked;
            match result {
                Ok(()) => {
                    st.log_blocked = false;
                    set_notice(cx, "History deleted");
                    if reload {
                        load_storage(cx);
                    }
                }
                Err(e) => set_notice(cx, format!("Couldn't delete the history files: {e}")),
            }
        });
    })
    .detach();
}

/// Called when the card is drawn: the first draw in a new popover window counts as the
/// popover opening (hot polling, keychain retry).
pub(crate) fn note_popover(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    if st.popover == Some(handle) {
        return;
    }
    st.popover = Some(handle);
    // After the timed retries, try the Keychain once more when the user is back.
    let retry = st.key_retries >= KEY_RETRY_DELAYS.len() && !st.popover_retry_used;
    if retry {
        st.popover_retry_used = true;
    }
    ensure_watcher(cx);
    poll_once(cx);
    if retry {
        retry_storage(cx);
    }
}

fn apply_op(store: &mut persist::Store, op: Op, errors: &async_channel::Sender<String>) {
    let ack = |ack: Option<Ack>, result: &std::io::Result<()>| {
        if let Some(ack) = ack {
            let _ = ack.try_send(result.as_ref().map(|_| ()).map_err(|e| e.to_string()));
        }
    };
    let result = match op {
        Op::Rec(rec) => store.append(&rec),
        Op::Rewrite(clips) => store.rewrite(&clips),
        Op::Blob(name, bytes) => store.write_blob(&name, &bytes),
        Op::DeleteBlobs(names) => {
            // Try every file; report the first failure.
            let mut result = Ok(());
            for n in &names {
                if let Err(e) = store.delete_blob(n)
                    && result.is_ok()
                {
                    result = Err(e);
                }
            }
            result
        }
        Op::Gc(live) => {
            store.gc_blobs(&live);
            Ok(())
        }
        Op::Wipe(done) => {
            let result = store.wipe();
            ack(done, &result);
            result
        }
        Op::ClearUnpinned(blobs, done) => {
            let result = store.clear_unpinned(&blobs);
            ack(done, &result);
            result
        }
        Op::Flush(done) => {
            let _ = done.try_send(());
            Ok(())
        }
    };
    if let Err(err) = result {
        log::error!("clipboard: writing history: {err}");
        let _ = errors.try_send(err.to_string());
    }
}

/// Wait until every queued write is on disk (app quit). Completes at once without a
/// writer.
pub fn flush(cx: &mut App) -> Task<()> {
    let Some(writer) = state(cx).and_then(|s| s.writer.clone()) else {
        return Task::ready(());
    };
    let (tx, rx) = async_channel::bounded(1);
    if writer.try_send(Op::Flush(tx)).is_err() {
        return Task::ready(());
    }
    cx.background_executor().spawn(async move {
        let _ = rx.recv().await;
    })
}

fn stop(cx: &mut App) {
    quick::close(cx);
    // Dropping the state drops the watcher task and the writer sender; the writer
    // drains queued operations and exits.
    if cx.has_global::<ClipState>() {
        cx.remove_global::<ClipState>();
    }
}

fn send(cx: &mut App, op: Op) {
    if let Some(tx) = state(cx).and_then(|s| s.writer.clone()) {
        let _ = tx.try_send(op);
    }
}

fn persistable(clip: &Clip, s: &ClipboardSettings) -> bool {
    !clip.concealed && (s.persist_history || clip.pinned)
}

fn record(cx: &mut App, rec: Rec) {
    send(cx, Op::Rec(rec));
    let needs_compaction = cx.try_global_mut::<ClipState>().is_some_and(|s| {
        s.appends += 1;
        s.appends > 400 + 2 * s.history.len()
    });
    if needs_compaction {
        compact(cx);
    }
}

/// Rewrite the log with exactly the clips that should be on disk, and delete orphaned
/// blobs. Runs at load, after settings changes, and when the log grows.
fn compact(cx: &mut App) {
    let settings = clip_settings(cx);
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    st.appends = 0;
    let live: Vec<Arc<Clip>> = st
        .history
        .iter()
        .filter(|c| persistable(c, &settings))
        .cloned()
        .collect();
    send(cx, Op::Rewrite(live));
    gc_blobs(cx);
}

/// Delete blob files no clip in history refers to.
fn gc_blobs(cx: &mut App) {
    let Some(st) = state(cx) else { return };
    let Some(crypto) = st.crypto.as_deref() else {
        return;
    };
    let blobs: HashSet<String> = st
        .history
        .iter()
        .flat_map(|c| persist::blob_names(c, crypto))
        .collect();
    send(cx, Op::Gc(blobs));
}

/// Blob files of `gone` that no clip still in history shares (identical content copied
/// twice and classified differently is two clips with one blob).
fn orphaned_blobs(gone: &[Arc<Clip>], cx: &App) -> Vec<String> {
    let Some(st) = state(cx) else {
        return Vec::new();
    };
    let Some(crypto) = st.crypto.as_deref() else {
        return Vec::new();
    };
    unshared_blobs(gone, st.history.iter().map(|c| &**c), crypto)
}

fn unshared_blobs<'a>(
    gone: &[Arc<Clip>],
    live: impl Iterator<Item = &'a Clip>,
    crypto: &Crypto,
) -> Vec<String> {
    let live: HashSet<String> = live.flat_map(|c| persist::blob_names(c, crypto)).collect();
    let mut names: Vec<String> = gone
        .iter()
        .flat_map(|c| persist::blob_names(c, crypto))
        .filter(|n| !live.contains(n))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn drop_clips(evicted: Vec<Arc<Clip>>, cx: &mut App) {
    if evicted.is_empty() {
        return;
    }
    let names = orphaned_blobs(&evicted, cx);
    for c in &evicted {
        record(cx, Rec::Del { id: c.id });
    }
    if !names.is_empty() {
        send(cx, Op::DeleteBlobs(names));
    }
}

fn apply_settings(before: &ClipboardSettings, after: &ClipboardSettings, cx: &mut App) {
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    let mut gone = st.history.set_limits(after.limits());
    if before.expire_concealed && !after.expire_concealed {
        let ids: Vec<ClipId> = st
            .history
            .iter()
            .filter(|c| c.concealed)
            .map(|c| c.id)
            .collect();
        gone.extend(ids.into_iter().filter_map(|id| st.history.remove(id)));
    }
    gone.extend(
        st.history
            .prune(now(), after.retention_secs(), CONCEALED_TTL_SECS),
    );
    drop_clips(gone, cx);
    if before.persist_history != after.persist_history {
        compact(cx);
    }
    cx.refresh_windows();
}

// ------------------------------------------------------------------ watcher

/// Poll intervals (ADR-0057): right after a copy, while the user is active, and after a
/// minute without input. App switches, popover / quick-paste opening and unlock trigger
/// an immediate check, so the active interval can stay relaxed.
const POLL_AFTER_COPY: Duration = Duration::from_millis(250);
const POLL_ACTIVE: Duration = Duration::from_millis(1000);
const POLL_IDLE: Duration = Duration::from_millis(3000);

/// One watcher step; `None` stops the loop (paused or locked; see `ensure_watcher`).
fn tick(cx: &mut App) -> Option<Duration> {
    let popover_open = state(cx)
        .and_then(|s| s.popover)
        .is_some_and(|p| cx.windows().contains(&p));
    let st = cx.try_global_mut::<ClipState>()?;
    // Expiry: concealed clips need second precision, retention only minutes.
    if st.last_prune.elapsed().as_secs() >= 60 || st.history.iter().any(|c| c.concealed) {
        st.last_prune = Instant::now();
        let retention = clip_settings(cx).retention_secs();
        let expired =
            cx.global_mut::<ClipState>()
                .history
                .prune(now(), retention, CONCEALED_TTL_SECS);
        if !expired.is_empty() {
            drop_clips(expired, cx);
            cx.refresh_windows();
        }
    }
    let st = cx.global_mut::<ClipState>();
    if !popover_open {
        // The next draw of the card counts as the popover opening again.
        st.popover = None;
    }
    // Concealed clips must still expire on time while the loop would otherwise stop.
    let concealed = st.history.iter().any(|c| c.concealed);
    if st.paused || st.locked {
        if concealed {
            return Some(Duration::from_secs(5));
        }
        st.watching = false;
        return None;
    }
    if st.access == Access::AlwaysDeny {
        // No notification exists for this privacy setting.
        st.access = pb::access();
        return Some(Duration::from_secs(5));
    }
    poll_once(cx);
    let st = cx.global_mut::<ClipState>();
    Some(if st.last_copy.is_some_and(|t| t.elapsed().as_secs() < 3) {
        POLL_AFTER_COPY
    } else if pb::input_idle_seconds() > 60.0 {
        POLL_IDLE
    } else {
        POLL_ACTIVE
    })
}

/// Read the change count once and record a new copy. Does nothing while paused, locked
/// or loading (the count is left unconsumed, so the copy is picked up afterwards).
pub(crate) fn poll_once(cx: &mut App) {
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    if st.locked {
        // Only reached from events (the timer stops while locked): re-probe once in
        // case an unlock notification was missed.
        st.locked = pb::screen_locked();
    }
    if st.paused || st.locked || st.loading || st.storage == Storage::Loading {
        return;
    }
    let count = pb::change_count();
    if count != st.last_change {
        st.last_change = count;
        st.last_copy = Some(Instant::now());
        on_change(cx);
    }
}

fn on_session_event(event: pb::SessionEvent, cx: &mut App) {
    match event {
        pb::SessionEvent::Locked => {
            // Catch a copy made just before locking, then read nothing until unlock.
            poll_once(cx);
            if let Some(st) = cx.try_global_mut::<ClipState>() {
                st.locked = true;
            }
        }
        pb::SessionEvent::Unlocked => {
            if let Some(st) = cx.try_global_mut::<ClipState>() {
                st.locked = false;
            }
            poll_once(cx);
            ensure_watcher(cx);
        }
        pb::SessionEvent::Woke | pb::SessionEvent::AppActivated => {
            poll_once(cx);
            ensure_watcher(cx);
        }
    }
}

/// Which app the copy came from: the declared source, else the frontmost app (or the
/// app Kestrel was opened over when Kestrel itself is frontmost).
fn source_app(declared: Option<String>, cx: &App) -> (String, String) {
    let front = kestrel_platform::input::frontmost_app()
        .filter(|a| a.pid != std::process::id() as i32)
        .or_else(|| shell::previous_app(cx));
    match (declared, front) {
        (Some(id), Some(f)) if f.bundle_id == id => (id, f.name),
        (Some(id), _) => {
            let name = id.rsplit('.').next().unwrap_or(&id).to_owned();
            (id, name)
        }
        (None, Some(f)) => (f.bundle_id, f.name),
        (None, None) => (String::new(), "Unknown".into()),
    }
}

fn on_change(cx: &mut App) {
    let snap = pb::read(MAX_IMAGE_BYTES, MAX_TEXT_BYTES);
    if snap.skip {
        return;
    }
    let settings = clip_settings(cx);
    let (app_id, app_name) = source_app(snap.source_bundle_id.clone(), cx);
    if settings.ignored_apps.iter().any(|a| a.bundle_id == app_id) {
        log::debug!("clipboard: ignored copy from {app_id}");
        return;
    }
    if snap.concealed && !settings.expire_concealed {
        return;
    }
    let crypto = state(cx).and_then(|s| s.crypto.clone());
    let epoch = state(cx).map_or(0, |s| s.epoch);
    let concealed = snap.concealed;
    let mut new = NewClip {
        app_id,
        app_name,
        concealed,
        ..Default::default()
    };

    if !snap.files.is_empty() {
        let text = snap
            .files
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n");
        new.kind = Some(Kind::Files);
        new.hash = store::hash_bytes(&[b"files", text.as_bytes()]);
        new.byte_len = text.len() as u64;
        new.text = text;
        insert(new, Vec::new(), epoch, cx);
    } else if snap.text.is_some() || snap.rtf.is_some() || snap.html.is_some() {
        // Convert / classify / hash / prepare blobs off the main thread.
        let input = TextInput {
            text: snap.text,
            rtf: snap.rtf,
            html: snap.html,
            app_id: new.app_id.clone(),
            strip_tracking: settings.strip_tracking,
            crypto: crypto.filter(|_| !concealed),
        };
        let image = snap.image;
        let task = cx
            .background_executor()
            .spawn(async move { prepare_text(input) });
        cx.spawn(async move |cx| {
            let prepared = task.await;
            cx.update(|cx| match prepared {
                Some(p) => {
                    new.kind = Some(p.kind);
                    new.hash = p.hash;
                    new.byte_len = p.byte_len;
                    new.rich = p.rich;
                    new.truncated = p.truncated;
                    new.text = p.text;
                    insert(new, p.blobs, epoch, cx);
                }
                // No text after conversion (e.g. an <img> fragment beside the PNG, as
                // browsers' "Copy Image" writes): record the image instead.
                None => {
                    if let Some(image) = image {
                        record_image(new, image, epoch, cx);
                    }
                }
            });
        })
        .detach();
    } else if let Some(image) = snap.image {
        record_image(new, image, epoch, cx);
    } else if let Some(len) = snap.text_skipped {
        log::info!("clipboard: {len} bytes of text not recorded (over the size limit)");
        set_notice(
            cx,
            format!(
                "Copied text not recorded: {} is over the {} limit",
                kestrel_core::format::megabytes(len as u64),
                kestrel_core::format::megabytes(MAX_TEXT_BYTES as u64)
            ),
        );
    }
}

/// Store an image clip: PNG encoding and hashing run off the main thread.
fn record_image(mut new: NewClip, image: pb::ImageData, epoch: u64, cx: &mut App) {
    let Some(crypto) = state(cx).and_then(|s| s.crypto.clone()) else {
        log::info!("clipboard: image not recorded (needs encrypted storage)");
        return;
    };
    if new.concealed {
        log::info!("clipboard: concealed image not recorded");
        return;
    }
    let task = cx.background_executor().spawn(async move {
        let png = if image.png {
            image.bytes
        } else {
            pb::to_png(&image.bytes)?
        };
        let hash = store::hash_bytes(&[b"png", &png]);
        Some((png_size(&png), hash, png))
    });
    cx.spawn(async move |cx| {
        if let Some((size, hash, png)) = task.await {
            cx.update(|cx| {
                new.kind = Some(Kind::Image);
                new.hash = hash;
                new.size = size;
                new.byte_len = png.len() as u64;
                insert(new, vec![(crypto.blob_name(hash, "png"), png)], epoch, cx);
            });
        }
    })
    .detach();
}

/// Pasteboard text forms, moved to a background task.
struct TextInput {
    text: Option<String>,
    rtf: Option<Vec<u8>>,
    html: Option<Vec<u8>>,
    app_id: String,
    strip_tracking: bool,
    /// Set when encrypted storage is available and the clip is not concealed: oversized
    /// text and rich text go to blobs. Otherwise only the inline prefix is kept.
    crypto: Option<Arc<Crypto>>,
}

/// What `prepare_text` produces for `insert`.
#[derive(Debug, PartialEq)]
struct PreparedText {
    kind: Kind,
    text: String,
    hash: u64,
    byte_len: u64,
    rich: Option<store::Rich>,
    truncated: bool,
    blobs: Vec<(String, Vec<u8>)>,
}

/// Plain text (or RTF/HTML converted to it), classified, tracking-stripped, hashed and
/// split into the inline prefix + blobs. Pure; runs on the background executor.
fn prepare_text(input: TextInput) -> Option<PreparedText> {
    let TextInput {
        text,
        rtf,
        html,
        app_id,
        strip_tracking,
        crypto,
    } = input;
    let mut text = text
        .or_else(|| {
            rtf.as_deref()
                .map(|r| classify::rtf_to_plain(&String::from_utf8_lossy(r)))
        })
        .or_else(|| {
            html.as_deref()
                .map(|h| classify::html_to_plain(&String::from_utf8_lossy(h)))
        })
        .filter(|t| !t.trim().is_empty())?;
    let kind = classify::classify(&text, &app_id);
    if kind == Kind::Link
        && strip_tracking
        && let Some(clean) = urlclean::strip_tracking(&text)
    {
        text = clean;
    }
    let hash = store::hash_bytes(&[text.as_bytes()]);
    let byte_len = text.len() as u64;
    let mut rich = None;
    let mut truncated = false;
    let mut blobs = Vec::new();
    if let Some(crypto) = crypto {
        let rich_bytes = rtf
            .map(|b| (store::Rich::Rtf, b))
            .or_else(|| html.map(|b| (store::Rich::Html, b)))
            .filter(|(_, b)| b.len() <= MAX_RICH_BYTES);
        if let Some((r, bytes)) = rich_bytes {
            rich = Some(r);
            blobs.push((crypto.blob_name(hash, r.ext()), bytes));
        }
        if text.len() > INLINE_CAP {
            // The full body moves into the blob; only the prefix is copied.
            let mut end = INLINE_CAP;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            let inline = text[..end].to_owned();
            truncated = true;
            blobs.push((crypto.blob_name(hash, "txt"), text.into_bytes()));
            text = inline;
        }
    } else {
        // No key: keep only the inline prefix (nothing may touch the disk).
        store::truncate_inline(&mut text, INLINE_CAP);
    }
    Some(PreparedText {
        kind,
        text,
        hash,
        byte_len,
        rich,
        truncated,
        blobs,
    })
}

fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[1..4] != b"PNG" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((w, h))
}

/// Add a prepared clip. `epoch` is the clear generation when the copy was read: work
/// that finishes after a clear is discarded instead of bringing cleared data back.
fn insert(new: NewClip, blobs: Vec<(String, Vec<u8>)>, epoch: u64, cx: &mut App) {
    let settings = clip_settings(cx);
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    if st.epoch != epoch {
        log::debug!("clipboard: dropping a clip read before history was cleared");
        return;
    }
    let pushed = st.history.push(new, now());
    let clip = st.history.get(pushed.id).cloned();
    if pushed.bumped {
        if let Some(c) = clip.filter(|c| persistable(c, &settings)) {
            record(
                cx,
                Rec::Bump {
                    id: c.id,
                    at: c.last_used,
                },
            );
        }
    } else if let Some(c) = clip {
        for (name, bytes) in blobs {
            send(cx, Op::Blob(name, bytes));
        }
        if persistable(&c, &settings) {
            record(cx, Rec::Put { clip: (*c).clone() });
        }
    }
    drop_clips(pushed.evicted, cx);
    cx.refresh_windows();
}

// ------------------------------------------------------------------ actions

/// Full content of a clip, loading blobs as needed.
struct Content {
    text: Option<String>,
    rich: Option<(store::Rich, Vec<u8>)>,
    png: Option<Vec<u8>>,
    files: Vec<PathBuf>,
    concealed: bool,
}

fn content(clip: &Clip, plain: bool, cx: &App) -> Option<Content> {
    let st = state(cx)?;
    let blob = |ext: &str| {
        let crypto = st.crypto.as_ref()?;
        persist::read_blob(&st.blob_dir, crypto, &crypto.blob_name(clip.hash, ext))
    };
    let mut c = Content {
        text: None,
        rich: None,
        png: None,
        files: Vec::new(),
        concealed: clip.concealed,
    };
    match clip.kind {
        Kind::Image => c.png = Some(blob("png")?),
        Kind::Files => {
            c.files = clip.text.lines().map(PathBuf::from).collect();
            c.text = Some(clip.text.to_string());
        }
        _ => {
            let full = clip
                .truncated
                .then(|| blob("txt").and_then(|b| String::from_utf8(b).ok()))
                .flatten();
            c.text = Some(full.unwrap_or_else(|| clip.text.to_string()));
            if !plain && let Some(r) = clip.rich {
                c.rich = blob(r.ext()).map(|b| (r, b));
            }
        }
    }
    Some(c)
}

/// Reader for an image clip's PNG (for the preview pane): the returned closure reads and
/// decrypts the blob and is meant to run off the main thread.
pub(crate) fn image_loader(
    id: ClipId,
    cx: &App,
) -> Option<impl FnOnce() -> Option<Vec<u8>> + Send + 'static> {
    let clip = get(id, cx).filter(|c| c.kind == Kind::Image)?;
    let st = state(cx)?;
    let crypto = st.crypto.clone()?;
    let dir = st.blob_dir.clone();
    let name = crypto.blob_name(clip.hash, "png");
    Some(move || persist::read_blob(&dir, &crypto, &name))
}

fn write_content(c: &Content) -> isize {
    let (rtf, html) = match &c.rich {
        Some((store::Rich::Rtf, b)) => (Some(b.as_slice()), None),
        Some((store::Rich::Html, b)) => (None, Some(b.as_slice())),
        None => (None, None),
    };
    pb::write(&Payload {
        text: c.text.as_deref(),
        rtf,
        html,
        png: c.png.as_deref(),
        files: &c.files,
        concealed: c.concealed,
    })
}

fn set_notice(cx: &mut App, text: impl Into<SharedString>) {
    if let Some(st) = cx.try_global_mut::<ClipState>() {
        st.notice = Some(text.into());
    }
    cx.refresh_windows();
}

/// Paste a clip into the app Kestrel was opened over. `plain` overrides the
/// "paste as plain text" setting (⇧↩ forces plain).
pub fn paste(id: ClipId, plain: Option<bool>, cx: &mut App) {
    let settings = clip_settings(cx);
    let Some(clip) = get(id, cx) else { return };
    let Some(data) = content(&clip, plain.unwrap_or(settings.paste_plain), cx) else {
        set_notice(cx, "That clip's data is missing");
        return;
    };
    let previous = state(cx)
        .and_then(|s| s.history.latest())
        .filter(|c| c.id != id)
        .cloned();
    let written = write_content(&data);
    if let Some(st) = cx.try_global_mut::<ClipState>() {
        st.last_change = written;
        st.history.bump(id, now());
        st.notice = None;
    }
    if persistable(&clip, &settings) {
        record(cx, Rec::Bump { id, at: now() });
    }
    let restore = settings
        .restore_after_paste
        .then(|| previous.and_then(|p| content(&p, settings.paste_plain, cx)))
        .flatten();
    // Posts ⌘V only if the target is frontmost and the clipboard still holds our write.
    let pasting = shell::paste_written(written, shell::previous_app(cx), cx);
    cx.spawn(async move |cx| {
        if let Err(err) = pasting.await {
            log::warn!("clipboard: not pasted ({err}); clip left on the clipboard");
            let notice = match err {
                shell::PasteError::Platform(_) => {
                    "Copied · press ⌘V (auto-paste needs Accessibility)"
                }
                _ => "Copied · press ⌘V to paste",
            };
            cx.update(|cx| set_notice(cx, notice));
            return;
        }
        if let Some(prev) = restore {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            if pb::change_count() == written {
                let count = write_content(&prev);
                cx.update(|cx| {
                    if let Some(st) = cx.try_global_mut::<ClipState>() {
                        st.last_change = count;
                    }
                });
            }
        }
    })
    .detach();
    cx.refresh_windows();
}

pub fn paste_latest(cx: &mut App) {
    if let Some(id) = state(cx).and_then(|s| s.history.latest()).map(|c| c.id) {
        paste(id, None, cx);
    }
}

pub fn toggle_pin(id: ClipId, cx: &mut App) {
    let settings = clip_settings(cx);
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    let Some(on) = st.history.get(id).map(|c| !c.pinned) else {
        return;
    };
    let result = st.history.set_pinned(id, on);
    let clip = st.history.get(id).cloned();
    match result {
        Err(store::PinsFull) => {
            set_notice(
                cx,
                format!("All {} pinned slots are used", settings.pinned_slots),
            );
            return;
        }
        Ok(evicted) => {
            cx.global_mut::<ClipState>().notice = None;
            drop_clips(evicted, cx);
            if let Some(c) = clip.filter(|c| !c.concealed) {
                if settings.persist_history {
                    record(cx, Rec::Pin { id, on });
                } else if on {
                    record(cx, Rec::Put { clip: (*c).clone() });
                } else {
                    record(cx, Rec::Del { id });
                }
            }
        }
    }
    cx.refresh_windows();
}

pub fn delete(id: ClipId, cx: &mut App) {
    let removed = cx
        .try_global_mut::<ClipState>()
        .and_then(|s| s.history.remove(id));
    if let Some(c) = removed {
        drop_clips(vec![c], cx);
    }
    cx.refresh_windows();
}

/// Clear history (pinned clips stay unless `include_pinned`). The deletion is queued
/// behind earlier writes, background work from before the clear is discarded, and the
/// outcome (or the failure) is shown as a notice. Without a writer the clear is applied
/// when storage opens, or, for "Clear All", by deleting the files directly.
pub fn clear(include_pinned: bool, cx: &mut App) {
    let Some(st) = cx.try_global_mut::<ClipState>() else {
        return;
    };
    st.epoch += 1;
    let gone = st.history.clear(!include_pinned);
    let has_writer = st.writer.is_some();
    let loading = st.loading;
    if !has_writer {
        st.pending_clear = Some(include_pinned || st.pending_clear == Some(true));
        if include_pinned && !loading {
            wipe_without_key(cx);
        }
        cx.refresh_windows();
        return;
    }
    let (ack, done) = async_channel::bounded(1);
    if include_pinned {
        send(cx, Op::Wipe(Some(ack)));
    } else {
        let names = orphaned_blobs(&gone, cx);
        send(cx, Op::ClearUnpinned(names, Some(ack)));
    }
    cx.spawn(async move |cx| {
        let notice = match done.recv().await {
            Ok(Ok(())) => "History cleared".to_owned(),
            Ok(Err(e)) => format!("Couldn't delete the history files: {e}"),
            Err(_) => "History cleared in this session only (storage closed)".to_owned(),
        };
        cx.update(|cx| set_notice(cx, notice));
    })
    .detach();
    cx.refresh_windows();
}

pub fn set_paused(paused: bool, cx: &mut App) {
    if let Some(st) = cx.try_global_mut::<ClipState>() {
        st.paused = paused;
        // Whatever is copied while paused is never recorded later.
        st.last_change = pb::change_count();
    }
    if !paused {
        ensure_watcher(cx);
    }
    cx.refresh_windows();
}

pub fn is_paused(cx: &App) -> bool {
    state(cx).is_some_and(|s| s.paused)
}

/// Re-read the pasteboard privacy setting (settings pane, on focus).
pub fn refresh_access(cx: &mut App) {
    if let Some(st) = cx.try_global_mut::<ClipState>() {
        st.access = pb::access();
    }
}

// ------------------------------------------------------------------ presentation

pub fn icon_for(clip: &Clip) -> &'static str {
    if clip.pinned {
        return "pin";
    }
    match clip.kind {
        Kind::Code | Kind::Shell => "code",
        Kind::Link => "link",
        Kind::Image => "image",
        Kind::Files => "file",
        Kind::Text => "text",
    }
}

/// One-line title: first non-empty line, or a description for images/files.
pub fn title(clip: &Clip) -> String {
    if clip.concealed {
        return "•••••••• (concealed)".into();
    }
    match clip.kind {
        Kind::Image => match clip.size {
            Some((w, h)) => format!("Image {w}×{h}"),
            None => "Image".into(),
        },
        Kind::Files => {
            let mut paths = clip.text.lines();
            let first = paths
                .next()
                .and_then(|p| p.rsplit('/').next())
                .unwrap_or("File")
                .to_owned();
            match paths.count() {
                0 => first,
                n => format!("{first} +{n}"),
            }
        }
        _ => {
            let line = clip
                .text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("");
            line.chars().take(120).collect()
        }
    }
}

pub fn size_label(clip: &Clip) -> String {
    let bytes = |n: u64| {
        if n >= 1024 * 1024 {
            kestrel_core::format::megabytes(n)
        } else {
            format!("{} KB", n.div_ceil(1024))
        }
    };
    match clip.kind {
        Kind::Image => bytes(clip.byte_len),
        Kind::Files => format!("{} items", clip.text.lines().count()),
        // Oversized text: the inline prefix is not the real length.
        _ if clip.byte_len > clip.text.len() as u64 => bytes(clip.byte_len),
        _ => format!("{} chars", clip.char_count()),
    }
}

pub fn kind_label(clip: &Clip) -> &'static str {
    classify::label(clip.kind, &clip.text)
}

pub fn at(secs: i64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs.max(0) as u64)
}

pub fn shortcut_label(cx: &App) -> String {
    shell::hotkey_label(QUICK_PASTE, cx).unwrap_or_else(|| "⌘⇧V".into())
}

// ------------------------------------------------------------------ module

#[derive(Default)]
pub struct ClipboardModule;

impl Module for ClipboardModule {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Clipboard"
    }
    fn icon(&self) -> &'static str {
        "clipboard"
    }

    fn activate(&self, cx: &mut App) {
        start(cx);
    }

    fn suspend(&self, cx: &mut App) {
        stop(cx);
    }

    fn card(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::card_view(window, cx)
    }

    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::pane_view(window, cx)
    }

    fn status(&self, cx: &App) -> Option<SharedString> {
        is_paused(cx).then(|| "Clipboard paused".into())
    }

    fn hotkeys(&self) -> Vec<Hotkey> {
        vec![Hotkey::new(
            QUICK_PASTE,
            "Clipboard quick paste",
            "cmd-shift-v",
            quick::toggle,
        )]
    }

    fn permissions(&self) -> &'static [Permission] {
        &[Permission::Accessibility]
    }

    fn commands(&self, cx: &App) -> Vec<Command> {
        const KW: &[&str] = &["clipboard", "clip", "paste", "copy", "history", "flycut"];
        let mut cmds = vec![
            Command::new(
                "clipboard.paste_latest",
                "Paste latest clip",
                "clipboard",
                |_, cx| paste_latest(cx),
            )
            .subtitle("Clipboard")
            .keywords(KW),
            Command::new(
                "clipboard.open",
                "Open clipboard history",
                "clipboard",
                |_, cx| quick::open(cx),
            )
            .subtitle(shortcut_label(cx))
            .keywords(KW),
            Command::new(
                "clipboard.clear",
                "Clear clipboard history",
                "trash",
                |_, cx| clear(false, cx),
            )
            .subtitle("Keeps pinned clips")
            .keywords(KW),
        ];
        let paused = is_paused(cx);
        cmds.push(
            Command::new(
                "clipboard.pause",
                if paused {
                    "Resume clipboard recording"
                } else {
                    "Pause clipboard recording"
                },
                "clipboard",
                move |_, cx| set_paused(!paused, cx),
            )
            .subtitle("Clipboard")
            .keywords(KW),
        );
        cmds
    }

    fn recent(&self, limit: usize, cx: &App) -> Vec<FeedItem> {
        let Some(st) = state(cx) else {
            return Vec::new();
        };
        st.history
            .iter()
            .take(limit)
            .map(|c| FeedItem {
                module: ID,
                key: c.id,
                kind: FeedKind::Clip,
                icon: icon_for(c),
                title: title(c),
                subtitle: format!("{} · {}", c.app_name, size_label(c)),
                at: at(c.last_used),
                pinned: c.pinned,
            })
            .collect()
    }

    fn open_item(&self, key: u64, _window: &mut Window, cx: &mut App) {
        paste(key, None, cx);
    }

    fn primary_action(&self, cx: &App) -> Option<Command> {
        if state(cx)?.history.is_empty() {
            return None;
        }
        Some(
            Command::new(
                "clipboard.paste_latest",
                "Paste Latest",
                "clipboard",
                |_, cx| paste_latest(cx),
            )
            .subtitle("Clipboard"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_and_round_trip() {
        let d = ClipboardSettings::default();
        assert_eq!(d.history_limit, 200);
        assert_eq!(d.pinned_slots, 10);
        assert_eq!(d.limits().ram_bytes, 4 * 1024 * 1024);
        assert!(
            d.ignored_apps
                .iter()
                .any(|a| a.bundle_id == "com.bitwarden.desktop")
        );
        let mut all = kestrel_core::Settings::default();
        all.set_module(ID, &d);
        assert_eq!(all.module::<ClipboardSettings>(ID), d);
    }

    #[test]
    fn png_header_size() {
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13];
        png.extend(b"IHDR");
        png.extend(1280u32.to_be_bytes());
        png.extend(720u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1280, 720)));
        assert_eq!(png_size(b"nope"), None);
    }

    fn input(text: Option<&str>, persist: bool) -> TextInput {
        TextInput {
            text: text.map(str::to_owned),
            rtf: None,
            html: None,
            app_id: String::new(),
            strip_tracking: true,
            crypto: persist.then(|| Arc::new(Crypto::new(&[1; 32]))),
        }
    }

    #[test]
    fn image_only_html_yields_no_text_so_the_image_is_recorded() {
        // What browsers put beside the PNG on "Copy Image": `on_change` falls through to
        // the image when this returns None.
        let mut i = input(None, true);
        i.html = Some(br#"<meta charset='utf-8'><img src="https://x.y/a.png">"#.to_vec());
        assert!(prepare_text(i).is_none());
    }

    fn text_clip(id: ClipId, text: &str, kind: Kind) -> Clip {
        Clip {
            id,
            hash: store::hash_bytes(&[text.as_bytes()]),
            created: 0,
            last_used: 0,
            kind,
            pinned: false,
            concealed: false,
            truncated: true,
            rich: Some(store::Rich::Html),
            size: None,
            byte_len: 0,
            app_id: "".into(),
            app_name: "".into(),
            text: text.into(),
            chars: 0,
        }
    }

    #[test]
    fn blobs_shared_with_live_clips_are_kept() {
        let crypto = Crypto::new(&[2; 32]);
        // Same content, classified differently: two clips, one set of blob files.
        let survivor = text_clip(1, "same", Kind::Text);
        let gone = vec![
            Arc::new(text_clip(2, "same", Kind::Code)),
            Arc::new(text_clip(3, "other", Kind::Text)),
        ];
        let names = unshared_blobs(&gone, [&survivor].into_iter(), &crypto);
        assert_eq!(names.len(), 2, "only the other clip's txt + html");
        let survivor_names = persist::blob_names(&survivor, &crypto);
        assert!(names.iter().all(|n| !survivor_names.contains(n)));
        assert_eq!(unshared_blobs(&gone, std::iter::empty(), &crypto).len(), 4);
    }

    #[test]
    fn pending_clear_applies_to_loaded_clips() {
        let mut pinned = text_clip(1, "p", Kind::Text);
        pinned.pinned = true;
        let loaded = vec![pinned, text_clip(2, "u", Kind::Text)];
        let mut c = loaded.clone();
        apply_pending_clear(&mut c, None);
        assert_eq!(c.len(), 2);
        apply_pending_clear(&mut c, Some(false));
        assert_eq!(c.iter().map(|c| c.id).collect::<Vec<_>>(), [1]);
        apply_pending_clear(&mut c, Some(true));
        assert!(c.is_empty());
    }

    #[test]
    fn prepare_text_splits_large_text_into_prefix_and_blob() {
        let big = "é".repeat(INLINE_CAP); // 2 bytes each: twice the cap
        let p = prepare_text(input(Some(&big), true)).unwrap();
        assert!(p.truncated);
        assert!(p.text.len() <= INLINE_CAP && big.starts_with(&p.text));
        assert_eq!(p.byte_len, big.len() as u64);
        assert_eq!(p.blobs.len(), 1);
        assert_eq!(p.blobs[0].1, big.as_bytes());
        // Without storage only the prefix survives and nothing is queued for disk.
        let p = prepare_text(input(Some(&big), false)).unwrap();
        assert!(p.blobs.is_empty() && p.text.len() <= INLINE_CAP);
    }

    #[test]
    fn prepare_text_falls_back_to_rich_forms_and_strips_tracking() {
        let mut i = input(None, true);
        i.rtf = Some(br"{\rtf1 caf\u233? ok}".to_vec());
        let p = prepare_text(i).unwrap();
        assert_eq!(
            (p.text.as_str(), p.rich),
            ("café ok", Some(store::Rich::Rtf))
        );
        let p = prepare_text(input(Some("https://x.y/a?utm_source=z&id=1"), true)).unwrap();
        assert_eq!(
            (p.kind, p.text.as_str()),
            (Kind::Link, "https://x.y/a?id=1")
        );
        assert!(prepare_text(input(Some("  \n "), true)).is_none());
    }

    #[test]
    fn ram_clips_merge_after_loaded_ones() {
        let clip = |id, text: &str| Clip {
            id,
            hash: store::hash_bytes(&[text.as_bytes()]),
            created: 0,
            last_used: 0,
            kind: Kind::Text,
            pinned: false,
            concealed: false,
            truncated: false,
            rich: None,
            size: None,
            byte_len: 0,
            app_id: "".into(),
            app_name: "".into(),
            text: text.into(),
            chars: 0,
        };
        let merged = merge_ram_clips(
            vec![clip(4, "disk"), clip(9, "both")],
            vec![clip(1, "ram"), clip(2, "both")],
        );
        let ids: Vec<_> = merged.iter().map(|c| (c.id, c.text.to_string())).collect();
        assert_eq!(
            ids,
            [(4, "disk".into()), (9, "both".into()), (10, "ram".into())]
        );
    }

    #[test]
    fn titles() {
        let mut c = Clip {
            id: 1,
            hash: 0,
            created: 0,
            last_used: 0,
            kind: Kind::Files,
            pinned: false,
            concealed: false,
            truncated: false,
            rich: None,
            size: None,
            byte_len: 0,
            app_id: "".into(),
            app_name: "".into(),
            text: "/a/b/one.txt\n/a/two.txt".into(),
            chars: 0,
        };
        assert_eq!(title(&c), "one.txt +1");
        c.kind = Kind::Text;
        c.text = "\n  first line  \nsecond".into();
        assert_eq!(title(&c), "first line");
        c.concealed = true;
        assert!(title(&c).contains("concealed"));
    }
}
