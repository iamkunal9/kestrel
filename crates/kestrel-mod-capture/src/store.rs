//! Recent shots for the popover feed, persisted as a small JSON list next to settings.
//! Shots are recorded here (not by clipboard history, which skips Kestrel's own writes).
//!
//! The list is read once (off the main thread) when the module activates; the feed and
//! search read only memory. Entries whose file is gone are pruned off the main thread
//! when the popover opens, never while rendering (a save folder on an unmounted volume
//! would block `stat`).

use gpui::{AnyWindowHandle, App, Global, Window};
use kestrel_core::{FeedItem, FeedKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::geometry::{bytes_label, size_label};

const KEEP: usize = 50;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub key: u64,
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub bytes: u64,
    pub annotated: bool,
    /// Seconds since the Unix epoch.
    pub at: u64,
}

impl Shot {
    pub fn subtitle(&self) -> String {
        let mut s = size_label(self.width, self.height);
        if self.annotated {
            s.push_str(" · Annotated");
        }
        s.push_str(" · ");
        s.push_str(&bytes_label(self.bytes));
        s
    }

    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Screenshot".into())
    }

    pub fn feed_item(&self) -> FeedItem {
        FeedItem {
            module: crate::ID,
            key: self.key,
            kind: FeedKind::Shot,
            icon: "image",
            title: self.title(),
            subtitle: self.subtitle(),
            // Checked: a damaged `shots.json` must not overflow `SystemTime` (which
            // aborts under `panic = "abort"`). `load` already drops such rows.
            at: time_of(self.at).unwrap_or(SystemTime::UNIX_EPOCH),
            pinned: false,
        }
    }
}

/// `at` as a `SystemTime`, or `None` if it does not fit.
fn time_of(secs: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

/// A row from `shots.json` is usable only if its timestamp fits in `SystemTime` and is
/// not absurdly far in the future (a day of clock skew is tolerated), and it has a path.
fn plausible(shot: &Shot, now: u64) -> bool {
    time_of(shot.at).is_some()
        && shot.at <= now.saturating_add(86_400)
        && !shot.path.as_os_str().is_empty()
}

#[derive(Default)]
pub struct ShotStore {
    shots: Vec<Shot>,
    loaded: bool,
    /// Popover window the card was last drawn in (a new one = the popover opened).
    popover: Option<AnyWindowHandle>,
    pruning: bool,
}
impl Global for ShotStore {}

fn file() -> PathBuf {
    kestrel_platform::data_dir().join("shots.json")
}

fn load(path: &Path) -> Vec<Shot> {
    let shots: Vec<Shot> = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let now = now_secs();
    let before = shots.len();
    let shots: Vec<Shot> = shots.into_iter().filter(|s| plausible(s, now)).collect();
    if shots.len() != before {
        log::warn!(
            "{}: dropped {} entries with an invalid timestamp or path",
            path.display(),
            before - shots.len()
        );
    }
    shots
}

fn save(path: &Path, shots: &[Shot]) {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec(shots).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, path)
    };
    if let Err(e) = write() {
        log::warn!("saving {}: {e}", path.display());
    }
}

