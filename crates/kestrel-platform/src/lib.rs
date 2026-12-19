//! OS services behind platform-neutral types (ADR-0004).
//!
//! Feature modules use only the items re-exported here. Each OS provides the same API in
//! its own submodule; today only macOS is implemented, other targets get inert fallbacks
//! so the rest of the workspace still type-checks.

pub mod keys;

pub use keys::{Chord, Mods};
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

    /// Where the icon currently is (None if hidden, e.g. behind the notch).
    pub fn anchor(&self) -> Option<StatusClick> {
        self.0.anchor()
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

// ---------------------------------------------------------------- global hotkeys

/// A registered global shortcut fired (`pressed`) or was released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyEvent {
    pub id: u32,
    pub pressed: bool,
}

pub mod hotkeys {
    use super::*;
    /// Install the event handler once; events arrive on `events` (main thread).
    pub fn init(events: async_channel::Sender<HotkeyEvent>) {
        imp::hotkeys::init(events)
    }
    /// Register (or re-register) shortcut `id`. Errors if another app owns the chord.
    pub fn register(id: u32, chord: &Chord) -> Result<(), PlatformError> {
        imp::hotkeys::register(id, chord)
    }
    pub fn unregister(id: u32) {
        imp::hotkeys::unregister(id)
    }
}

// ---------------------------------------------------------------- hold-fn

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FnKeyEvent {
    Down,
    Up,
    /// Esc pressed while fn is held.
    Cancel,
    /// Another key pressed while fn is held (fn used as a modifier, e.g. fn+F5).
    Chord,
}

/// Watches the fn/Globe key while alive. Needs Accessibility.
pub struct FnKeyMonitor(#[allow(dead_code)] imp::fn_tap::FnTap);

impl FnKeyMonitor {
    pub fn start(events: async_channel::Sender<FnKeyEvent>) -> Result<Self, PlatformError> {
        imp::fn_tap::FnTap::start(events).map(Self)
    }
}

// ---------------------------------------------------------------- pasteboard + apps

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub pid: i32,
    pub bundle_id: String,
    pub name: String,
}

pub mod input {
    use super::*;
    pub use imp::input::{KESTREL_TYPE, TRANSIENT_TYPE};
    pub fn pasteboard_change_count() -> isize {
        imp::input::pasteboard_change_count()
    }
    /// Replace the clipboard with text; returns the new change count.
    pub fn write_text(text: &str, transient: bool) -> isize {
        imp::input::write_text(text, transient)
    }
    /// Synthesize ⌘V into the frontmost app (needs Accessibility).
    pub fn post_paste() -> Result<(), PlatformError> {
        imp::input::post_paste()
    }
    pub fn frontmost_app() -> Option<AppInfo> {
        imp::input::frontmost_app()
    }
    pub fn activate_app(pid: i32) -> bool {
        imp::input::activate_app(pid)
    }
    pub fn running_bundle_ids() -> Vec<String> {
        imp::input::running_bundle_ids()
    }
    pub fn open_url(url: &str) -> bool {
        imp::input::open_url(url)
    }
}

// ---------------------------------------------------------------- permissions

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Permission {
    Accessibility,
    ScreenRecording,
    Microphone,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Permission::Accessibility => "Accessibility",
            Permission::ScreenRecording => "Screen Recording",
            Permission::Microphone => "Microphone",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
}

pub mod permissions {
    use super::*;
    pub fn check(p: Permission) -> PermissionState {
        imp::permissions::check(p)
    }
    /// Show the system prompt (once) or register the app in the list.
    pub fn request(p: Permission) {
        imp::permissions::request(p)
    }
    pub fn open_settings(p: Permission) {
        imp::permissions::open_settings(p)
    }
}

// ---------------------------------------------------------------- overlay windows

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayLevel {
    /// Above the menu bar (notch HUD).
    Hud,
    /// Above everything (area selection).
    Selection,
    /// Floating above normal windows (pinned screenshots).
    Floating,
}

/// Make a GPUI window borderless at an exact rect on `display_id` (top-left points),
/// able to cover the menu bar and notch. `ns_view` comes from the raw window handle.
pub fn configure_overlay(
    ns_view: *mut std::ffi::c_void,
    display_id: u32,
    rect: (f32, f32, f32, f32),
    level: OverlayLevel,
) {
    imp::overlay::configure(ns_view, display_id, rect, level)
}

// ---------------------------------------------------------------- voice (ADR-0021, ADR-0032)
// Everything voice dictation needs from the OS. Compiled only with the `voice` feature.

