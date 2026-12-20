//! Changes since the index file was written (ADR-0072): added entries plus tombstones
//! over removed subtrees. Queries see base + overlay through [`View`]. When the overlay
//! grows past a threshold (or at quit) it is compacted into a new file.
//!
//! Entry ids: `0..base.len()` are base entries, `base.len()..` are overlay entries in
//! insertion order. An overlay entry's parent always has a smaller id.

use crate::index::{self, Index, IndexMeta, lower_name};
use kestrel_platform::fsindex::{Decide, EntryKind, NO_PARENT, Visit, WalkEntry};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};

struct Added {
    parent: u32,
    name: String,
    lower: String,
    kind: EntryKind,
    mtime: u32,
    depth: u8,
    alive: bool,
}

/// In-memory changes over one base [`Index`].
#[derive(Default)]
pub struct Overlay {
    base_len: u32,
    /// Tombstone bitmap over base ids; empty until the first removal.
    dead: Vec<u64>,
    added: Vec<Added>,
    /// Overlay children by parent id (base or overlay).
    kids: HashMap<u32, Vec<u32>>,
    /// Modification times that changed on base entries.
    mtimes: HashMap<u32, u32>,
    changes: usize,
}

/// What one [`Overlay::apply_dir_listing`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ListingDiff {
    pub added: u32,
    /// Entries tombstoned, including everything below removed directories.
    pub removed: u32,
    pub modified: u32,
    /// Directories that appeared (new or renamed); the caller walks them and calls
    /// [`Overlay::graft_walk`] so their contents are indexed too.
    pub new_dirs: Vec<(u32, PathBuf)>,
}

impl Overlay {
    pub fn new(base: &Index) -> Self {
        Self {
            base_len: base.len(),
            ..Self::default()
        }
    }

    /// Entries added plus entries tombstoned plus mtimes changed since the base was
    /// written; compare against the compaction threshold.
    pub fn change_count(&self) -> usize {
        self.changes
    }

    pub fn is_empty(&self) -> bool {
        self.changes == 0
    }

    /// Number of overlay entries (alive or not).
    pub fn added_len(&self) -> u32 {
        self.added.len() as u32
    }

    fn is_base(&self, id: u32) -> bool {
        id < self.base_len
    }

    fn added(&self, id: u32) -> &Added {
        &self.added[(id - self.base_len) as usize]
    }

    pub(crate) fn base_dead(&self, id: u32) -> bool {
        self.dead
            .get((id / 64) as usize)
            .is_some_and(|w| w & (1 << (id % 64)) != 0)
    }

    /// Mark `id` and everything below it as removed. Returns how many were alive.
    pub fn tombstone(&mut self, base: &Index, id: u32) -> u32 {
        let mut stack = vec![id];
        let mut n = 0;
        while let Some(c) = stack.pop() {
            if !self.kill(c) {
                continue;
            }
            n += 1;
            self.push_children(base, c, &mut stack);
        }
        self.changes += n as usize;
        n
    }

    /// Remove everything below `id` but keep `id` (before re-walking a subtree).
    pub fn clear_below(&mut self, base: &Index, id: u32) -> u32 {
        let mut stack = Vec::new();
        self.push_children(base, id, &mut stack);
        stack.into_iter().map(|c| self.tombstone(base, c)).sum()
    }

    fn push_children(&self, base: &Index, id: u32, out: &mut Vec<u32>) {
        if self.is_base(id) {
            out.extend(base.children(id));
        }
        if let Some(k) = self.kids.get(&id) {
            out.extend_from_slice(k);
        }
    }

    /// Returns false when already dead.
    fn kill(&mut self, id: u32) -> bool {
        if self.is_base(id) {
            if self.base_dead(id) {
                return false;
            }
            if self.dead.is_empty() {
                self.dead = vec![0; (self.base_len as usize).div_ceil(64)];
            }
            self.dead[(id / 64) as usize] |= 1 << (id % 64);
            true
        } else {
            let a = &mut self.added[(id - self.base_len) as usize];
            std::mem::replace(&mut a.alive, false)
        }
    }

