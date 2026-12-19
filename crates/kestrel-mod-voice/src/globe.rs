//! Globe (fn) key onboarding (ADR-0016, ADR-0033): show what the key does, set it to
//! "Do Nothing" so a short press does not open the emoji picker, and restore the user's
//! original choice from an on-disk backup (never only in memory: a crash would otherwise
//! leave us snapshotting our own value).

use kestrel_platform::voice;
use std::path::{Path, PathBuf};

pub const DO_NOTHING: i64 = 0;

pub fn label(value: Option<i64>) -> &'static str {
    match value {
        Some(0) => "Do Nothing",
        Some(1) => "Change Input Source",
        None | Some(2) => "Show Emoji & Symbols",
        Some(3) => "Start Dictation",
        Some(_) => "Custom",
    }
}

pub fn current() -> Option<i64> {
    voice::fn_usage()
}

fn backup_path() -> PathBuf {
    kestrel_platform::data_dir().join("globe-key-backup.txt")
}

/// The saved original: `Some(None)` = the key was unset.
pub fn read_backup(path: &Path) -> Option<Option<i64>> {
    let text = std::fs::read_to_string(path).ok()?;
    match text.trim() {
        "unset" => Some(None),
        n => n.parse().ok().map(Some),
    }
}

pub fn write_backup(path: &Path, value: Option<i64>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = value.map_or("unset".to_owned(), |v| v.to_string());
    std::fs::write(path, text)
}

pub fn backup() -> Option<Option<i64>> {
    read_backup(&backup_path())
}

/// Set the Globe key to Do Nothing, saving the original first (only once).
/// Ok(true) = applied now; Ok(false) = applies after logging out.
pub fn set_do_nothing() -> Result<bool, String> {
    let path = backup_path();
    if read_backup(&path).is_none() {
        write_backup(&path, current()).map_err(|e| format!("saving backup: {e}"))?;
    }
    Ok(voice::set_fn_usage(Some(DO_NOTHING)))
}

/// Put the original action back and forget the backup.
pub fn restore() -> Result<bool, String> {
    let path = backup_path();
    let original = read_backup(&path).ok_or("no saved Globe key setting")?;
    let live = voice::set_fn_usage(original);
    let _ = std::fs::remove_file(path);
    Ok(live)
}

/// `(current, backup)` for rendering: re-read at most every 2 s so scrolling the Voice
/// pane never hits CFPreferences and the disk per frame (perf, 2026-12-19).
pub fn cached() -> (Option<i64>, Option<Option<i64>>) {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type Entry = (Instant, Option<i64>, Option<Option<i64>>);
    static CACHE: Mutex<Option<Entry>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match &*guard {
        Some((at, cur, bak)) if at.elapsed() < Duration::from_secs(2) => (*cur, *bak),
        _ => {
            let (cur, bak) = (current(), backup());
            *guard = Some((Instant::now(), cur, bak));
            (cur, bak)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_round_trip() {
        let path = std::env::temp_dir().join(format!("kestrel-globe-{}.txt", std::process::id()));
        assert_eq!(read_backup(&path), None);
        write_backup(&path, Some(2)).unwrap();
        assert_eq!(read_backup(&path), Some(Some(2)));
        write_backup(&path, None).unwrap();
        assert_eq!(read_backup(&path), Some(None));
        std::fs::remove_file(path).unwrap();
        assert_eq!(label(None), "Show Emoji & Symbols");
        assert_eq!(label(Some(0)), "Do Nothing");
    }
}