#[cfg(feature = "voice")]
pub mod voice {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    /// Native format of the microphone stream (interleaved f32).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct AudioFormat {
        pub sample_rate: u32,
        pub channels: u16,
    }

    /// Receives interleaved f32 frames on the audio thread.
    pub type AudioSink = Box<dyn FnMut(&[f32], AudioFormat) + Send>;

    /// The default microphone, open while alive. Dropping it stops the stream (and the
    /// system's mic indicator). `on_data` runs on the audio thread: keep it cheap.
    pub struct AudioInput(#[allow(dead_code)] imp::voice::AudioInput);

    impl AudioInput {
        pub fn start(on_data: AudioSink) -> Result<(Self, AudioFormat), PlatformError> {
            imp::voice::AudioInput::start(on_data).map(|(a, f)| (Self(a), f))
        }
    }

    /// Which on-device recognizer the OS offers.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SpeechEngine {
        /// SpeechAnalyzer + SpeechTranscriber (macOS 26+).
        Transcriber,
        /// SFSpeechRecognizer, on-device only (older macOS; asks for Speech Recognition).
        Legacy,
        Unavailable,
    }

    pub fn speech_engine() -> SpeechEngine {
        imp::voice::speech_engine()
    }

    /// One on-device recognition. `begin` returns at once and prepares the model in the
    /// background; `feed` 16 kHz mono f32; `finish` blocks (call off the main thread).
    /// Dropping an unfinished session cancels it.
    pub struct SpeechSession(imp::voice::SpeechSession);

    impl SpeechSession {
        /// `locale` like `"en_US"`; `None` = the user's current locale.
        pub fn begin(locale: Option<&str>) -> Result<Self, PlatformError> {
            imp::voice::SpeechSession::begin(locale).map(Self)
        }
        pub fn feed(&mut self, pcm_16k_mono: &[f32]) {
            self.0.feed(pcm_16k_mono)
        }
        pub fn finish(self, timeout: Duration) -> Result<String, PlatformError> {
            self.0.finish(timeout)
        }
    }

    pub struct HttpRequest {
        pub method: &'static str,
        pub url: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        pub timeout: Duration,
    }

    pub struct HttpResponse {
        pub status: u16,
        pub body: Vec<u8>,
    }

    /// Blocking HTTP(S) request with the system stack. `progress` receives bytes received
    /// so far; setting `cancel` aborts. Call from a background thread.
    pub fn http_send(
        req: &HttpRequest,
        progress: Option<&AtomicU64>,
        cancel: Option<&AtomicBool>,
    ) -> Result<HttpResponse, PlatformError> {
        imp::voice::http_send(req, progress, cancel)
    }

    pub fn sha256(data: &[u8]) -> [u8; 32] {
        imp::voice::sha256(data)
    }

    pub fn sha256_file(path: &std::path::Path) -> Result<[u8; 32], PlatformError> {
        imp::voice::sha256_file(path)
    }

    /// Secret from the user's keychain (generic password `service`/`account`).
    pub fn secret_get(service: &str, account: &str) -> Option<String> {
        imp::voice::secret_get(service, account)
    }
    pub fn secret_set(service: &str, account: &str, value: &str) -> Result<(), PlatformError> {
        imp::voice::secret_set(service, account, value)
    }
    pub fn secret_delete(service: &str, account: &str) -> Result<(), PlatformError> {
        imp::voice::secret_delete(service, account)
    }

    /// The Globe/fn key's system action (`AppleFnUsageType`): 0 Do Nothing, 1 Change
    /// Input Source, 2 Emoji & Symbols, 3 Start Dictation; `None` = unset (Emoji).
    pub fn fn_usage() -> Option<i64> {
        imp::voice::read_fn_usage()
    }
    /// Persist a new Globe action (`None` removes the key). Returns true if it applied
    /// immediately; false means it takes effect after logging out and in.
    pub fn set_fn_usage(value: Option<i64>) -> bool {
        imp::voice::write_fn_usage(value) && imp::voice::apply_fn_usage(value.unwrap_or(2))
    }

    /// Display (id as in `DisplayGeometry::id`) holding the frontmost app's window.
    pub fn focused_display() -> Option<u32> {
        imp::voice::focused_display()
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

// ---------------------------------------------------------------- login item (ADR-0037)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItemStatus {
    Enabled,
    Disabled,
    /// Registered, but the user must allow it in System Settings › Login Items.
    RequiresApproval,
    /// Not running from a signed app bundle (e.g. `cargo run`), or the OS refused.
    Unavailable,
}

pub mod login_item {
    use super::*;
    pub fn status() -> LoginItemStatus {
        imp::login::status()
    }
    /// Register or unregister the running app as a login item.
    pub fn set(enabled: bool) -> Result<(), PlatformError> {
        imp::login::set(enabled)
    }
    pub fn open_settings() {
        imp::login::open_settings()
    }
    /// The running app's bundle id, `None` when not launched from a bundle.
    pub fn bundle_id() -> Option<String> {
        imp::login::bundle_id()
    }
}

// ---------------------------------------------------------------- keep-awake triggers (ADR-0038)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryReading {
    pub on_battery: bool,
    pub percent: u8,
}

/// Internal battery state; `None` on Macs without a battery.
pub fn battery() -> Option<BatteryReading> {
    imp::battery()
}