    /// Add a child of `parent`; returns its id.
    pub fn add(
        &mut self,
        base: &Index,
        parent: u32,
        name: &str,
        kind: EntryKind,
        mtime: u32,
    ) -> u32 {
        let depth = View::new(base, self).depth(parent).saturating_add(1);
        let id = self.base_len + self.added.len() as u32;
        self.added.push(Added {
            parent,
            name: name.to_owned(),
            lower: lower_name(name),
            kind,
            mtime,
            depth,
            alive: true,
        });
        self.kids.entry(parent).or_default().push(id);
        self.changes += 1;
        id
    }

    fn set_mtime(&mut self, id: u32, mtime: u32) {
        if self.is_base(id) {
            self.mtimes.insert(id, mtime);
        } else {
            self.added[(id - self.base_len) as usize].mtime = mtime;
        }
        self.changes += 1;
    }

    /// Diff the current children of `dir` (from `list_dir`) against the index and
    /// record additions, removals and mtime changes. Returns `None` when `dir` is not
    /// in the index. Directories `decide` skips are treated as absent.
    pub fn apply_dir_listing(
        &mut self,
        base: &Index,
        dir: &Path,
        listing: &[(String, EntryKind, u32)],
        decide: &Decide,
    ) -> Option<ListingDiff> {
        let (dir_id, depth, mut current) = {
            let v = View::new(base, self);
            let id = v.lookup(dir)?;
            let cur: HashMap<String, (u32, EntryKind)> = v
                .children(id)
                .into_iter()
                .map(|c| (v.display_name(c).into_owned(), (c, v.kind(c))))
                .collect();
            (id, v.depth(id), cur)
        };
        let mut diff = ListingDiff::default();
        for (name, kind, mtime) in listing {
            let mut kind = *kind;
            if matches!(kind, EntryKind::Dir | EntryKind::Bundle) {
                match decide(name, &dir.join(name), u32::from(depth) + 1) {
                    Visit::Skip => continue,
                    Visit::Leaf if kind == EntryKind::Dir => kind = EntryKind::Bundle,
                    _ => {}
                }
            }
            match current.remove(name.as_str()) {
                Some((id, k)) if k == kind => {
                    if View::new(base, self).mtime(id) != *mtime {
                        self.set_mtime(id, *mtime);
                        diff.modified += 1;
                    }
                    continue;
                }
                Some((id, _)) => diff.removed += self.tombstone(base, id),
                None => {}
            }
            let id = self.add(base, dir_id, name, kind, *mtime);
            diff.added += 1;
            if kind == EntryKind::Dir {
                diff.new_dirs.push((id, dir.join(name)));
            }
        }
        for (_, (id, _)) in current {
            diff.removed += self.tombstone(base, id);
        }
        Some(diff)
    }

    /// Add the entries of a walk rooted at the directory `at` (the walk's root entry is
    /// `at` itself and is not added again). Returns how many entries were added.
    pub fn graft_walk(&mut self, base: &Index, at: u32, walk: &[WalkEntry]) -> u32 {
        let (order, parent) = index::bfs_order(walk);
        let mut ids: Vec<u32> = Vec::with_capacity(order.len());
        let mut n = 0;
        for (pos, &old) in order.iter().enumerate() {
            let e = &walk[old as usize];
            let id = if parent[pos] == NO_PARENT {
                at
            } else {
                n += 1;
                self.add(base, ids[parent[pos] as usize], &e.name, e.kind, e.mtime)
            };
            ids.push(id);
        }
        n
    }
}

/// Base index plus overlay, as one set of entries.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub base: &'a Index,
    pub overlay: &'a Overlay,
}

impl<'a> View<'a> {
    pub fn new(base: &'a Index, overlay: &'a Overlay) -> Self {
        Self { base, overlay }
    }

    /// One past the largest id.
    pub fn id_end(&self) -> u32 {
        self.base.len() + self.overlay.added_len()
    }

