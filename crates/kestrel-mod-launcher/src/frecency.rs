//! Frecency: how often and how recently each item was opened from the launcher, with
//! exponential decay (half-life one week). Persisted as a small JSON file.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// Decay half-life in seconds.
pub const HALF_LIFE_SECS: f64 = 7.0 * 86_400.0;
/// Most entries kept; the weakest are evicted.
pub const MAX_ENTRIES: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// Open count, decayed to `last`.
    count: f64,
    /// Last opened, seconds since the epoch.
    last: u64,
}

impl Entry {
    fn at(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last) as f64;
        self.count * 0.5f64.powf(age / HALF_LIFE_SECS)
    }
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
struct Item {
    path: String,
    count: f64,
    last: u64,
}

/// The table of opened items.
#[derive(Default)]
pub struct Frecency {
    map: HashMap<PathBuf, Entry>,
    file: Option<PathBuf>,
}

impl Frecency {
    /// In memory only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Load from `file` (missing or unreadable → empty) and save back to it.
    pub fn load(file: impl Into<PathBuf>) -> Self {
        let file = file.into();
        let mut map = HashMap::new();
        match std::fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<FileFormat>(&bytes) {
                Ok(f) => {
                    for it in f.items {
                        if it.count.is_finite() && it.count > 0.0 {
                            map.insert(
                                PathBuf::from(it.path),
                                Entry {
                                    count: it.count,
                                    last: it.last,
                                },
                            );
                        }
                    }
                }
                Err(e) => log::warn!("launcher frecency file unreadable, starting empty: {e}"),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("launcher frecency file: {e}"),
        }
        Self {
            map,
            file: Some(file),
        }
    }

    /// Write to the file given to [`Frecency::load`] (temp file + rename).
    pub fn save(&self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let mut items: Vec<Item> = self
            .map
            .iter()
            .filter_map(|(p, e)| {
                Some(Item {
                    path: p.to_str()?.to_owned(),
                    count: e.count,
                    last: e.last,
                })
            })
            .collect();
        items.sort_by(|a, b| a.path.cmp(&b.path));
        let json =
            serde_json::to_vec(&FileFormat { version: 1, items }).map_err(io::Error::other)?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut tmp = file.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, file)
    }

    /// Count one open of `path` at `now` (seconds since the epoch).
    pub fn record(&mut self, path: &Path, now: u64) {
        let e = self.map.entry(path.to_path_buf()).or_insert(Entry {
            count: 0.0,
            last: now,
        });
        e.count = e.at(now) + 1.0;
        e.last = e.last.max(now);
        if self.map.len() > MAX_ENTRIES {
            self.evict(now);
        }
    }

    fn evict(&mut self, now: u64) {
        let mut v: Vec<(PathBuf, f64)> = self
            .map
            .iter()
            .map(|(p, e)| (p.clone(), e.at(now)))
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (p, _) in v.into_iter().skip(MAX_ENTRIES) {
            self.map.remove(&p);
        }
    }

    /// Decayed open count of `path` at `now`; 0 when never opened.
    pub fn boost(&self, path: &Path, now: u64) -> f64 {
        self.map.get(path).map_or(0.0, |e| e.at(now))
    }

    /// The `n` strongest items, best first.
    pub fn top(&self, n: usize, now: u64) -> Vec<(PathBuf, f64)> {
        let mut v: Vec<(PathBuf, f64)> = self
            .map
            .iter()
            .map(|(p, e)| (p.clone(), e.at(now)))
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(n);
        v
    }

    /// Every item with its decayed count.
    pub fn iter(&self, now: u64) -> impl Iterator<Item = (&Path, f64)> {
        self.map.iter().map(move |(p, e)| (p.as_path(), e.at(now)))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::tempdir::TempDir;

    const DAY: u64 = 86_400;
    const T0: u64 = 1_700_000_000;

    #[test]
    fn decays_with_half_life() {
        let mut f = Frecency::new();
        let a = Path::new("/x/a");
        f.record(a, T0);
        f.record(a, T0);
        assert!((f.boost(a, T0) - 2.0).abs() < 1e-9);
        assert!((f.boost(a, T0 + 7 * DAY) - 1.0).abs() < 1e-9);
        assert!((f.boost(a, T0 + 14 * DAY) - 0.5).abs() < 1e-9);
        // A recent single open beats an old pair.
        let b = Path::new("/x/b");
        f.record(b, T0 + 14 * DAY);
        assert!(f.boost(b, T0 + 14 * DAY) > f.boost(a, T0 + 14 * DAY));
        assert_eq!(f.top(1, T0 + 14 * DAY)[0].0, b);
        // Recording later decays the old count first.
        f.record(a, T0 + 7 * DAY);
        assert!((f.boost(a, T0 + 7 * DAY) - 2.0).abs() < 1e-9);
        assert_eq!(f.boost(Path::new("/never"), T0), 0.0);
    }

    #[test]
    fn caps_size() {
        let mut f = Frecency::new();
        for i in 0..MAX_ENTRIES + 20 {
            f.record(&PathBuf::from(format!("/p/{i}")), T0 + i as u64);
        }
        assert_eq!(f.len(), MAX_ENTRIES);
        // The oldest (weakest) went first.
        assert_eq!(f.boost(Path::new("/p/0"), T0 + 1_000), 0.0);
        assert!(f.boost(Path::new("/p/519"), T0 + 1_000) > 0.0);
    }

    #[test]
    fn persists_as_json() {
        let d = TempDir::new();
        let file = d.path().join("sub/frecency.json");
        let mut f = Frecency::load(&file);
        assert!(f.is_empty());
        f.record(Path::new("/x/a"), T0);
        f.save().unwrap();
        let g = Frecency::load(&file);
        assert_eq!(g.len(), 1);
        assert!((g.boost(Path::new("/x/a"), T0) - 1.0).abs() < 1e-9);
        // Corrupt file → empty, not an error.
        std::fs::write(&file, b"{not json").unwrap();
        assert!(Frecency::load(&file).is_empty());
    }
}
