//! Launcher file index: OS layer (ADR-0072). getattrlistbulk walker, FSEvents stream,
//! app enumeration, open / reveal / icons. STUB: implemented in a follow-up change.

use crate::PlatformError;
use crate::fsindex::{AppInfo, Decide, EntryKind, FsEvent, Walk};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub fn walk(_roots: &[PathBuf], _threads: usize, _decide: &Decide, _cancel: &AtomicBool) -> Walk {
    Walk {
        entries: Vec::new(),
        errors: 0,
    }
}

pub fn list_dir(_dir: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>> {
    Ok(Vec::new())
}

pub struct FsWatch;

impl FsWatch {
    pub fn start(
        _paths: &[PathBuf],
        _since: Option<u64>,
        _latency: Duration,
        _events: async_channel::Sender<FsEvent>,
    ) -> Result<Self, PlatformError> {
        Err(PlatformError("FsWatch not implemented yet".into()))
    }
    pub fn flush(&self) {}
    pub fn last_event_id(&self) -> u64 {
        0
    }
}

pub fn current_event_id() -> u64 {
    0
}

pub fn history_uuid(_path: &Path) -> Option<String> {
    None
}

pub fn list_apps() -> Vec<AppInfo> {
    Vec::new()
}

pub fn open(_path: &Path) -> Result<(), PlatformError> {
    Err(PlatformError("open not implemented yet".into()))
}

pub fn reveal(_path: &Path) {}

pub fn icon_png(_path: &Path, _px: u32) -> Option<Vec<u8>> {
    None
}
