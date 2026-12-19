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
    let live = voice::set_fn_usage(Some(DO_NOTHING));
    refresh();
    Ok(live)
}

/// Put the original action back and forget the backup.
pub fn restore() -> Result<bool, String> {
    let path = backup_path();
    let original = read_backup(&path).ok_or("no saved Globe key setting")?;
    let live = voice::set_fn_usage(original);
    let _ = std::fs::remove_file(path);
    refresh();
    Ok(live)
}

type State = (Option<i64>, Option<Option<i64>>);
static CACHE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

/// `(current, backup)` for rendering, without I/O: `None` until the first `refresh`.
/// Refreshed after every set/restore and when the Voice pane opens (ADR-0050).
pub fn cached() -> Option<State> {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Re-read CFPreferences and the backup file into the cache (any thread).
pub fn refresh() {
    let state = (current(), backup());
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(state);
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