    fn added(&self, id: u32) -> &'a Added {
        self.overlay.added(id)
    }

    pub fn is_alive(&self, id: u32) -> bool {
        if self.overlay.is_base(id) {
            !self.overlay.base_dead(id)
        } else {
            self.added(id).alive
        }
    }

    pub fn parent(&self, id: u32) -> Option<u32> {
        if self.overlay.is_base(id) {
            self.base.parent(id)
        } else {
            Some(self.added(id).parent)
        }
    }

    pub fn name_lower(&self, id: u32) -> &'a [u8] {
        if self.overlay.is_base(id) {
            self.base.name_lower(id)
        } else {
            self.added(id).lower.as_bytes()
        }
    }

    /// The original-case name when it differs from the lowercase one.
    pub fn original_name(&self, id: u32) -> Option<&'a str> {
        if self.overlay.is_base(id) {
            self.base.original_name(id)
        } else {
            let a = self.added(id);
            (a.name != a.lower).then_some(a.name.as_str())
        }
    }

    pub fn display_name(&self, id: u32) -> Cow<'a, str> {
        if self.overlay.is_base(id) {
            self.base.display_name(id)
        } else {
            Cow::Borrowed(self.added(id).name.as_str())
        }
    }

    pub fn kind(&self, id: u32) -> EntryKind {
        if self.overlay.is_base(id) {
            self.base.kind(id)
        } else {
            self.added(id).kind
        }
    }

    pub fn mtime(&self, id: u32) -> u32 {
        if self.overlay.is_base(id) {
            match self.overlay.mtimes.get(&id) {
                Some(&m) => m,
                None => self.base.mtime(id),
            }
        } else {
            self.added(id).mtime
        }
    }

    pub fn depth(&self, id: u32) -> u8 {
        if self.overlay.is_base(id) {
            self.base.depth(id)
        } else {
            self.added(id).depth
        }
    }

    pub fn hidden(&self, id: u32) -> bool {
        if self.overlay.is_base(id) {
            self.base.hidden(id)
        } else {
            self.added(id).name.starts_with('.')
        }
    }

    pub fn is_root(&self, id: u32) -> bool {
        self.parent(id).is_none()
    }

    /// Alive children of `id`.
    pub fn children(&self, id: u32) -> Vec<u32> {
        let mut out = Vec::new();
        if self.overlay.is_base(id) {
            out.extend(self.base.children(id).filter(|&c| self.is_alive(c)));
        }
        if let Some(k) = self.overlay.kids.get(&id) {
            out.extend(k.iter().copied().filter(|&c| self.is_alive(c)));
        }
        out
    }

    /// Full path from the parent chain (roots carry their full path as name).
    pub fn full_path(&self, id: u32) -> PathBuf {
        let mut chain = Vec::with_capacity(16);
        let mut cur = Some(id);
        while let Some(c) = cur {
            chain.push(c);
            cur = self.parent(c);
        }
        let mut p = PathBuf::new();
        for &c in chain.iter().rev() {
            p.push(&*self.display_name(c));
        }
        p
    }

    /// Lowercase path of `id`'s parent directory followed by `/` (for path tokens).
    pub fn parent_path_lower(&self, id: u32) -> Vec<u8> {
        let mut chain = Vec::with_capacity(16);
        let mut cur = self.parent(id);
        while let Some(c) = cur {
            chain.push(c);
            cur = self.parent(c);
        }
        let mut out = Vec::with_capacity(chain.len() * 12);
        for &c in chain.iter().rev() {
            out.extend_from_slice(self.name_lower(c));
            if out.last() != Some(&b'/') {
                out.push(b'/');
            }
        }
        out
    }

    /// The alive entry at `path`, resolved through the roots and each component.
    pub fn lookup(&self, path: &Path) -> Option<u32> {
        let mut best: Option<(u32, usize)> = None;
        for r in 0..self.base.root_count() {
            if !self.is_alive(r) {
                continue;
            }
            let root = PathBuf::from(&*self.base.display_name(r));
            if path.starts_with(&root) {
                let len = root.components().count();
                if best.is_none_or(|(_, l)| len > l) {
                    best = Some((r, len));
                }
            }
        }
        let (mut id, skip) = best?;
        for comp in path.components().skip(skip) {
            let Component::Normal(name) = comp else {
                return None;
            };
            let name = name.to_str()?;
            let kids = self.children(id);
            id = match kids.iter().find(|&&c| self.display_name(c) == name) {
                Some(&c) => c,
                None => {
                    // Case-insensitive volumes report whatever case the caller used.
                    let lower = lower_name(name);
                    *kids
                        .iter()
                        .find(|&&c| self.name_lower(c) == lower.as_bytes())?
                }
            };
        }
        Some(id)
    }
}

