//! What gets indexed, from the module settings (ADR-0073). Pure: the home folder is
//! passed in, never read from the environment here.
//!
//! The index root is the home folder with the engine's default rules. Folders macOS
//! guards with a privacy prompt (Desktop, Documents, Downloads, iCloud Drive, cloud
//! storage, Pictures, Movies, Music) are left out until the user turns each one on, so
//! the launcher never triggers a prompt by itself.

use crate::Rules;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A folder behind a macOS privacy (TCC) prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protected {
    Desktop,
    Documents,
    Downloads,
    IcloudDrive,
    CloudStorage,
    Pictures,
    Movies,
    Music,
}

impl Protected {
    pub const ALL: [Protected; 8] = [
        Protected::Desktop,
        Protected::Documents,
        Protected::Downloads,
        Protected::IcloudDrive,
        Protected::CloudStorage,
        Protected::Pictures,
        Protected::Movies,
        Protected::Music,
    ];

    /// Folder name as shown in settings ("Search Desktop").
    pub fn label(self) -> &'static str {
        match self {
            Protected::Desktop => "Desktop",
            Protected::Documents => "Documents",
            Protected::Downloads => "Downloads",
            Protected::IcloudDrive => "iCloud Drive",
            Protected::CloudStorage => "Cloud storage",
            Protected::Pictures => "Pictures",
            Protected::Movies => "Movies",
            Protected::Music => "Music",
        }
    }

    /// Path relative to the home folder.
    pub fn rel_path(self) -> &'static str {
        match self {
            Protected::Desktop => "Desktop",
            Protected::Documents => "Documents",
            Protected::Downloads => "Downloads",
            Protected::IcloudDrive => "Library/Mobile Documents",
            Protected::CloudStorage => "Library/CloudStorage",
            Protected::Pictures => "Pictures",
            Protected::Movies => "Movies",
            Protected::Music => "Music",
        }
    }

    /// Inside `~/Library`, which the rules skip: indexed as an extra root when on.
    pub fn in_library(self) -> bool {
        matches!(self, Protected::IcloudDrive | Protected::CloudStorage)
    }

    pub fn path(self, home: &Path) -> PathBuf {
        home.join(self.rel_path())
    }
}

/// Persisted in `settings.json` under `modules.launcher`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherSettings {
    /// Protected folders the user turned on. Empty by default: no permission prompts.
    pub protected: Vec<Protected>,
    /// User exclusions: folder names (skipped wherever they appear) or paths (absolute
    /// or `~/…`, the folder and everything below it).
    pub exclusions: Vec<String>,
    /// The user answered the in-launcher "search your Desktop, Documents and Downloads?"
    /// hint ("Not now"); it is not shown again.
    pub folder_hint_dismissed: bool,
    /// Also index hidden files (`.zshrc`, `.env`, …). Off by default.
    pub include_hidden: bool,
}

/// The folders the in-launcher hint offers: where most people look for files.
pub const COMMON: [Protected; 3] = [
    Protected::Desktop,
    Protected::Documents,
    Protected::Downloads,
];

impl LauncherSettings {
    /// Show the hint: none of the common folders is searched and it was not dismissed.
    pub fn wants_folder_hint(&self) -> bool {
        !self.folder_hint_dismissed && COMMON.iter().all(|p| !self.includes(*p))
    }

    pub fn includes(&self, p: Protected) -> bool {
        self.protected.contains(&p)
    }

    pub fn set(&mut self, p: Protected, on: bool) {
        self.protected.retain(|q| *q != p);
        if on {
            self.protected.push(p);
            self.protected.sort();
        }
    }

