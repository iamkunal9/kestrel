//! Orchestration: open or build the index, search apps + files + frecent items, apply
//! file-system events, compact, record opens (ADR-0072). Every OS call goes through the
//! injected [`FsOps`].
//!
//! Threading: `search` takes `&self` and can run on a background thread; mutations
//! (`apply_event`, `compact`, `record_open`) take `&mut self`. The caller decides the
//! locking (e.g. one `Mutex<Engine>` driven from a worker thread).

use crate::apps::AppIndex;
use crate::frecency::Frecency;
use crate::fs::FsOps;
use crate::index::{self, Index, IndexError, IndexMeta, lower_name};
use crate::overlay::{self, Overlay, View};
use crate::query::{self, FuzzyMasks, Query, SearchOpts, TIER, Tier};
use crate::rules::{Fnv, Rules};
use kestrel_platform::fsindex::{EntryKind, FsEvent, Visit};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

/// Compact the overlay into a new file once it holds this many changes.
pub const COMPACT_THRESHOLD: usize = 20_000;
/// Further behind than this many FSEvents IDs, a recrawl (≈3 s) beats a replay.
pub const REPLAY_LIMIT: u64 = 2_000_000;
/// Apps rank about one and a half tiers above files of equal match quality.
const APP_BONUS: i64 = TIER + TIER / 2;
/// Frecency boost ceiling (two tiers).
const FRECENCY_MAX: f64 = 2.0 * TIER as f64;
/// Boost per natural-log unit of decayed open count.
const FRECENCY_SCALE: f64 = 0.6 * TIER as f64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    App,
    Folder,
    /// A package shown as one item (`.photoslibrary`, `.xcodeproj`, …).
    Bundle,
    File,
}

/// One search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: HitKind,
    /// Display name (original case).
    pub name: String,
    pub path: PathBuf,
    /// Higher is better; only meaningful within one result list.
    pub score: i64,
}

/// Index sizes, for logs and settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub entries: u32,
    pub file_bytes: usize,
    pub overlay_changes: usize,
    pub fuzzy_mask_bytes: usize,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn io_err(e: IndexError) -> io::Error {
    match e {
        IndexError::Io(e) => e,
        IndexError::Corrupt(what) => io::Error::new(io::ErrorKind::InvalidData, what),
    }
}

fn hit_kind(kind: EntryKind, path: &Path) -> HitKind {
    match kind {
        EntryKind::Dir => HitKind::Folder,
        EntryKind::Bundle
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("app")) =>
        {
            HitKind::App
        }
        EntryKind::Bundle => HitKind::Bundle,
        EntryKind::File | EntryKind::Symlink => HitKind::File,
    }
}

/// The launcher search engine over one index file.
pub struct Engine<F: FsOps> {
    fs: F,
    index_path: PathBuf,
    roots: Vec<PathBuf>,
    rules: Rules,
    config_hash: u64,
    index: Index,
    overlay: Overlay,
    masks: OnceLock<FuzzyMasks>,
    apps: AppIndex,
    frecency: Frecency,
    history_uuid: Option<String>,
    last_event_id: u64,
    resume_from: Option<u64>,
    compact_threshold: usize,
}

