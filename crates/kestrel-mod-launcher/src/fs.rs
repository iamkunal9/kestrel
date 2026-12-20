//! The OS operations the engine needs, behind a trait so tests can inject fakes.

use kestrel_platform::fsindex::{self, AppInfo, Decide, EntryKind, Walk};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// File-system operations used by the engine. All of them may block.
pub trait FsOps: Send + Sync {
    /// Crawl `roots`, asking `decide` about every directory below them.
    fn walk(&self, roots: &[PathBuf], decide: &Decide, cancel: &AtomicBool) -> Walk;
    /// The direct children of `dir`: `(name, kind, mtime)`.
    fn list_dir(&self, dir: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>>;
    /// Newest FSEvents ID system-wide (0 when unknown).
    fn current_event_id(&self) -> u64;
    /// Identity of the FSEvents history of the volume holding `path`.
    fn history_uuid(&self, path: &Path) -> Option<String>;
    /// Installed applications.
    fn list_apps(&self) -> Vec<AppInfo>;
}

/// The real OS, through `kestrel_platform::fsindex`.
pub struct SystemFs {
    /// Crawl worker threads (the research measured 4 as the efficient point).
    pub threads: usize,
}

impl Default for SystemFs {
    fn default() -> Self {
        Self { threads: 4 }
    }
}

impl FsOps for SystemFs {
    fn walk(&self, roots: &[PathBuf], decide: &Decide, cancel: &AtomicBool) -> Walk {
        fsindex::walk(roots, self.threads, decide, cancel)
    }
    fn list_dir(&self, dir: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>> {
        fsindex::list_dir(dir)
    }
    fn current_event_id(&self) -> u64 {
        fsindex::current_event_id()
    }
    fn history_uuid(&self, path: &Path) -> Option<String> {
        fsindex::history_uuid(path)
    }
    fn list_apps(&self) -> Vec<AppInfo> {
        fsindex::list_apps()
    }
}