    /// Parse the comma- or newline-separated exclusions field.
    pub fn parse_exclusions(text: &str) -> Vec<String> {
        let mut out: Vec<String> = text
            .split([',', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        out.dedup();
        out
    }

    /// The crawl configuration these settings describe for a user whose home is `home`.
    pub fn index_config(&self, home: &Path) -> IndexConfig {
        let mut roots = vec![home.to_path_buf()];
        let mut included = Vec::new();
        let mut exclusions: Vec<String> = self
            .exclusions
            .iter()
            .map(|e| expand_home(e.trim(), home))
            .filter(|e| !e.is_empty())
            .collect();
        for p in Protected::ALL {
            let on = self.includes(p);
            match (p.in_library(), on) {
                (true, true) => {
                    roots.push(p.path(home));
                    included.push(p.path(home));
                }
                (true, false) => {} // ~/Library is skipped by the rules anyway
                (false, true) => {}
                (false, false) => exclusions.push(p.path(home).to_string_lossy().into_owned()),
            }
        }
        IndexConfig {
            home: home.to_path_buf(),
            roots,
            exclusions,
            included,
            include_hidden: self.include_hidden,
        }
    }
}

fn expand_home(item: &str, home: &Path) -> String {
    match item.strip_prefix("~/") {
        Some(rest) => home.join(rest).to_string_lossy().into_owned(),
        None if item == "~" => home.to_string_lossy().into_owned(),
        None => item.to_owned(),
    }
}

/// Everything the crawl needs, passed to the index helper process as JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexConfig {
    pub home: PathBuf,
    pub roots: Vec<PathBuf>,
    /// Folder names or absolute paths left out.
    pub exclusions: Vec<String>,
    /// Extra roots inside `~/Library` (their events must not be dropped).
    pub included: Vec<PathBuf>,
    /// Index files whose names start with `.`.
    #[serde(default)]
    pub include_hidden: bool,
}

/// Folders whose changes mean the installed-apps list should be reloaded.
pub fn app_dirs(home: &Path) -> [PathBuf; 2] {
    [PathBuf::from("/Applications"), home.join("Applications")]
}

/// FSEvents accepts at most this many exclusion paths.
const MAX_WATCH_EXCLUSIONS: usize = 8;

/// Noisy `~/Library` folders excluded from the event stream when `~/Library` itself
/// must stay watched (an extra root lives inside it).
const NOISY_LIBRARY: &[&str] = &[
    "Library/Caches",
    "Library/Containers",
    "Library/Group Containers",
    "Library/Application Support",
    "Library/Logs",
    "Library/Metadata",
];

impl IndexConfig {
    pub fn rules(&self) -> Rules {
        Rules::new(&self.home)
            .with_exclusions(&self.exclusions)
            .with_included(self.included.iter().cloned())
            .with_hidden_files(self.include_hidden)
    }