/// Write a new index at `path` from base minus tombstones plus overlay, atomically.
/// Returns the number of entries written.
pub fn compact(base: &Index, overlay: &Overlay, path: &Path, meta: &IndexMeta) -> io::Result<u32> {
    let v = View::new(base, overlay);
    let end = v.id_end();
    let mut new_pos = vec![NO_PARENT; end as usize];
    let mut entries = Vec::with_capacity(end as usize);
    // Ids ascend parent-first in both base (BFS order) and overlay (insertion order).
    for id in 0..end {
        if !v.is_alive(id) {
            continue;
        }
        let parent = match v.parent(id) {
            None => NO_PARENT,
            Some(p) => match new_pos[p as usize] {
                NO_PARENT => continue, // parent gone: cannot happen with subtree tombstones
                np => np,
            },
        };
        new_pos[id as usize] = entries.len() as u32;
        entries.push(WalkEntry {
            parent,
            name: v.display_name(id).into_owned(),
            kind: v.kind(id),
            mtime: v.mtime(id),
        });
    }
    drop(new_pos);
    index::write(path, &entries, meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{e, tempdir::TempDir};
    use crate::rules::Rules;
    use EntryKind::*;

    fn base(dir: &TempDir) -> Index {
        let entries = vec![
            e(NO_PARENT, "/r", Dir, 1),
            e(0, "Docs", Dir, 1),
            e(1, "a.txt", File, 1),
            e(1, "Sub", Dir, 1),
            e(3, "inner.txt", File, 1),
            e(3, "Deeper", Dir, 1),
            e(5, "leaf.txt", File, 1),
            e(0, "keep.txt", File, 1),
        ];
        let path = dir.path().join("idx");
        index::write(&path, &entries, &IndexMeta::default()).unwrap();
        Index::open(&path).unwrap()
    }

    fn paths(v: View<'_>) -> Vec<String> {
        let mut out: Vec<String> = (0..v.id_end())
            .filter(|&i| v.is_alive(i))
            .map(|i| v.full_path(i).to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    fn listing(items: &[(&str, EntryKind, u32)]) -> Vec<(String, EntryKind, u32)> {
        items
            .iter()
            .map(|(n, k, m)| (n.to_string(), *k, *m))
            .collect()
    }

    #[test]
    fn lookup_resolves_paths() {
        let d = TempDir::new();
        let idx = base(&d);
        let ov = Overlay::new(&idx);
        let v = View::new(&idx, &ov);
        let sub = v.lookup(Path::new("/r/Docs/Sub")).unwrap();
        assert_eq!(v.full_path(sub), Path::new("/r/Docs/Sub"));
        assert_eq!(
            v.lookup(Path::new("/r/docs/sub")),
            Some(sub),
            "case-insensitive"
        );
        assert_eq!(v.lookup(Path::new("/r")), Some(0));
        assert_eq!(v.lookup(Path::new("/r/nope")), None);
        assert_eq!(v.lookup(Path::new("/elsewhere")), None);
        assert_eq!(v.parent_path_lower(sub), b"/r/docs/");
    }

    #[test]
    fn add_remove_rename_via_two_listings() {
        let d = TempDir::new();
        let idx = base(&d);
        let mut ov = Overlay::new(&idx);
        let rules = Rules::new("/home/nobody");
        let decide = move |n: &str, p: &Path, dp: u32| rules.decide(n, p, dp);
        let docs = Path::new("/r/Docs");

        // Listing 1: a.txt modified, new b.txt, Sub removed, node_modules ignored.
        let l1 = listing(&[
            ("a.txt", File, 2),
            ("b.txt", File, 1),
            ("node_modules", Dir, 1),
        ]);
        let diff = ov.apply_dir_listing(&idx, docs, &l1, &decide).unwrap();
        assert_eq!(diff.added, 1);
        assert_eq!(diff.modified, 1);
        assert_eq!(diff.removed, 4, "Sub and its three descendants");
        assert!(diff.new_dirs.is_empty());
        let v = View::new(&idx, &ov);
        assert_eq!(
            paths(v),
            [
                "/r",
                "/r/Docs",
                "/r/Docs/a.txt",
                "/r/Docs/b.txt",
                "/r/keep.txt"
            ]
        );
        let a = v.lookup(&docs.join("a.txt")).unwrap();
        assert_eq!(v.mtime(a), 2);

        // Listing 2: b.txt renamed to c.txt, a directory "New" appears.
        let l2 = listing(&[("a.txt", File, 2), ("c.txt", File, 1), ("New", Dir, 5)]);
        let diff = ov.apply_dir_listing(&idx, docs, &l2, &decide).unwrap();
        assert_eq!((diff.added, diff.removed, diff.modified), (2, 1, 0));
        assert_eq!(diff.new_dirs.len(), 1);
        let (new_id, new_path) = diff.new_dirs[0].clone();
        assert_eq!(new_path, Path::new("/r/Docs/New"));

        // The engine walks the new directory and grafts it.
        let walk = vec![
            e(1, "x.md", File, 1), // before its parent on purpose
            e(NO_PARENT, "/r/Docs/New", Dir, 5),
        ];
        assert_eq!(ov.graft_walk(&idx, new_id, &walk), 1);
        let v = View::new(&idx, &ov);
        assert_eq!(
            paths(v),
            [
                "/r",
                "/r/Docs",
                "/r/Docs/New",
                "/r/Docs/New/x.md",
                "/r/Docs/a.txt",
                "/r/Docs/c.txt",
                "/r/keep.txt"
            ]
        );
        let x = v.lookup(Path::new("/r/Docs/New/x.md")).unwrap();
        assert_eq!(v.depth(x), 3);

        // Overlay-added directory can itself be listed.
        let diff = ov
            .apply_dir_listing(&idx, &new_path, &listing(&[("y.md", File, 1)]), &decide)
            .unwrap();
        assert_eq!((diff.added, diff.removed), (1, 1));

        // Unknown directory.
        assert!(
            ov.apply_dir_listing(&idx, Path::new("/r/missing"), &[], &decide)
                .is_none()
        );

        // Compaction carries everything into a fresh file.
        let out = d.path().join("idx2");
        let n = compact(&idx, &ov, &out, &IndexMeta::default()).unwrap();
        let idx2 = Index::open(&out).unwrap();
        assert_eq!(n, idx2.len());
        let ov2 = Overlay::new(&idx2);
        let before = paths(View::new(&idx, &ov));
        assert_eq!(paths(View::new(&idx2, &ov2)), before);
        assert!(before.contains(&"/r/Docs/New/y.md".to_string()));
    }

    #[test]
    fn kind_change_and_clear_below() {
        let d = TempDir::new();
        let idx = base(&d);
        let mut ov = Overlay::new(&idx);
        let decide = |_: &str, _: &Path, _: u32| Visit::Descend;
        // keep.txt became a directory.
        let l = listing(&[("Docs", Dir, 1), ("keep.txt", Dir, 1)]);
        let diff = ov
            .apply_dir_listing(&idx, Path::new("/r"), &l, &decide)
            .unwrap();
        assert_eq!((diff.added, diff.removed), (1, 1));
        let v = View::new(&idx, &ov);
        let k = v.lookup(Path::new("/r/keep.txt")).unwrap();
        assert_eq!(v.kind(k), Dir);

        let docs = v.lookup(Path::new("/r/Docs")).unwrap();
        assert_eq!(ov.clear_below(&idx, docs), 5);
        let v = View::new(&idx, &ov);
        assert!(v.is_alive(docs));
        assert!(v.children(docs).is_empty());
        assert!(ov.change_count() >= 7);
    }
}
