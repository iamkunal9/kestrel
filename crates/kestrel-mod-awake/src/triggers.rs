//! Pure trigger state machines (ADR-0038). No OS calls here: the module feeds them
//! readings from `kestrel-platform` and acts on what they return, so they are unit-tested.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

// ---- battery guard

/// Ends a session when the battery *drops* below the threshold while on battery power.
/// If the session starts already below it, the guard waits for the charge to rise above
/// the threshold (or AC to be connected) first, so a session the user just started is
/// not killed instantly.
#[derive(Clone, Debug)]
pub struct BatteryGuard {
    threshold: u8,
    armed: bool,
}

impl BatteryGuard {
    pub fn new(threshold: u8, on_battery: bool, percent: u8) -> Self {
        Self {
            threshold,
            armed: !(on_battery && percent < threshold),
        }
    }

    /// Feed a new reading; `true` means "end the session now".
    pub fn observe(&mut self, on_battery: bool, percent: u8) -> bool {
        let below = on_battery && percent < self.threshold;
        if !below {
            self.armed = true;
            return false;
        }
        std::mem::take(&mut self.armed)
    }
}

// ---- watched apps

/// Entries without a dot (`cargo`) are CLI process names; others are bundle ids.
pub fn is_cli(entry: &str) -> bool {
    !entry.contains('.')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transition {
    /// First watched app appeared: start a session for it.
    Start(String),
    /// Last watched app went away: end the trigger's session.
    Stop,
    None,
}

/// Which watched apps/processes are running right now.
#[derive(Clone, Debug, Default)]
pub struct AppSet {
    watched: Vec<String>,
    running: BTreeSet<String>,
}

impl AppSet {
    pub fn new(watched: &[String]) -> Self {
        Self {
            watched: watched.to_vec(),
            running: BTreeSet::new(),
        }
    }

    pub fn watched(&self) -> &[String] {
        &self.watched
    }

    pub fn has_cli(&self) -> bool {
        self.watched.iter().any(|w| is_cli(w))
    }

    /// The watched entry that keeps the session alive (first match in list order).
    pub fn active(&self) -> Option<&str> {
        self.watched
            .iter()
            .find(|w| self.running.contains(*w))
            .map(String::as_str)
    }

    fn transition(&self, before: bool) -> Transition {
        match (before, self.active()) {
            (false, Some(a)) => Transition::Start(a.to_owned()),
            (true, None) => Transition::Stop,
            _ => Transition::None,
        }
    }

    /// Seed from everything currently running (bundle ids and process names).
    pub fn reset<'a>(&mut self, running: impl IntoIterator<Item = &'a str>) -> Transition {
        let before = self.active().is_some();
        let all: BTreeSet<&str> = running.into_iter().collect();
        self.running = self
            .watched
            .iter()
            .filter(|w| all.contains(w.as_str()))
            .cloned()
            .collect();
        self.transition(before)
    }

    pub fn launched(&mut self, bundle_id: &str) -> Transition {
        let before = self.active().is_some();
        if self.watched.iter().any(|w| w == bundle_id) {
            self.running.insert(bundle_id.to_owned());
        }
        self.transition(before)
    }

    pub fn terminated(&mut self, bundle_id: &str) -> Transition {
        let before = self.active().is_some();
        self.running.remove(bundle_id);
        self.transition(before)
    }

    /// Replace the CLI half of the set from a process scan.
    pub fn processes<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) -> Transition {
        let before = self.active().is_some();
        let names: BTreeSet<&str> = names.into_iter().collect();
        for w in self.watched.iter().filter(|w| is_cli(w)) {
            if names.contains(w.as_str()) {
                self.running.insert(w.clone());
            } else {
                self.running.remove(w);
            }
        }
        self.transition(before)
    }
}

// ---- download stability

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Download {
    /// Still growing, or not yet stable for the full window.
    Active,
    /// Size unchanged for the stall window.
    Stalled,
    /// The file disappeared (browsers rename the temp file when done).
    Gone,
}

/// Tracks a watched file/folder's size; ends when it stops changing.
#[derive(Clone, Debug)]
pub struct DownloadWatch {
    stall: Duration,
    last: Option<u64>,
    since: Instant,
}

impl DownloadWatch {
    pub fn new(stall: Duration, now: Instant) -> Self {
        Self {
            stall,
            last: None,
            since: now,
        }
    }

    pub fn observe(&mut self, size: Option<u64>, now: Instant) -> Download {
        let Some(size) = size else {
            return Download::Gone;
        };
        if self.last != Some(size) {
            self.last = Some(size);
            self.since = now;
            return Download::Active;
        }
        if now.saturating_duration_since(self.since) >= self.stall {
            Download::Stalled
        } else {
            Download::Active
        }
    }
}

