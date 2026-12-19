//! OS services behind platform-neutral types (ADR-0004).
//!
//! Feature modules use only the items re-exported here. Each OS provides the same API in
//! its own submodule; today only macOS is implemented, other targets get inert fallbacks
//! so the rest of the workspace still type-checks.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(not(target_os = "macos"))]
mod fallback;
#[cfg(not(target_os = "macos"))]
use fallback as imp;

#[derive(Debug)]
pub struct PlatformError(pub String);

impl std::fmt::Display for PlatformError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PlatformError {}

// ---------------------------------------------------------------- paths

/// Per-user data directory (`~/Library/Application Support/Kestrel` on macOS).
pub fn data_dir() -> PathBuf {
    imp::data_dir()
}

// ---------------------------------------------------------------- self metrics (ADR-0014)

/// A point-in-time reading of this process's CPU time and memory footprint.
#[derive(Clone, Copy, Debug)]
pub struct ProcessSample {
    pub cpu_time: Duration,
    /// Activity Monitor's "Memory" figure (phys_footprint), not RSS.
    pub footprint_bytes: u64,
    pub taken: Instant,
}

impl ProcessSample {
    pub fn now() -> Self {
        imp::process_sample()
    }

    /// Average CPU use between two samples, as a percentage of one core.
    pub fn cpu_percent_since(&self, earlier: &ProcessSample) -> f32 {
        let wall = self
            .taken
            .saturating_duration_since(earlier.taken)
            .as_secs_f32();
        if wall <= 0.0 {
            return 0.0;
        }
        let cpu = self.cpu_time.saturating_sub(earlier.cpu_time).as_secs_f32();
        cpu / wall * 100.0
    }
}

// ---------------------------------------------------------------- keep awake

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwakeMode {
    /// Keep both the system and the display awake.
    SystemAndDisplay,
    /// Keep the system awake but let the display sleep.
    SystemOnly,
}

/// Holds an OS power assertion for as long as it is alive. Dropping it releases it.
pub struct AwakeAssertion(#[allow(dead_code)] imp::AwakeAssertion);

impl AwakeAssertion {
    pub fn acquire(mode: AwakeMode, reason: &str) -> Result<Self, PlatformError> {
        imp::AwakeAssertion::acquire(mode, reason).map(Self)
    }
}

// ---------------------------------------------------------------- status item

/// Where the status item was clicked, in the clicked display's coordinates
/// (top-left origin, points), plus that display's size so callers can clamp.
#[derive(Clone, Copy, Debug)]
pub struct StatusClick {
    pub display_id: u32,
    pub button_x: f32,
    pub button_width: f32,
    /// Bottom edge of the menu bar on that display.
    pub menu_bar_bottom: f32,
    pub display_width: f32,
}

pub struct StatusItemConfig {
    pub tooltip: &'static str,
    /// Monochrome SVG used as a template image (adapts to light/dark menu bars).
    pub icon_svg: &'static [u8],
}

/// The menu-bar icon. Lives until dropped.
pub struct StatusItem(#[allow(dead_code)] imp::StatusItem);

impl StatusItem {
    /// Must be called on the main thread.
    pub fn install(config: StatusItemConfig, clicks: async_channel::Sender<StatusClick>) -> Self {
        Self(imp::StatusItem::install(config, clicks))
    }
}

// ---------------------------------------------------------------- displays (ADR-0008)

/// Geometry of one display in its own top-left-origin point space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayGeometry {
    pub id: u32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// Height of the menu bar strip (taller on notched displays).
    pub menu_bar_height: f32,
    /// Camera housing, if any: (x, width, height).
    pub notch: Option<(f32, f32, f32)>,
}

/// All connected displays, queried fresh (call at show time, never cache).
pub fn displays() -> Vec<DisplayGeometry> {
    imp::displays()
}

// ---------------------------------------------------------------- time

/// Local wall-clock hour (0–23) and minute for `at`.
pub fn local_hour_minute(at: SystemTime) -> (u32, u32) {
    let secs = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as libc::time_t;
    // SAFETY: localtime_r writes into the provided, properly sized `tm`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&secs, &mut tm).is_null() };
    if ok {
        (tm.tm_hour as u32, tm.tm_min as u32)
    } else {
        (0, 0)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn assertions() -> String {
        let out = std::process::Command::new("pmset")
            .args(["-g", "assertions"])
            .output()
            .expect("pmset");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn awake_assertion_is_held_and_released() {
        let reason = format!("kestrel-test-{}", std::process::id());
        let a = AwakeAssertion::acquire(AwakeMode::SystemAndDisplay, &reason).expect("acquire");
        let held = assertions();
        assert!(held.contains(&reason), "assertion not listed:\n{held}");
        drop(a);
        assert!(!assertions().contains(&reason), "assertion not released");
    }

    #[test]
    fn process_sample_reports_memory() {
        let a = ProcessSample::now();
        assert!(a.footprint_bytes > 0);
        let b = ProcessSample::now();
        assert!(b.cpu_percent_since(&a) >= 0.0);
    }
}
