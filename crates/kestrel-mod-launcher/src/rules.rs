//! Crawl exclusion rules (ADR-0072). About 80% of a home folder is caches,
//! dependencies and dot-folders nobody searches for by name; they never enter the index.

use kestrel_platform::fsindex::{EntryKind, NO_PARENT, Visit, WalkEntry};
use std::path::{Path, PathBuf};

/// Bump when the built-in rules change, so existing indexes are rebuilt.
const RULES_VERSION: u32 = 2;

/// Directory names never descended into or indexed.
const SKIP_NAMES: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "DerivedData",
    "__pycache__",
    "venv",
    "Pods",
    "vendor",
    "bower_components",
];

/// Package extensions (compared case-insensitively) indexed as one item, never entered.
const BUNDLE_EXTS: &[&str] = &[
    "app",
    "appex",
    "bundle",
    "framework",
    "plugin",
    "kext",
    "prefpane",
    "qlgenerator",
    "mdimporter",
    "saver",
    "xpc",
    "photoslibrary",
    "photolibrary",
    "musiclibrary",
    "tvlibrary",
    "aplibrary",
    "imovielibrary",
    "fcpbundle",
    "logicx",
    "band",
    "xcodeproj",
    "xcworkspace",
    "xcarchive",
    "playground",
    "dsym",
    "pkg",
    "mpkg",
    "rtfd",
    "pages",
    "numbers",
    "key",
    "scptd",
    "wdgt",
];

/// Paths (and everything below them) never indexed, whatever the roots are.
const SKIP_PATHS: &[&str] = &["/System/Volumes"];

/// The exclusion rule set. Pure: the home folder is passed in, never read from the
/// environment here.
#[derive(Clone, Debug)]
pub struct Rules {
    home: PathBuf,
    extra_paths: Vec<PathBuf>,
    extra_names: Vec<String>,
    /// Extra roots inside `~/Library` (iCloud Drive, cloud storage) whose events must
    /// not be dropped by the `~/Library` exclusion.
    included: Vec<PathBuf>,
    /// Index files whose names start with `.` (off by default: `.gitignore`, `.env` and
    /// friends are noise in a launcher, and their names can be revealing on screen).
    include_hidden: bool,
}

/// Files never indexed, whatever the hidden-files setting: Finder and system droppings
/// (`Icon\r` is Finder's custom-folder-icon file).
const SYSTEM_FILES: &[&str] = &[
    ".DS_Store",
    ".localized",
    "Icon\r",
    ".com.apple.timemachine.donotpresent",
];

