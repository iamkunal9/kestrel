//! A `std::fs` implementation of [`FsOps`] for tests over temp directories.

use crate::fs::FsOps;
use kestrel_platform::fsindex::{AppInfo, Decide, EntryKind, NO_PARENT, Visit, Walk, WalkEntry};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

#[derive(Default)]
pub(crate) struct StdFs {
    pub apps: Vec<AppInfo>,
    pub event_id: AtomicU64,
    pub uuid: Mutex<Option<String>>,
    /// Number of `walk` calls (full crawls and subtree walks).
    pub walks: AtomicUsize,
}

fn mtime_of(md: &std::fs::Metadata) -> u32 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs().min(u64::from(u32::MAX)) as u32)
}

fn kind_of(ft: std::fs::FileType) -> EntryKind {
    if ft.is_symlink() {
        EntryKind::Symlink
    } else if ft.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    }
}

impl FsOps for StdFs {
    fn walk(&self, roots: &[PathBuf], decide: &Decide, cancel: &AtomicBool) -> Walk {
        self.walks.fetch_add(1, Ordering::Relaxed);
        let mut entries = Vec::new();
        let mut errors = 0;
        for root in roots {
            let Ok(md) = std::fs::metadata(root) else {
                errors += 1;
                continue;
            };
            entries.push(WalkEntry {
                parent: NO_PARENT,
                name: root.to_string_lossy().into_owned(),
                kind: EntryKind::Dir,
                mtime: mtime_of(&md),
            });
            let mut stack = vec![(root.clone(), (entries.len() - 1) as u32, 0u32)];
            while let Some((dir, id, depth)) = stack.pop() {
                if cancel.load(Ordering::Relaxed) {
                    return Walk { entries, errors };
                }
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    errors += 1;
                    continue;
                };
                for de in rd.flatten() {
                    let Ok(md) = de.path().symlink_metadata() else {
                        continue;
                    };
                    let name = de.file_name().to_string_lossy().into_owned();
                    let path = de.path();
                    let mut kind = kind_of(md.file_type());
                    let mut descend = false;
                    if kind == EntryKind::Dir {
                        match decide(&name, &path, depth + 1) {
                            Visit::Skip => continue,
                            Visit::Leaf => kind = EntryKind::Bundle,
                            Visit::Descend => descend = true,
                        }
                    }
                    entries.push(WalkEntry {
                        parent: id,
                        name,
                        kind,
                        mtime: mtime_of(&md),
                    });
                    if descend {
                        stack.push((path, (entries.len() - 1) as u32, depth + 1));
                    }
                }
            }
        }
        Walk { entries, errors }
    }

    fn list_dir(&self, dir: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>> {
        let mut out = Vec::new();
        for de in std::fs::read_dir(dir)? {
            let de = de?;
            let md = de.path().symlink_metadata()?;
            out.push((
                de.file_name().to_string_lossy().into_owned(),
                kind_of(md.file_type()),
                mtime_of(&md),
            ));
        }
        Ok(out)
    }

    fn current_event_id(&self) -> u64 {
        self.event_id.load(Ordering::Relaxed)
    }

    fn history_uuid(&self, _: &Path) -> Option<String> {
        self.uuid.lock().unwrap().clone()
    }

    fn list_apps(&self) -> Vec<AppInfo> {
        self.apps.clone()
    }
}
