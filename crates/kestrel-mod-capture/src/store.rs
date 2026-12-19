//! Recent shots for the popover feed, persisted as a small JSON list next to settings.
//! Shots are recorded here (not by clipboard history, which skips Kestrel's own writes).

use gpui::{App, Global};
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
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(self.at),
            pinned: false,
        }
    }
}

#[derive(Default)]
pub struct ShotStore {
    shots: Vec<Shot>,
    loaded: bool,
}
impl Global for ShotStore {}

fn file() -> PathBuf {
    kestrel_platform::data_dir().join("shots.json")
}

fn load(path: &Path) -> Vec<Shot> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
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

fn store(cx: &mut App) -> &mut ShotStore {
    let s = cx.default_global::<ShotStore>();
    if !s.loaded {
        s.shots = load(&file());
        s.loaded = true;
    }
    s
}

/// Newest first; drops entries whose file is gone.
pub fn recent(limit: usize, cx: &App) -> Vec<Shot> {
    let shots = match cx.try_global::<ShotStore>() {
        Some(s) if s.loaded => s.shots.clone(),
        _ => load(&file()),
    };
    shots
        .into_iter()
        .rev()
        .filter(|s| s.path.exists())
        .take(limit)
        .collect()
}

pub fn get(key: u64, cx: &mut App) -> Option<Shot> {
    store(cx).shots.iter().find(|s| s.key == key).cloned()
}

/// Insert or replace (same key) and persist.
pub fn upsert(shot: Shot, cx: &mut App) {
    let s = store(cx);
    s.shots.retain(|x| x.key != shot.key && x.path != shot.path);
    s.shots.push(shot);
    let overflow = s.shots.len().saturating_sub(KEEP);
    s.shots.drain(..overflow);
    save(&file(), &s.shots);
    cx.refresh_windows();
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