/// Total size of a file, or of a folder's contents (bounded walk), `None` if missing.
pub fn path_size(path: &std::path::Path) -> Option<u64> {
    fn walk(dir: &std::path::Path, depth: u8, budget: &mut u32) -> u64 {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut total = 0;
        for e in rd.flatten() {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let Ok(md) = e.metadata() else { continue };
            total += if md.is_dir() && depth > 0 {
                walk(&e.path(), depth - 1, budget)
            } else {
                md.len()
            };
        }
        total
    }
    let md = std::fs::metadata(path).ok()?;
    Some(if md.is_dir() {
        walk(path, 3, &mut 5000)
    } else {
        md.len()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_ends_on_crossing_only() {
        let mut g = BatteryGuard::new(15, true, 40);
        assert!(!g.observe(true, 20));
        assert!(!g.observe(true, 15));
        assert!(g.observe(true, 14), "crossing below 15% ends the session");
        assert!(!g.observe(true, 13), "fires once");
    }

    #[test]
    fn battery_ignores_ac_and_starting_below() {
        let mut g = BatteryGuard::new(15, false, 5);
        assert!(!g.observe(false, 5), "on AC never ends");
        assert!(g.observe(true, 5), "unplugged while low ends");

        let mut g = BatteryGuard::new(15, true, 10);
        assert!(
            !g.observe(true, 9),
            "started below: wait for a recovery first"
        );
        assert!(!g.observe(false, 9), "plugged in re-arms");
        assert!(g.observe(true, 9));
    }

    fn set(w: &[&str]) -> AppSet {
        AppSet::new(&w.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn app_set_membership() {
        let mut s = set(&["cargo", "com.apple.dt.Xcode", "com.docker.docker"]);
        assert!(s.has_cli());
        assert_eq!(s.launched("com.apple.Safari"), Transition::None);
        assert_eq!(
            s.launched("com.docker.docker"),
            Transition::Start("com.docker.docker".into())
        );
        assert_eq!(s.launched("com.apple.dt.Xcode"), Transition::None);
        assert_eq!(s.active(), Some("com.apple.dt.Xcode"), "list order wins");
        assert_eq!(s.terminated("com.docker.docker"), Transition::None);
        assert_eq!(s.terminated("com.apple.dt.Xcode"), Transition::Stop);
        assert_eq!(s.terminated("com.apple.dt.Xcode"), Transition::None);
    }

    #[test]
    fn app_set_processes_and_reset() {
        let mut s = set(&["cargo", "com.apple.dt.Xcode"]);
        assert_eq!(
            s.reset(["launchd", "com.apple.dt.Xcode"]),
            Transition::Start("com.apple.dt.Xcode".into())
        );
        assert_eq!(s.processes(["zsh", "cargo"]), Transition::None);
        assert_eq!(s.terminated("com.apple.dt.Xcode"), Transition::None);
        assert_eq!(s.active(), Some("cargo"));
        assert_eq!(s.processes(["zsh"]), Transition::Stop);
        assert!(!set(&["com.a.b"]).has_cli());
        assert!(is_cli("cargo") && !is_cli("com.apple.dt.Xcode"));
    }

    #[test]
    fn download_ends_when_stable_or_gone() {
        let t0 = Instant::now();
        let s = |n| t0 + Duration::from_secs(n);
        let mut d = DownloadWatch::new(Duration::from_secs(30), t0);
        assert_eq!(d.observe(Some(10), s(0)), Download::Active);
        assert_eq!(d.observe(Some(20), s(5)), Download::Active);
        assert_eq!(d.observe(Some(20), s(30)), Download::Active, "25 s stable");
        assert_eq!(d.observe(Some(30), s(34)), Download::Active, "grew: reset");
        assert_eq!(d.observe(Some(30), s(60)), Download::Active);
        assert_eq!(d.observe(Some(30), s(64)), Download::Stalled);
        assert_eq!(d.observe(None, s(65)), Download::Gone);
    }

    #[test]
    fn path_size_of_file_and_folder() {
        let dir = std::env::temp_dir().join(format!("kestrel-dl-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("a.part"), [0u8; 100]).unwrap();
        std::fs::write(dir.join("inner/b"), [0u8; 50]).unwrap();
        assert_eq!(path_size(&dir.join("a.part")), Some(100));
        assert_eq!(path_size(&dir), Some(150));
        assert_eq!(path_size(&dir.join("missing")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