/// Read `shots.json` in the background (module activation).
pub fn init(cx: &mut App) {
    if cx.try_global::<ShotStore>().is_some_and(|s| s.loaded) {
        return;
    }
    cx.default_global::<ShotStore>();
    let read = cx.background_executor().spawn(async { load(&file()) });
    cx.spawn(async move |cx| {
        let shots = read.await;
        cx.update(|cx| {
            let s = cx.default_global::<ShotStore>();
            // Shots saved while loading win over the file's copy.
            let fresh = std::mem::take(&mut s.shots);
            let (shots, evicted) = merge(shots, fresh);
            s.shots = shots;
            s.loaded = true;
            if !evicted.is_empty() {
                save(&file(), &s.shots);
            }
            delete_owned_files(evicted, cx);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Add `fresh` (replacing same key or path), keep the newest [`KEEP`]. Returns the kept
/// list and the evicted entries.
fn merge(mut old: Vec<Shot>, fresh: Vec<Shot>) -> (Vec<Shot>, Vec<Shot>) {
    for shot in fresh {
        old.retain(|x| x.key != shot.key && x.path != shot.path);
        old.push(shot);
    }
    let overflow = old.len().saturating_sub(KEEP);
    let evicted = old.drain(..overflow).collect();
    (old, evicted)
}

/// Kestrel's own recent-shots folder (used when "save to folder" is off).
pub fn owned_dir() -> PathBuf {
    kestrel_platform::data_dir().join("Shots")
}

/// Whether `path` is a screenshot Kestrel wrote into `owned` (its private folder): a
/// direct child named like `file_name` produces. Paths in user-chosen folders, or that
/// merely appear in (editable) `shots.json`, are never deleted.
fn is_owned_file(path: &Path, owned: &Path) -> bool {
    let named_ours = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("Kestrel ") && (n.ends_with(".png") || n.ends_with(".jpg")));
    named_ours
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        && path.parent() == Some(owned)
}

/// Delete evicted shots' files that live in Kestrel's own folder (off the main thread).
/// Without this, private shots past the 50 kept would stay on disk, unreachable.
fn delete_owned_files(evicted: Vec<Shot>, cx: &App) {
    let owned = owned_dir();
    let paths: Vec<PathBuf> = evicted
        .into_iter()
        .map(|s| s.path)
        .filter(|p| is_owned_file(p, &owned))
        .collect();
    if paths.is_empty() {
        return;
    }
    cx.background_executor()
        .spawn(async move {
            for p in paths {
                if let Err(e) = std::fs::remove_file(&p)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    log::warn!("removing evicted shot: {e}");
                }
            }
        })
        .detach();
}

/// Forget every recent shot and delete the files in Kestrel's own folder (Settings ›
/// Screenshots › Clear recent shots). Files saved to a user-chosen folder are kept.
pub fn clear(cx: &mut App) {
    let s = cx.default_global::<ShotStore>();
    let shots = std::mem::take(&mut s.shots);
    save(&file(), &s.shots);
    delete_owned_files(shots, cx);
    // Also files left behind by earlier versions, which never deleted evicted shots.
    let owned = owned_dir();
    cx.background_executor()
        .spawn(async move {
            let Ok(entries) = std::fs::read_dir(&owned) else {
                return;
            };
            for e in entries.flatten() {
                let p = e.path();
                if is_owned_file(&p, &owned) {
                    let _ = std::fs::remove_file(&p);
                }
            }
        })
        .detach();
    cx.refresh_windows();
}

/// Number of recent shots (for the Clear button's state).
pub fn count(cx: &App) -> usize {
    cx.try_global::<ShotStore>().map_or(0, |s| s.shots.len())
}

/// Newest first, from memory only.
pub fn recent(limit: usize, cx: &App) -> Vec<Shot> {
    cx.try_global::<ShotStore>()
        .map(|s| s.shots.iter().rev().take(limit).cloned().collect())
        .unwrap_or_default()
}

pub fn get(key: u64, cx: &App) -> Option<Shot> {
    cx.try_global::<ShotStore>()?
        .shots
        .iter()
        .find(|s| s.key == key)
        .cloned()
}

/// Insert or replace (same key) and persist.
pub fn upsert(shot: Shot, cx: &mut App) {
    let s = cx.default_global::<ShotStore>();
    let (shots, evicted) = merge(std::mem::take(&mut s.shots), vec![shot]);
    s.shots = shots;
    if s.loaded {
        save(&file(), &s.shots);
    }
    delete_owned_files(evicted, cx);
    cx.refresh_windows();
}

/// Called when the card is drawn: on the first draw in a new popover window, drop
/// entries whose file no longer exists (checked off the main thread).
pub fn note_popover(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    let s = cx.default_global::<ShotStore>();
    if s.popover == Some(handle) || !s.loaded || s.pruning {
        return;
    }
    s.popover = Some(handle);
    s.pruning = true;
    let paths: Vec<(u64, PathBuf)> = s.shots.iter().map(|x| (x.key, x.path.clone())).collect();
    let check = cx.background_executor().spawn(async move {
        paths
            .into_iter()
            .filter(|(_, p)| !p.exists())
            .map(|(k, _)| k)
            .collect::<Vec<u64>>()
    });
    cx.spawn(async move |cx| {
        let missing = check.await;
        cx.update(|cx| {
            let s = cx.default_global::<ShotStore>();
            s.pruning = false;
            if missing.is_empty() {
                return;
            }
            s.shots.retain(|x| !missing.contains(&x.key));
            save(&file(), &s.shots);
            cx.refresh_windows();
        });
    })
    .detach();
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Unique-ish key from time + a counter.
pub fn new_key() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ N.fetch_add(1, Ordering::Relaxed)
}

/// "Kestrel 2026-12-19 at 14.05.12.png" in the local time zone.
pub fn file_name(at: SystemTime, ext: &str) -> String {
    let secs = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = local_parts(secs);
    format!("Kestrel {y:04}-{mo:02}-{d:02} at {h:02}.{mi:02}.{s:02}.{ext}")
}

/// `name` for `n == 1`, otherwise `name` with "-n" before the extension.
pub fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_owned();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}-{n}.{ext}"),
        None => format!("{name}-{n}"),
    }
}

fn local_parts(secs: u64) -> (i32, u32, u32, u32, u32, u32) {
    libc_time::local(secs as i64)
}

mod libc_time {
    /// (year, month, day, hour, minute, second) in local time: the UTC offset is derived
    /// from the platform's local hour/minute, then the civil date is computed in Rust.
    pub fn local(t: i64) -> (i32, u32, u32, u32, u32, u32) {
        let (lh, lm) = kestrel_platform::local_hour_minute(
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(t.max(0) as u64),
        );
        let utc_min = t.rem_euclid(86_400) / 60;
        let mut offset = (lh as i64 * 60 + lm as i64) - utc_min;
        if offset > 14 * 60 {
            offset -= 24 * 60;
        } else if offset < -12 * 60 {
            offset += 24 * 60;
        }
        let lt = t + offset * 60;
        let days = lt.div_euclid(86_400);
        let sod = lt.rem_euclid(86_400);
        let (y, mo, d) = civil_from_days(days);
        (
            y,
            mo,
            d,
            (sod / 3600) as u32,
            (sod % 3600 / 60) as u32,
            (sod % 60) as u32,
        )
    }