impl Rules {
    /// Built-in rules for a user whose home folder is `home`.
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            extra_paths: Vec::new(),
            extra_names: Vec::new(),
            included: Vec::new(),
            include_hidden: false,
        }
    }

    /// Add user exclusions: entries containing `/` are absolute paths (the folder and
    /// everything under it), others are folder names skipped wherever they appear.
    pub fn with_exclusions<I, S>(mut self, items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for item in items {
            let item = item.as_ref().trim();
            if item.is_empty() {
                continue;
            }
            if item.contains('/') {
                self.extra_paths
                    .push(PathBuf::from(item.trim_end_matches('/')));
            } else {
                self.extra_names.push(item.to_owned());
            }
        }
        self.extra_paths.sort();
        self.extra_paths.dedup();
        self.extra_names.sort();
        self.extra_names.dedup();
        self
    }

    /// Allow folders that would otherwise be excluded by location (an extra root
    /// inside `~/Library`). Names below them are still filtered as usual.
    pub fn with_included<I, P>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<PathBuf>,
    {
        self.included.extend(paths.into_iter().map(Into::into));
        self.included.sort();
        self.included.dedup();
        self
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// `Decide`-compatible: what to do with the directory `name` at `path`.
    pub fn decide(&self, name: &str, path: &Path, _depth: u32) -> Visit {
        if self.skips_name(name) || self.skips_path(path) {
            return Visit::Skip;
        }
        if is_bundle_name(name) {
            return Visit::Leaf;
        }
        Visit::Descend
    }

    /// Also index hidden files (names starting with `.`). Hidden folders stay skipped.
    pub fn with_hidden_files(mut self, on: bool) -> Self {
        self.include_hidden = on;
        self
    }

    /// Whether a file (or symlink) with this name is indexed.
    pub fn keeps_file(&self, name: &str) -> bool {
        if SYSTEM_FILES.contains(&name) {
            return false;
        }
        self.include_hidden || !name.starts_with('.')
    }

    /// True when a directory with this name is never indexed.
    pub fn skips_name(&self, name: &str) -> bool {
        name.starts_with('.')
            || SKIP_NAMES.contains(&name)
            || self.extra_names.iter().any(|n| n == name)
    }

    /// True when `path` itself is an excluded location (not checking its ancestors'
    /// names; see [`Rules::excludes`]).
    pub fn skips_path(&self, path: &Path) -> bool {
        path == self.home.join("Library")
            || SKIP_PATHS.iter().any(|p| path.starts_with(p))
            || self.extra_paths.iter().any(|p| path.starts_with(p))
    }

    /// True when `path` lies at or below an excluded directory, or inside a bundle.
    /// Used to drop file-system events the index does not care about.
    pub fn excludes(&self, path: &Path) -> bool {
        let included = self.included.iter().find(|p| path.starts_with(p));
        if self.skips_path(path) {
            return true;
        }
        if included.is_none() && path.starts_with(self.home.join("Library")) {
            return true;
        }
        // Only names below an included root count (its own path has "Library" in it).
        let path = match included {
            Some(root) => path.strip_prefix(root).unwrap_or(path),
            None => path,
        };
        let mut comps = path.components().peekable();
        while let Some(c) = comps.next() {
            let Some(name) = c.as_os_str().to_str() else {
                continue;
            };
            if name == "/" {
                continue;
            }
            if self.skips_name(name) {
                return true;
            }
            // Inside a bundle (the bundle itself is fine).
            if is_bundle_name(name) && comps.peek().is_some() {
                return true;
            }
        }
        false
    }

    /// Stable hash of the rule set; a different value means the index must be rebuilt.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv::new();
        h.write(&RULES_VERSION.to_le_bytes());
        h.write(self.home.as_os_str().as_encoded_bytes());
        h.write(b"\0names");
        for n in &self.extra_names {
            h.write(n.as_bytes());
            h.write(b"\0");
        }
        h.write(b"\0paths");
        for p in &self.extra_paths {
            h.write(p.as_os_str().as_encoded_bytes());
            h.write(b"\0");
        }
        if self.include_hidden {
            h.write(b"\0hidden");
        }
        if !self.included.is_empty() {
            h.write(b"\0included");
            for p in &self.included {
                h.write(p.as_os_str().as_encoded_bytes());
                h.write(b"\0");
            }
        }
        h.finish()
    }
}

/// True for package directories (`.app`, `.framework`, …) shown as one item.
/// Drop files (and symlinks) the rules don't keep from a crawl, renumbering parents.
/// Only leaves are removed, so every remaining entry's parent survives.
pub fn filter_files(entries: Vec<WalkEntry>, rules: &Rules) -> Vec<WalkEntry> {
    let keep = |e: &WalkEntry| {
        e.parent == NO_PARENT
            || !matches!(e.kind, EntryKind::File | EntryKind::Symlink)
            || rules.keeps_file(&e.name)
    };
    if entries.iter().all(keep) {
        return entries;
    }
    let mut new_id = vec![NO_PARENT; entries.len()];
    let mut next = 0u32;
    for (i, e) in entries.iter().enumerate() {
        if keep(e) {
            new_id[i] = next;
            next += 1;
        }
    }
    entries
        .into_iter()
        .filter(|e| keep(e))
        .map(|mut e| {
            if e.parent != NO_PARENT {
                e.parent = new_id[e.parent as usize];
            }
            e
        })
        .collect()
}

pub fn is_bundle_name(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            BUNDLE_EXTS.iter().any(|b| b.eq_ignore_ascii_case(ext))
        }
        _ => false,
    }
}

/// 64-bit FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
pub(crate) struct Fnv(u64);