/// Sends `()` whenever a power source changes (percent, AC ↔ battery). Event-driven;
/// stops when dropped.
pub struct PowerSourceWatch(#[allow(dead_code)] imp::PowerSourceWatch);

impl PowerSourceWatch {
    pub fn start(events: async_channel::Sender<()>) -> Result<Self, PlatformError> {
        imp::PowerSourceWatch::start(events).map(Self)
    }
}

/// A GUI app (by bundle id) launched or quit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEvent {
    Launched(String),
    Terminated(String),
}

/// Observes app launches/quits while alive (no polling).
pub struct AppWatch(#[allow(dead_code)] imp::watch::AppWatch);

impl AppWatch {
    pub fn start(events: async_channel::Sender<AppEvent>) -> Self {
        Self(imp::watch::AppWatch::start(events))
    }
}

pub mod files {
    use super::*;
    /// Short names of all running processes (for CLI triggers like `cargo`).
    pub fn process_names() -> Vec<String> {
        imp::watch::process_names()
    }
    /// Native open panel; the chosen path (or `None`) arrives on the receiver.
    pub fn choose_path(
        prompt: &str,
        directory: Option<&std::path::Path>,
        files: bool,
        folders: bool,
    ) -> async_channel::Receiver<Option<PathBuf>> {
        imp::watch::choose_path(prompt, directory, files, folders)
    }
    pub fn bundle_id_at(path: &std::path::Path) -> Option<String> {
        imp::watch::bundle_id_at(path)
    }
    /// Display name of an installed app from its bundle id.
    pub fn app_name(bundle_id: &str) -> Option<String> {
        imp::watch::app_name(bundle_id)
    }
}

/// Tint the menu-bar icon while a session is active.
pub fn set_status_item_active(active: bool) {
    imp::set_status_item_active(active)
}
// ---------------------------------------------------------------- clipboard (ADR-0018)

/// Clipboard-history primitives: pasteboard snapshots and writes, privacy state, image
/// re-encoding, poll-scheduling probes, randomness and the history key in the OS
/// secret store.
pub mod clipboard {
    use super::*;

    /// Image bytes as found on the pasteboard.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ImageData {
        pub bytes: Vec<u8>,
        /// `false` means another format (TIFF): call [`to_png`] before storing.
        pub png: bool,
    }

    /// What the pasteboard holds after a change.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Snapshot {
        pub change_count: isize,
        /// Transient, auto-generated or written by Kestrel itself: never record.
        pub skip: bool,
        /// Marked concealed (passwords): RAM only, never persisted.
        pub concealed: bool,
        /// `org.nspasteboard.source`, when the writer declared itself.
        pub source_bundle_id: Option<String>,
        pub text: Option<String>,
        pub rtf: Option<Vec<u8>>,
        pub html: Option<Vec<u8>>,
        pub files: Vec<PathBuf>,
        pub image: Option<ImageData>,
    }

    /// What to put on the pasteboard. Always marked as Kestrel's own (transient) write.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Payload<'a> {
        pub text: Option<&'a str>,
        pub rtf: Option<&'a [u8]>,
        pub html: Option<&'a [u8]>,
        pub png: Option<&'a [u8]>,
        pub files: &'a [PathBuf],
        pub concealed: bool,
    }

    /// Pasteboard privacy setting for Kestrel (macOS 15.4+ `NSPasteboard.accessBehavior`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Access {
        /// Never prompted yet; the first background read may show a system alert.
        Default,
        /// The system asks on reads.
        Ask,
        AlwaysAllow,
        /// Reads return nothing: recording is impossible.
        AlwaysDeny,
        /// The OS has no such setting (older macOS, other platforms).
        Unsupported,
    }

    pub fn change_count() -> isize {
        imp::clipboard::change_count()
    }
    /// Read the current contents. Representations larger than `max_bytes` are skipped.
    pub fn read(max_bytes: usize) -> Snapshot {
        imp::clipboard::read(max_bytes)
    }
    /// Replace the pasteboard contents; returns the new change count.
    pub fn write(payload: &Payload) -> isize {
        imp::clipboard::write(payload)
    }
    pub fn access() -> Access {
        imp::clipboard::access()
    }
    pub fn open_privacy_settings() {
        imp::clipboard::open_privacy_settings()
    }
    /// Re-encode an image (e.g. TIFF) as PNG. Safe to call off the main thread.
    pub fn to_png(image: &[u8]) -> Option<Vec<u8>> {
        imp::clipboard::to_png(image)
    }
    /// Seconds since the last keyboard/mouse input anywhere in the session.
    pub fn input_idle_seconds() -> f64 {
        imp::clipboard::input_idle_seconds()
    }
    pub fn screen_locked() -> bool {
        imp::clipboard::screen_locked()
    }
    /// Cryptographically secure random bytes.
    pub fn random_bytes(buf: &mut [u8]) {
        imp::clipboard::random_bytes(buf)
    }
    /// Get (or create) a 32-byte secret in the OS keychain. May block on a system prompt:
    /// call off the main thread.
    pub fn keychain_key(service: &str, account: &str) -> Result<[u8; 32], PlatformError> {
        imp::clipboard::keychain_key(service, account)
    }
    pub fn keychain_delete(service: &str, account: &str) {
        imp::clipboard::keychain_delete(service, account)
    }
}