    /// Howard Hinnant's days → civil date.
    pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
        let z = z + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitle_matches_design() {
        let s = Shot {
            key: 1,
            path: "/tmp/Checkout_flow_crop.png".into(),
            width: 1280,
            height: 720,
            scale: 2.,
            bytes: 240 * 1024,
            annotated: true,
            at: 0,
        };
        assert_eq!(s.subtitle(), "1280×720 · Annotated · 240 KB");
        assert_eq!(s.title(), "Checkout_flow_crop.png");
        assert_eq!(s.feed_item().kind, FeedKind::Shot);
    }

    #[test]
    fn numbered_names_and_merge() {
        assert_eq!(numbered("Kestrel a.png", 1), "Kestrel a.png");
        assert_eq!(numbered("Kestrel a.png", 3), "Kestrel a-3.png");
        assert_eq!(numbered("noext", 2), "noext-2");
        let shot = |key, path: &str| Shot {
            key,
            path: path.into(),
            width: 1,
            height: 1,
            scale: 1.,
            bytes: 1,
            annotated: false,
            at: 0,
        };
        let (merged, evicted) = merge(vec![shot(1, "/a"), shot(2, "/b")], vec![shot(3, "/a")]);
        assert_eq!(merged.iter().map(|s| s.key).collect::<Vec<_>>(), [2, 3]);
        assert!(evicted.is_empty());
        let old: Vec<Shot> = (0..KEEP as u64)
            .map(|k| shot(k, &format!("/{k}")))
            .collect();
        let (merged, evicted) = merge(old, vec![shot(99, "/new")]);
        assert_eq!(merged.len(), KEEP);
        assert_eq!(evicted.iter().map(|s| s.key).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn only_kestrel_files_in_its_own_folder_are_deletable() {
        let owned = Path::new("/data/Kestrel/Shots");
        let ok = owned.join("Kestrel 2026-12-19 at 14.05.12.png");
        assert!(is_owned_file(&ok, owned));
        assert!(is_owned_file(&owned.join("Kestrel a-2.jpg"), owned));
        // User folders, other names, traversal and nested paths are never touched.
        assert!(!is_owned_file(
            Path::new("/Users/me/Desktop/Kestrel a.png"),
            owned
        ));
        assert!(!is_owned_file(&owned.join("notes.txt"), owned));
        assert!(!is_owned_file(&owned.join("Kestrel a.txt"), owned));
        assert!(!is_owned_file(&owned.join("sub/Kestrel a.png"), owned));
        assert!(!is_owned_file(
            Path::new("/data/Kestrel/Shots/../Kestrel a.png"),
            owned
        ));
    }

    #[test]
    fn bad_timestamps_are_dropped_on_load_and_never_overflow() {
        let dir = std::env::temp_dir().join(format!("kestrel-shots-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shots.json");
        let now = now_secs();
        let row = |key: u64, at: u64| {
            format!(
                r#"{{"key":{key},"path":"/tmp/{key}.png","width":1,"height":1,"scale":1.0,"bytes":1,"annotated":false,"at":{at}}}"#
            )
        };
        let json = format!(
            "[{},{},{},{}]",
            row(1, u64::MAX),
            row(2, now + 10 * 86_400),
            row(3, 0),
            row(4, now)
        );
        std::fs::write(&path, json).unwrap();
        let keys: Vec<u64> = load(&path).iter().map(|s| s.key).collect();
        assert_eq!(keys, [3, 4]);
        std::fs::remove_dir_all(dir).unwrap();
        // Even a row that bypassed `load` renders without panicking.
        let s = Shot {
            key: 1,
            path: "/tmp/x.png".into(),
            width: 1,
            height: 1,
            scale: 1.,
            bytes: 1,
            annotated: false,
            at: u64::MAX,
        };
        assert_eq!(s.feed_item().at, SystemTime::UNIX_EPOCH);
    }

    #[test]
    fn civil_dates() {
        assert_eq!(libc_time::civil_from_days(0), (1970, 1, 1));
        assert_eq!(libc_time::civil_from_days(20_806), (2026, 12, 19));
    }

    #[test]
    fn persists_round_trip() {
        let dir = std::env::temp_dir().join(format!("kestrel-shots-{}", std::process::id()));
        let path = dir.join("shots.json");
        let shot = Shot {
            key: 7,
            path: "/tmp/a.png".into(),
            width: 2,
            height: 3,
            scale: 1.,
            bytes: 10,
            annotated: false,
            at: 5,
        };
        save(&path, std::slice::from_ref(&shot));
        assert_eq!(load(&path), vec![shot]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