impl<F: FsOps> Engine<F> {
    /// Load the index at `index_path` when it is valid and was built with the same
    /// rules and roots and the FSEvents history still covers it; otherwise crawl
    /// `roots` and write a new one. Also loads the app list.
    pub fn open_or_build(
        index_path: impl Into<PathBuf>,
        roots: Vec<PathBuf>,
        rules: Rules,
        fs: F,
    ) -> io::Result<Self> {
        let index_path = index_path.into();
        let config_hash = config_hash(&rules, &roots);
        let anchor = roots.first().cloned().unwrap_or_else(|| PathBuf::from("/"));
        let uuid_now = fs.history_uuid(&anchor);
        let id_now = fs.current_event_id();

        let loaded = match Index::open(&index_path) {
            Ok(idx) if idx.meta().rules_hash != config_hash => {
                log::info!("launcher index: rules or roots changed, rebuilding");
                None
            }
            Ok(idx) if is_stale(idx.meta(), uuid_now.as_deref(), id_now) => {
                log::info!("launcher index: FSEvents history no longer covers it, rebuilding");
                None
            }
            Ok(idx) => Some(idx),
            Err(IndexError::Io(e)) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                log::warn!("launcher index unusable ({e}), rebuilding");
                None
            }
        };
        let (index, resume_from) = match loaded {
            Some(idx) => {
                let m = idx.meta();
                let resume = match (&m.history_uuid, &uuid_now) {
                    (Some(a), Some(b)) if a == b && m.last_event_id > 0 => Some(m.last_event_id),
                    _ => None,
                };
                (idx, resume)
            }
            None => (
                crawl_and_write(&fs, &index_path, &roots, &rules, config_hash)?,
                None,
            ),
        };
        let apps = AppIndex::new(fs.list_apps());
        let meta = index.meta().clone();
        Ok(Self {
            overlay: Overlay::new(&index),
            index,
            fs,
            index_path,
            roots,
            rules,
            config_hash,
            masks: OnceLock::new(),
            apps,
            frecency: Frecency::new(),
            history_uuid: meta.history_uuid,
            last_event_id: meta.last_event_id,
            resume_from,
            compact_threshold: COMPACT_THRESHOLD,
        })
    }

    /// Use `file` for frecency (loaded now, saved on every [`Engine::record_open`]).
    pub fn load_frecency(&mut self, file: impl Into<PathBuf>) {
        self.frecency = Frecency::load(file);
    }

    pub fn set_compact_threshold(&mut self, n: usize) {
        self.compact_threshold = n.max(1);
    }

    /// The event ID to start the FSEvents stream from (`since`), when the saved history
    /// position is still valid; `None` means start from now.
    pub fn resume_from(&self) -> Option<u64> {
        self.resume_from
    }

    /// Record how far the event stream has been applied; persisted at the next write.
    pub fn set_last_event_id(&mut self, id: u64) {
        self.last_event_id = self.last_event_id.max(id);
    }

    pub fn last_event_id(&self) -> u64 {
        self.last_event_id
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    pub fn stats(&self) -> Stats {
        Stats {
            entries: self.index.len() - self.index.root_count(),
            file_bytes: self.index.byte_len(),
            overlay_changes: self.overlay.change_count(),
            fuzzy_mask_bytes: self.masks.get().map_or(0, FuzzyMasks::heap_bytes),
        }
    }

    /// Drop optional heap structures (fuzzy masks); call when the launcher closes.
    pub fn trim(&mut self) {
        self.masks = OnceLock::new();
    }

    /// Reload the installed-apps list.
    pub fn reload_apps(&mut self) {
        self.apps = AppIndex::new(self.fs.list_apps());
    }

    fn frecency_points(&self, path: &Path, now: u64) -> i64 {
        let c = self.frecency.boost(path, now);
        if c <= 0.0 {
            return 0;
        }
        (c.ln_1p() * FRECENCY_SCALE).min(FRECENCY_MAX) as i64
    }

    /// Apps, files and frecent items matching `query`, best first. An empty query
    /// returns the most frecent items. Returns an empty list when `cancel` is set.
    pub fn search(&self, query: &str, limit: usize, cancel: &AtomicBool) -> Vec<Hit> {
        let now = now_secs();
        let q = Query::parse(query);
        if q.is_empty() {
            return self
                .frecency
                .top(limit, now)
                .into_iter()
                .map(|(path, c)| Hit {
                    kind: guess_kind(&path),
                    name: file_name(&path),
                    score: (c.ln_1p() * FRECENCY_SCALE) as i64,
                    path,
                })
                .collect();
        }
        let mut hits: Vec<Hit> = Vec::with_capacity(limit * 2);

        for a in self.apps.search(query, limit) {
            let app = &self.apps.apps()[a.index];
            hits.push(Hit {
                kind: HitKind::App,
                name: app.name.clone(),
                path: app.path.clone(),
                score: a.score + APP_BONUS + self.frecency_points(&app.path, now),
            });
        }

        let view = View::new(&self.index, &self.overlay);
        let opts = SearchOpts {
            limit: limit + 10,
            now,
        };
        for h in query::search(view, &q, &opts, Some(&self.masks), cancel) {
            let path = view.full_path(h.id);
            let mut score = h.score + self.frecency_points(&path, now);
            let kind = hit_kind(view.kind(h.id), &path);
            if kind == HitKind::App {
                score += APP_BONUS;
            }
            hits.push(Hit {
                kind,
                name: view.display_name(h.id).into_owned(),
                path,
                score,
            });
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Vec::new();
        }

        // Frecent items outside the index (other folders, removed roots) still match.
        let name_tokens: Vec<&[u8]> = q
            .tokens
            .iter()
            .filter(|t| t.dir.is_none())
            .map(|t| t.needle.as_slice())
            .collect();
        for (path, _) in self.frecency.iter(now) {
            let name = file_name(path);
            let lower = lower_name(&name);
            if name_tokens.is_empty()
                || !name_tokens
                    .iter()
                    .all(|t| memchr::memmem::find(lower.as_bytes(), t).is_some())
            {
                continue;
            }
            hits.push(Hit {
                kind: guess_kind(path),
                name,
                path: path.to_path_buf(),
                score: Tier::Substring as i64 * TIER + self.frecency_points(path, now),
            });
        }

        // Dedupe by path, keeping the best score.
        let mut best: HashMap<&Path, usize> = HashMap::with_capacity(hits.len());
        for (i, h) in hits.iter().enumerate() {
            best.entry(h.path.as_path())
                .and_modify(|j| {
                    if h.score > hits[*j].score {
                        *j = i;
                    }
                })
                .or_insert(i);
        }
        let mut keep: Vec<usize> = best.into_values().collect();
        keep.sort_unstable();
        let mut out: Vec<Hit> = keep.into_iter().map(|i| hits[i].clone()).collect();
        out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
        out.truncate(limit);
        out
    }

    /// Count an open of `path` for ranking and save the frecency file.
    pub fn record_open(&mut self, path: &Path) {
        self.frecency.record(path, now_secs());
        if let Err(e) = self.frecency.save() {
            log::warn!("launcher frecency save failed: {e}");
        }
    }

    /// Apply one file-system event. May compact the overlay or rebuild the index.
    pub fn apply_event(&mut self, event: FsEvent) -> io::Result<()> {
        match event {
            FsEvent::HistoryDone => Ok(()),
            FsEvent::RescanAll => self.rebuild(),
            FsEvent::Changed { dir, subtree } => {
                if self.rules.excludes(&dir) || !self.roots.iter().any(|r| dir.starts_with(r)) {
                    return Ok(());
                }
                self.refresh_dir(&dir, subtree);
                if self.overlay.change_count() >= self.compact_threshold {
                    self.compact()?;
                }
                Ok(())
            }
        }
    }

    fn refresh_dir(&mut self, dir: &Path, subtree: bool) {
        let id = View::new(&self.index, &self.overlay).lookup(dir);
        let Some(id) = id else {
            // Not indexed yet: refresh the parent, which adds and walks this directory.
            if let Some(parent) = dir.parent()
                && parent != dir
                && self.roots.iter().any(|r| parent.starts_with(r))
            {
                self.refresh_dir(parent, false);
            }
            return;
        };
        if subtree {
            self.overlay.clear_below(&self.index, id);
            self.walk_into(id, dir);
            return;
        }
        match self.fs.list_dir(dir) {
            Ok(listing) => {
                let decide = decide_fn(&self.rules);
                if let Some(diff) =
                    self.overlay
                        .apply_dir_listing(&self.index, dir, &listing, &decide)
                {
                    for (new_id, path) in diff.new_dirs {
                        self.walk_into(new_id, &path);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if View::new(&self.index, &self.overlay).parent(id).is_some() {
                    self.overlay.tombstone(&self.index, id);
                }
            }
            Err(e) => log::debug!("launcher: cannot list a changed folder: {e}"),
        }
    }

    fn walk_into(&mut self, id: u32, path: &Path) {
        let cancel = AtomicBool::new(false);
        let decide = decide_fn(&self.rules);
        let walk = self.fs.walk(&[path.to_path_buf()], &decide, &cancel);
        self.overlay.graft_walk(&self.index, id, &walk.entries);
    }

    /// Write base + overlay into a new index file and switch to it.
    pub fn compact(&mut self) -> io::Result<()> {
        let meta = IndexMeta {
            rules_hash: self.config_hash,
            history_uuid: self.history_uuid.clone(),
            last_event_id: self.last_event_id,
            created: now_secs(),
        };
        overlay::compact(&self.index, &self.overlay, &self.index_path, &meta)?;
        self.index = Index::open(&self.index_path).map_err(io_err)?;
        self.overlay = Overlay::new(&self.index);
        self.masks = OnceLock::new();
        Ok(())
    }

    /// Persist pending changes and the event position (call at quit).
    pub fn persist(&mut self) -> io::Result<()> {
        if !self.overlay.is_empty() || self.last_event_id != self.index.meta().last_event_id {
            self.compact()?;
        }
        Ok(())
    }

    /// Crawl everything again (rules changed, events dropped).
    pub fn rebuild(&mut self) -> io::Result<()> {
        self.index = crawl_and_write(
            &self.fs,
            &self.index_path,
            &self.roots,
            &self.rules,
            self.config_hash,
        )?;
        let m = self.index.meta();
        self.history_uuid = m.history_uuid.clone();
        self.last_event_id = m.last_event_id;
        self.resume_from = None;
        self.overlay = Overlay::new(&self.index);
        self.masks = OnceLock::new();
        Ok(())
    }
}

/// `Decide` is a `'static` trait object, so the closure owns a copy of the rules.
fn decide_fn(rules: &Rules) -> impl Fn(&str, &Path, u32) -> Visit + Sync + 'static {
    let rules = rules.clone();
    move |n: &str, p: &Path, d: u32| rules.decide(n, p, d)
}

fn config_hash(rules: &Rules, roots: &[PathBuf]) -> u64 {
    let mut h = Fnv::new();
    h.write(&rules.hash().to_le_bytes());
    for r in roots {
        h.write(r.as_os_str().as_encoded_bytes());
        h.write(b"\0");
    }
    h.finish()
}

fn is_stale(meta: &IndexMeta, uuid_now: Option<&str>, id_now: u64) -> bool {
    if let (Some(saved), Some(now)) = (meta.history_uuid.as_deref(), uuid_now)
        && saved != now
    {
        return true;
    }
    if id_now == 0 || meta.last_event_id == 0 {
        return false; // unknown (no event source): trust the file
    }
    id_now < meta.last_event_id || id_now - meta.last_event_id > REPLAY_LIMIT
}

fn crawl_and_write(
    fs: &impl FsOps,
    path: &Path,
    roots: &[PathBuf],
    rules: &Rules,
    config_hash: u64,
) -> io::Result<Index> {
    // Take the event position before crawling so changes during the crawl are replayed.
    let anchor = roots.first().cloned().unwrap_or_else(|| PathBuf::from("/"));
    let last_event_id = fs.current_event_id();
    let history_uuid = fs.history_uuid(&anchor);
    let cancel = AtomicBool::new(false);
    let decide = decide_fn(rules);
    let started = std::time::Instant::now();
    let walk = fs.walk(roots, &decide, &cancel);
    let crawled = walk.entries.len();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let meta = IndexMeta {
        rules_hash: config_hash,
        history_uuid,
        last_event_id,
        created: now_secs(),
    };
    let n = index::write(path, &walk.entries, &meta)?;
    drop(walk);
    log::info!(
        "launcher index built: {n} of {crawled} entries in {:.1}s",
        started.elapsed().as_secs_f64()
    );
    Index::open(path).map_err(io_err)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

fn guess_kind(path: &Path) -> HitKind {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    {
        HitKind::App
    } else {
        HitKind::File
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::tempdir::TempDir;
    use crate::testfs::StdFs;
    use kestrel_platform::fsindex::AppInfo;
    use std::fs;
    use std::sync::atomic::Ordering;

    struct Setup {
        _tmp: TempDir,
        root: PathBuf,
        idx: PathBuf,
    }

    fn setup() -> Setup {
        let tmp = TempDir::new();
        let root = tmp.path().join("home");
        for d in [
            "Documents/Reports",
            "proj/src",
            "proj/node_modules/pkg",
            "proj/.git",
            "Photos.photoslibrary/x",
        ] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in [
            "README.md",
            "Documents/Reports/Quarterly Report.pdf",
            "proj/src/thread_pool.rs",
            "proj/node_modules/pkg/readme.md",
            "proj/.git/HEAD",
            "Photos.photoslibrary/x/inner.jpg",
        ] {
            fs::write(root.join(f), b"").unwrap();
        }
        let idx = tmp.path().join("data/index.bin");
        Setup {
            _tmp: tmp,
            root,
            idx,
        }
    }

    fn fake_fs() -> StdFs {
        StdFs {
            apps: vec![AppInfo {
                name: "Visual Studio Code".into(),
                bundle_id: Some("com.example.code".into()),
                path: "/Applications/Visual Studio Code.app".into(),
            }],
            ..StdFs::default()
        }
    }

    fn open(s: &Setup, fs: StdFs) -> Engine<StdFs> {
        Engine::open_or_build(&s.idx, vec![s.root.clone()], Rules::new(&s.root), fs).unwrap()
    }

    fn names(e: &Engine<StdFs>, q: &str) -> Vec<String> {
        e.search(q, 50, &AtomicBool::new(false))
            .into_iter()
            .map(|h| h.name)
            .collect()
    }

    #[test]
    fn builds_and_searches_with_exclusions() {
        let s = setup();
        let e = open(&s, fake_fs());
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 1);
        let r = names(&e, "read");
        assert_eq!(r[0], "README.md");
        assert!(r.contains(&"thread_pool.rs".to_string()));
        assert_eq!(
            r.iter()
                .filter(|n| n.eq_ignore_ascii_case("readme.md"))
                .count(),
            1,
            "node_modules pruned"
        );
        let all_paths = |q: &str| -> Vec<PathBuf> {
            e.search(q, 50, &AtomicBool::new(false))
                .into_iter()
                .map(|h| h.path)
                .collect()
        };
        assert!(
            !all_paths("head").iter().any(|p| p.ends_with(".git/HEAD")),
            ".git pruned"
        );
        assert!(
            !all_paths("inner").iter().any(|p| p.ends_with("inner.jpg")),
            "bundle not entered"
        );
        let lib = e.search("photos", 5, &AtomicBool::new(false));
        assert_eq!(lib[0].kind, HitKind::Bundle);
        let docs = e.search("documents", 5, &AtomicBool::new(false));
        assert_eq!(docs[0].kind, HitKind::Folder);
        assert_eq!(docs[0].path, s.root.join("Documents"));

        let vsc = e.search("vsc", 5, &AtomicBool::new(false));
        assert_eq!(vsc[0].kind, HitKind::App);
        assert_eq!(vsc[0].name, "Visual Studio Code");
        assert!(e.search("read", 5, &AtomicBool::new(true)).is_empty());
        assert!(e.stats().entries >= 7);
    }

    #[test]
    fn reopens_without_crawling_and_rebuilds_on_rule_change() {
        let s = setup();
        drop(open(&s, fake_fs()));
        let e = open(&s, fake_fs());
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 0, "loaded from disk");
        drop(e);
        let rules = Rules::new(&s.root).with_exclusions(["Documents"]);
        let e = Engine::open_or_build(&s.idx, vec![s.root.clone()], rules, fake_fs()).unwrap();
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 1, "rules hash changed");
        assert!(names(&e, "quarterly").is_empty());
        // Corrupt file: rebuilt, not an error.
        drop(e);
        fs::write(&s.idx, b"garbage").unwrap();
        let e = open(&s, fake_fs());
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn history_uuid_and_event_ids() {
        let s = setup();
        let fsx = fake_fs();
        *fsx.uuid.lock().unwrap() = Some("H1".into());
        fsx.event_id.store(1_000, Ordering::Relaxed);
        let mut e = open(&s, fsx);
        assert_eq!(e.resume_from(), None, "fresh build: start from now");
        e.set_last_event_id(1_500);
        e.persist().unwrap();

        let fsx = fake_fs();
        *fsx.uuid.lock().unwrap() = Some("H1".into());
        fsx.event_id.store(2_000, Ordering::Relaxed);
        let e = open(&s, fsx);
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 0);
        assert_eq!(e.resume_from(), Some(1_500));
        drop(e);

        // History discarded → recrawl.
        let fsx = fake_fs();
        *fsx.uuid.lock().unwrap() = Some("H2".into());
        fsx.event_id.store(2_000, Ordering::Relaxed);
        let e = open(&s, fsx);
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 1);
        drop(e);

        // Too far behind → recrawl.
        let fsx = fake_fs();
        *fsx.uuid.lock().unwrap() = Some("H2".into());
        fsx.event_id
            .store(2_000 + REPLAY_LIMIT + 1, Ordering::Relaxed);
        let e = open(&s, fsx);
        assert_eq!(e.fs.walks.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn applies_events() {
        let s = setup();
        let mut e = open(&s, fake_fs());
        let docs = s.root.join("Documents");

        // New file, then rename.
        fs::write(docs.join("Budget 2027.xlsx"), b"").unwrap();
        e.apply_event(FsEvent::Changed {
            dir: docs.clone(),
            subtree: false,
        })
        .unwrap();
        assert_eq!(names(&e, "budget"), ["Budget 2027.xlsx"]);
        fs::rename(docs.join("Budget 2027.xlsx"), docs.join("Plan 2027.xlsx")).unwrap();
        e.apply_event(FsEvent::Changed {
            dir: docs.clone(),
            subtree: false,
        })
        .unwrap();
        assert!(names(&e, "budget").is_empty());
        assert_eq!(names(&e, "plan 2027"), ["Plan 2027.xlsx"]);

        // A new folder tree is walked; a new node_modules is ignored.
        fs::create_dir_all(docs.join("Trips/Lisbon")).unwrap();
        fs::write(docs.join("Trips/Lisbon/itinerary.txt"), b"").unwrap();
        fs::create_dir_all(docs.join("node_modules/x")).unwrap();
        fs::write(docs.join("node_modules/x/itinerary-lib.js"), b"").unwrap();
        e.apply_event(FsEvent::Changed {
            dir: docs.clone(),
            subtree: false,
        })
        .unwrap();
        assert_eq!(names(&e, "itinerary"), ["itinerary.txt"]);

        // Event for a directory not yet indexed: parent refreshed instead.
        fs::create_dir_all(s.root.join("New/Deep")).unwrap();
        fs::write(s.root.join("New/Deep/found.txt"), b"").unwrap();
        e.apply_event(FsEvent::Changed {
            dir: s.root.join("New/Deep"),
            subtree: false,
        })
        .unwrap();
        assert_eq!(names(&e, "found"), ["found.txt"]);

        // Excluded paths are ignored.
        e.apply_event(FsEvent::Changed {
            dir: s.root.join("proj/.git"),
            subtree: false,
        })
        .unwrap();

        // Removal of a folder.
        fs::remove_dir_all(docs.join("Trips")).unwrap();
        e.apply_event(FsEvent::Changed {
            dir: docs.clone(),
            subtree: false,
        })
        .unwrap();
        assert!(names(&e, "itinerary").is_empty());

        // Subtree rescan.
        fs::write(docs.join("Reports/annual.pdf"), b"").unwrap();
        e.apply_event(FsEvent::Changed {
            dir: docs.clone(),
            subtree: true,
        })
        .unwrap();
        assert_eq!(names(&e, "annual"), ["annual.pdf"]);
        assert_eq!(names(&e, "quarterly"), ["Quarterly Report.pdf"]);

        // Compaction keeps everything; then a full rescan matches.
        let before = names(&e, "pdf");
        e.compact().unwrap();
        assert_eq!(e.stats().overlay_changes, 0);
        assert_eq!(names(&e, "pdf"), before);
        e.apply_event(FsEvent::RescanAll).unwrap();
        assert_eq!(names(&e, "pdf"), before);
        e.apply_event(FsEvent::HistoryDone).unwrap();
    }

    #[test]
    fn auto_compacts_past_threshold() {
        let s = setup();
        let mut e = open(&s, fake_fs());
        e.set_compact_threshold(3);
        let docs = s.root.join("Documents");
        for i in 0..4 {
            fs::write(docs.join(format!("n{i}.txt")), b"").unwrap();
        }
        e.apply_event(FsEvent::Changed {
            dir: docs,
            subtree: false,
        })
        .unwrap();
        assert_eq!(e.stats().overlay_changes, 0, "compacted");
        assert_eq!(names(&e, "n3"), ["n3.txt"]);
    }

    #[test]
    fn frecency_boosts_ranking() {
        let s = setup();
        fs::write(s.root.join("notes-a.txt"), b"").unwrap();
        fs::write(s.root.join("Documents/Reports/notes-b.txt"), b"").unwrap();
        let mut e = open(&s, fake_fs());
        e.load_frecency(s.idx.with_file_name("frecency.json"));
        assert_eq!(
            names(&e, "notes"),
            ["notes-a.txt", "notes-b.txt"],
            "shallower first"
        );
        let b = s.root.join("Documents/Reports/notes-b.txt");
        e.record_open(&b);
        assert_eq!(names(&e, "notes"), ["notes-b.txt", "notes-a.txt"]);
        // Empty query lists frecent items; outside-index items match by name.
        assert_eq!(names(&e, "")[0], "notes-b.txt");
        e.record_open(Path::new("/elsewhere/Notes Outside.txt"));
        assert_eq!(names(&e, "outside"), ["Notes Outside.txt"]);
        // Persisted.
        let mut e2 = open(&s, fake_fs());
        e2.load_frecency(s.idx.with_file_name("frecency.json"));
        assert_eq!(names(&e2, "notes")[0], "notes-b.txt");
    }
}