    /// Paths for the one FSEvents stream (index roots plus the app folders) and the
    /// paths the OS should filter out of it (at most 8, the busiest first).
    pub fn watch_plan(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let mut paths: Vec<PathBuf> = Vec::new();
        for p in self.roots.iter().chain(app_dirs(&self.home).iter()) {
            if !paths.iter().any(|q| p.starts_with(q)) {
                paths.retain(|q| !q.starts_with(p));
                paths.push(p.clone());
            }
        }
        let library = self.home.join("Library");
        let mut exclude: Vec<PathBuf> = if self.included.iter().any(|p| p.starts_with(&library)) {
            NOISY_LIBRARY.iter().map(|r| self.home.join(r)).collect()
        } else {
            vec![library]
        };
        // Excluded protected folders: their events would be dropped by the rules anyway.
        for p in Protected::ALL {
            let path = p.path(&self.home);
            if !p.in_library() && self.exclusions.iter().any(|e| Path::new(e) == path) {
                exclude.push(path);
            }
        }
        exclude.truncate(MAX_WATCH_EXCLUSIONS);
        (paths, exclude)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kestrel_platform::fsindex::Visit;

    const HOME: &str = "/Users/u";

    fn home() -> PathBuf {
        PathBuf::from(HOME)
    }

    #[test]
    fn protected_folders_are_excluded_by_default() {
        let cfg = LauncherSettings::default().index_config(&home());
        assert_eq!(cfg.roots, [home()]);
        assert!(cfg.included.is_empty());
        let rules = cfg.rules();
        for name in [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Movies",
            "Music",
        ] {
            let p = home().join(name);
            assert_eq!(rules.decide(name, &p, 1), Visit::Skip, "{name}");
            assert!(rules.excludes(&p.join("x")), "{name} events");
        }
        // iCloud Drive and cloud storage live in ~/Library, skipped by the rules.
        assert!(rules.excludes(&home().join("Library/Mobile Documents/x")));
        assert!(rules.excludes(&home().join("Library/CloudStorage/x")));
        // Everything else in home is indexed.
        assert_eq!(
            rules.decide("Projects", &home().join("Projects"), 1),
            Visit::Descend
        );
    }

    #[test]
    fn turning_a_folder_on_indexes_it_and_changes_the_hash() {
        let off = LauncherSettings::default();
        let mut on = off.clone();
        assert!(on.wants_folder_hint());
        on.set(Protected::Desktop, true);
        assert!(!on.wants_folder_hint());
        on.set(Protected::IcloudDrive, true);
        assert!(on.includes(Protected::Desktop));
        let cfg = on.index_config(&home());
        let rules = cfg.rules();
        assert_eq!(
            rules.decide("Desktop", &home().join("Desktop"), 1),
            Visit::Descend
        );
        assert_eq!(
            rules.decide("Documents", &home().join("Documents"), 1),
            Visit::Skip
        );
        let icloud = home().join("Library/Mobile Documents");
        assert_eq!(cfg.roots, [home(), icloud.clone()]);
        assert!(!rules.excludes(&icloud.join("com~apple~CloudDocs")));
        assert_ne!(
            off.index_config(&home()).rules().hash(),
            rules.hash(),
            "rebuild when a folder is turned on"
        );
        on.set(Protected::Desktop, false);
        assert!(!on.includes(Protected::Desktop));
    }

    #[test]
    fn user_exclusions_expand_home() {
        let s = LauncherSettings {
            exclusions: LauncherSettings::parse_exclusions(" Archive, ~/Projects/old ,\n,"),
            ..Default::default()
        };
        assert_eq!(s.exclusions, ["Archive", "~/Projects/old"]);
        let rules = s.index_config(&home()).rules();
        assert_eq!(
            rules.decide("Archive", &home().join("x/Archive"), 2),
            Visit::Skip
        );
        assert_eq!(
            rules.decide("old", &home().join("Projects/old"), 2),
            Visit::Skip
        );
        assert_eq!(
            rules.decide("new", &home().join("Projects/new"), 2),
            Visit::Descend
        );
    }

    #[test]
    fn settings_round_trip_and_tolerate_missing_fields() {
        let mut s = LauncherSettings::default();
        s.set(Protected::CloudStorage, true);
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["protected"][0], "cloud_storage");
        let back: LauncherSettings = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
        let empty: LauncherSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, LauncherSettings::default());
    }

    #[test]
    fn watch_plan_covers_roots_and_app_folders_and_skips_noise() {
        let cfg = LauncherSettings::default().index_config(&home());
        let (paths, exclude) = cfg.watch_plan();
        // ~/Applications is inside home: one stream path for both.
        assert_eq!(paths, [home(), PathBuf::from("/Applications")]);
        assert_eq!(exclude[0], home().join("Library"));
        assert!(exclude.contains(&home().join("Desktop")));
        assert!(exclude.len() <= 8);

        let mut s = LauncherSettings::default();
        s.set(Protected::IcloudDrive, true);
        let (paths, exclude) = s.index_config(&home()).watch_plan();
        assert_eq!(paths, [home(), PathBuf::from("/Applications")]);
        assert!(!exclude.contains(&home().join("Library")));
        assert!(exclude.contains(&home().join("Library/Caches")));
        assert!(exclude.len() <= 8);
    }
}