impl Fnv {
    pub(crate) fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    pub(crate) fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules::new("/home/u")
    }

    fn d(r: &Rules, path: &str) -> Visit {
        let p = Path::new(path);
        let name = p.file_name().unwrap().to_str().unwrap();
        r.decide(name, p, 1)
    }

    #[test]
    fn included_library_roots_keep_their_events() {
        let r = rules();
        let icloud = "/home/u/Library/Mobile Documents/com~apple~CloudDocs";
        assert!(r.excludes(Path::new(icloud)));
        let r = rules().with_included(["/home/u/Library/Mobile Documents"]);
        assert!(!r.excludes(Path::new(icloud)));
        assert!(r.excludes(Path::new("/home/u/Library/Caches")));
        assert!(r.excludes(Path::new("/home/u/Library/Mobile Documents/x/node_modules")));
        assert_ne!(rules().hash(), r.hash());
    }

    #[test]
    fn skips_noise_directories() {
        let r = rules();
        for p in [
            "/home/u/.git",
            "/home/u/p/.venv",
            "/home/u/.cache",
            "/home/u/p/node_modules",
            "/home/u/p/target",
            "/home/u/p/build",
            "/home/u/p/dist",
            "/home/u/p/DerivedData",
            "/home/u/p/__pycache__",
            "/home/u/p/venv",
            "/home/u/p/Pods",
            "/home/u/p/vendor",
            "/home/u/Library",
            "/System/Volumes/Data",
        ] {
            assert_eq!(d(&r, p), Visit::Skip, "{p}");
        }
        // Only the home Library, not every folder of that name.
        assert_eq!(d(&r, "/home/u/Documents/Library"), Visit::Descend);
        assert_eq!(d(&r, "/home/u/Documents"), Visit::Descend);
    }

    #[test]
    fn bundles_are_leaves() {
        let r = rules();
        for p in [
            "/Applications/Some Thing.app",
            "/home/u/P.photoslibrary",
            "/home/u/x/Proj.xcodeproj",
            "/home/u/x/Kit.framework",
            "/home/u/x/UPPER.APP",
        ] {
            assert_eq!(d(&r, p), Visit::Leaf, "{p}");
        }
        assert!(!is_bundle_name(".app"));
        assert!(!is_bundle_name("app"));
    }

    #[test]
    fn user_exclusions_and_hash() {
        let base = rules();
        let extra = rules().with_exclusions(["Archive", "/home/u/Big/", " "]);
        assert_eq!(d(&extra, "/home/u/x/Archive"), Visit::Skip);
        assert_eq!(d(&extra, "/home/u/Big"), Visit::Skip);
        assert_eq!(d(&extra, "/home/u/Big/sub"), Visit::Skip);
        assert_eq!(d(&base, "/home/u/x/Archive"), Visit::Descend);

        assert_eq!(base.hash(), rules().hash(), "stable");
        assert_ne!(base.hash(), extra.hash());
        assert_ne!(base.hash(), Rules::new("/home/v").hash());
        // Order of user entries does not matter.
        let a = rules().with_exclusions(["a", "b"]).hash();
        let b = rules().with_exclusions(["b", "a"]).hash();
        assert_eq!(a, b);
    }

    #[test]
    fn excludes_paths_below_rules() {
        let r = rules();
        assert!(r.excludes(Path::new("/home/u/p/node_modules/x/y")));
        assert!(r.excludes(Path::new("/home/u/Library/Caches/z")));
        assert!(r.excludes(Path::new("/home/u/.config")));
        assert!(r.excludes(Path::new("/home/u/A.app/Contents")));
        assert!(!r.excludes(Path::new("/home/u/A.app")));
        assert!(!r.excludes(Path::new("/home/u/Documents/notes")));
    }

    #[test]
    fn hidden_files_are_off_by_default_and_system_files_always() {
        let r = Rules::new("/home/u");
        assert!(r.keeps_file("notes.txt"));
        assert!(!r.keeps_file(".env"));
        assert!(!r.keeps_file(".DS_Store"));
        let on = Rules::new("/home/u").with_hidden_files(true);
        assert!(on.keeps_file(".env"));
        assert!(!on.keeps_file(".DS_Store"));
        assert!(!on.keeps_file("Icon\r"));
        assert_ne!(r.hash(), on.hash(), "switching must rebuild the index");
    }

    #[test]
    fn filtering_files_renumbers_parents() {
        let e = |parent: u32, name: &str, kind: EntryKind| WalkEntry {
            parent,
            name: name.into(),
            kind,
            mtime: 0,
        };
        let walk = vec![
            e(NO_PARENT, "/home/u", EntryKind::Dir), // 0
            e(0, ".env", EntryKind::File),           // 1 dropped
            e(0, ".DS_Store", EntryKind::File),      // 2 dropped
            e(0, "src", EntryKind::Dir),             // 3 → 1
            e(3, "main.rs", EntryKind::File),        // 4 → 2
            e(3, ".hidden", EntryKind::Symlink),     // 5 dropped
            e(3, "lib", EntryKind::Dir),             // 6 → 3
            e(6, "a.rs", EntryKind::File),           // 7 → 4
        ];
        let out = filter_files(walk, &Rules::new("/home/u"));
        let names: Vec<(&str, u32)> = out.iter().map(|e| (e.name.as_str(), e.parent)).collect();
        assert_eq!(
            names,
            [
                ("/home/u", NO_PARENT),
                ("src", 0),
                ("main.rs", 1),
                ("lib", 1),
                ("a.rs", 3)
            ]
        );
    }
}
