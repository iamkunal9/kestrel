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

// ---------------------------------------------------------------- build flavour (ADR-0071)

/// Official vs dev build, fixed at compile time. Only `KESTREL_FLAVOR=release` (set by
/// scripts/release.sh and the release workflow) makes an official build; everything else
/// (`cargo run`, scripts/bundle.sh) is "Kestrel Dev" with its own bundle id, data, logs,
/// Keychain items and no auto-update, so it can run next to the installed app.
pub mod flavor {
    pub const IS_DEV: bool = !is_release(option_env!("KESTREL_FLAVOR"));

    /// `== Some("release")`, usable in a const (str comparison is not const yet).
    const fn is_release(v: Option<&str>) -> bool {
        let Some(v) = v else { return false };
        let (a, b) = (v.as_bytes(), b"release");
        if a.len() != b.len() {
            return false;
        }
        let mut i = 0;
        while i < a.len() {
            if a[i] != b[i] {
                return false;
            }
            i += 1;
        }
        true
    }
    /// Shown in the menu bar, popover and menus.
    pub const APP_NAME: &str = if IS_DEV { "Kestrel Dev" } else { "Kestrel" };
    pub const BUNDLE_ID: &str = if IS_DEV {
        "dev.kestrel.Kestrel.dev"
    } else {
        "dev.kestrel.Kestrel"
    };
    /// Folder name under Application Support, Logs and Caches.
    pub const DIR_NAME: &str = APP_NAME;

    #[cfg(test)]
    mod tests {
        #[test]
        fn only_release_is_official() {
            assert!(super::is_release(Some("release")));
            for v in [
                None,
                Some(""),
                Some("dev"),
                Some("Release"),
                Some("releases"),
            ] {
                assert!(!super::is_release(v), "{v:?}");
            }
        }
    }
}

// ---------------------------------------------------------------- paths

/// Per-user data directory (`~/Library/Application Support/Kestrel` on macOS; `Kestrel Dev`
/// for dev builds, ADR-0071).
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
    /// Keep only the display awake (paired with a `SystemOnly` hold; ADR-0067).
    DisplayOnly,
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
    /// Right-click or Control-click: show the context menu instead of the popover.
    pub secondary: bool,
}

/// One row of the status item's context menu.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Item {
        /// Returned on the picks channel when chosen.
        tag: u32,
        title: String,
        /// Key equivalent shown on the right (with ⌘), e.g. "q" or ",".
        key: Option<&'static str>,
        checked: bool,
        enabled: bool,
    },
    Separator,
}

pub struct StatusItemConfig {
    pub tooltip: &'static str,
    /// Monochrome SVG used as a template image (adapts to light/dark menu bars).
    pub icon_svg: &'static [u8],
    /// Template variant shown while something is active (e.g. Keep Awake). macOS menu-bar
    /// extras signal state with a different template glyph, never a tint (a tinted
    /// template renders black on a dark menu bar).
    pub active_icon_svg: &'static [u8],
}

/// The menu-bar icon. Lives until dropped.
pub struct StatusItem(#[allow(dead_code)] imp::StatusItem);

impl StatusItem {
    /// Must be called on the main thread.
    pub fn install(
        config: StatusItemConfig,
        clicks: async_channel::Sender<StatusClick>,
        menu_picks: async_channel::Sender<u32>,
    ) -> Self {
        Self(imp::StatusItem::install(config, clicks, menu_picks))
    }

    /// Show a native menu under the icon; the chosen entry's tag arrives on `menu_picks`.
    pub fn show_menu(&self, entries: &[MenuEntry]) {
        self.0.show_menu(entries)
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

/// The display under the mouse pointer (the one the user is working on), for surfaces
/// that open centred on "the active screen". `None` when unknown.
pub fn active_display() -> Option<u32> {
    imp::active_display()
}

// ---------------------------------------------------------------- keyboard shortcuts

/// System keyboard shortcuts that can collide with Kestrel's.
pub mod keyboard {
    /// Whether macOS's "Show Spotlight search" shortcut (⌘Space by default) is turned
    /// on in System Settings › Keyboard › Keyboard Shortcuts › Spotlight. Re-read on
    /// every call (cheap preferences read), so it reflects changes made meanwhile.
    pub fn spotlight_shortcut_enabled() -> bool {
        super::imp::keyboard::spotlight_shortcut_enabled()
    }

    /// Open System Settings › Keyboard (its Keyboard Shortcuts… button lists Spotlight).
    pub fn open_shortcut_settings() -> bool {
        super::imp::keyboard::open_shortcut_settings()
    }
}

// ---------------------------------------------------------------- process priority

/// Scheduling for short-lived helper processes.
pub mod process {
    /// Put the calling process in the background band: lowest CPU priority and
    /// throttled disk I/O (`PRIO_DARWIN_BG` on macOS, `nice 19` elsewhere). For helper
    /// processes doing bulk work, e.g. the launcher index crawl.
    pub fn enter_background() -> bool {
        super::imp::process::enter_background()
    }

    /// Highest resident memory of the calling process so far, in bytes.
    pub fn peak_resident_bytes() -> u64 {
        let mut r = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: getrusage fills the struct we pass; zeroed is a valid rusage.
        let ok = unsafe { libc::getrusage(libc::RUSAGE_SELF, r.as_mut_ptr()) } == 0;
        if !ok {
            return 0;
        }
        // SAFETY: initialised by the successful call above.
        let max = unsafe { r.assume_init() }.ru_maxrss.max(0) as u64;
        // Bytes on macOS, kilobytes on Linux.
        if cfg!(target_os = "macos") {
            max
        } else {
            max * 1024
        }
    }

    /// Ask a helper process we started to stop (SIGTERM).
    pub fn terminate(pid: u32) {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return;
        };
        // SAFETY: plain syscall; a stale pid at worst signals nothing (ESRCH).
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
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

// ---------------------------------------------------------------- single instance (review H4)

pub mod instance {
    use super::*;
    /// Holds the process-wide lock; drop releases it.
    pub struct Lock(#[allow(dead_code)] imp::instance::InstanceLock);
    /// Keeps the "show yourself" observer alive.
    pub struct Observer(#[allow(dead_code)] imp::instance::ActivationObserver);

    /// Why the lock was not taken.
    #[derive(Debug)]
    pub enum LockError {
        /// Another Kestrel holds it: ask that one to show itself and exit.
        AlreadyRunning,
        /// The lock file could not be created or locked (full disk, unwritable data
        /// folder, …). Not proof of a second instance: carry on without the lock.
        Unavailable(PlatformError),
    }

    impl std::fmt::Display for LockError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                LockError::AlreadyRunning => f.write_str("another Kestrel is already running"),
                LockError::Unavailable(e) => write!(f, "instance lock unavailable: {e}"),
            }
        }
    }

    /// Only `flock`'s "would block" means another instance; any other error is reported
    /// as [`LockError::Unavailable`] (review H1).
    pub fn classify(err: std::io::Error) -> LockError {
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            LockError::AlreadyRunning
        } else {
            LockError::Unavailable(PlatformError(err.to_string()))
        }
    }

    pub fn acquire() -> Result<Lock, LockError> {
        imp::instance::acquire(&data_dir().join("kestrel.lock"))
            .map(Lock)
            .map_err(classify)
    }
    /// Ask the running instance to show its popover.
    pub fn notify_running() {
        imp::instance::notify_running()
    }
    /// `()` arrives whenever a second launch asks this instance to show itself.
    pub fn observe(events: async_channel::Sender<()>) -> Observer {
        Observer(imp::instance::observe(events))
    }

    #[cfg(all(test, target_os = "macos"))]
    mod tests {
        use super::*;

        #[test]
        fn only_contention_means_already_running() {
            let dir = std::env::temp_dir().join(format!("kestrel-lock-{}", std::process::id()));
            let path = dir.join("kestrel.lock");
            let held = imp::instance::acquire(&path).expect("first lock");
            let second = imp::instance::acquire(&path).map(|_| ()).map_err(classify);
            assert!(
                matches!(second, Err(LockError::AlreadyRunning)),
                "{second:?}"
            );
            drop(held);
            assert!(imp::instance::acquire(&path).is_ok(), "released on drop");
            // A data folder that cannot be created is not "another instance".
            let blocked = std::path::Path::new("/dev/null/kestrel/kestrel.lock");
            let err = imp::instance::acquire(blocked)
                .map(|_| ())
                .map_err(classify);
            assert!(matches!(err, Err(LockError::Unavailable(_))), "{err:?}");
            std::fs::remove_dir_all(dir).unwrap();
        }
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

/// Watches the fn/Globe key while alive, on its own thread (ADR-0041). Needs Input
/// Monitoring (listen-only tap) or, as a fallback, Accessibility (pass-through active tap).
/// If the grant the tap runs on is revoked, the tap shuts itself down and the event
/// channel closes; the owner should then drop the monitor (ADR-0058).
pub struct FnKeyMonitor(imp::fn_tap::FnTap);

impl FnKeyMonitor {
    pub fn start(events: async_channel::Sender<FnKeyEvent>) -> Result<Self, PlatformError> {
        imp::fn_tap::FnTap::start(events).map(Self)
    }
    /// True when running as the preferred listen-only tap.
    pub fn listen_only(&self) -> bool {
        self.0.listen_only()
    }
}

/// Whether fn/Globe is held right now (no permission needed). Lets callers recover from
/// a release the tap never saw (tap disabled, Secure Event Input).
pub fn fn_key_held() -> bool {
    imp::fn_tap::fn_held()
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
    /// Synthesize ⌘V into the frontmost app (needs Accessibility). The V key code follows
    /// the current keyboard layout. Main thread only.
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
    /// Listen-only event taps (hold-fn; ADR-0041).
    InputMonitoring,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Permission::Accessibility => "Accessibility",
            Permission::ScreenRecording => "Screen Recording",
            Permission::Microphone => "Microphone",
            Permission::InputMonitoring => "Input Monitoring",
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

// ---------------------------------------------------------------- glass panels (ADR-0076)

/// What sits behind a panel's own tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelBacking {
    /// Liquid Glass (macOS 26 and later).
    Glass,
    /// Behind-window blur (macOS 14 and 15).
    Blur,
    /// Nothing: the panel must paint itself opaque.
    Solid,
}

/// Put glass with `radius` corners under a transparent window's content. `ns_view` as in
/// `configure_overlay`. Call once, on the main thread, right after the window is created.
pub fn attach_glass(ns_view: *mut std::ffi::c_void, radius: f32, dark: bool) -> PanelBacking {
    imp::glass::attach(ns_view, radius, dark)
}

/// Whether panels should be solid: Reduce Transparency or Increase Contrast is on.
pub fn reduce_transparency() -> bool {
    imp::glass::reduce_transparency()
}

pub fn reduce_motion() -> bool {
    imp::glass::reduce_motion()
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

    // HTTP and hashing live in `net` (also used by the updater); re-exported for voice.
    pub use crate::net::{HttpRequest, HttpResponse, http_send, http_stream, sha256, sha256_file};

    /// `KESTREL_NO_KEYCHAIN` (isolated test runs) keeps every voice secret call away from
    /// the real Keychain: reads find nothing, writes and deletes fail.
    fn keychain_disabled() -> bool {
        std::env::var_os("KESTREL_NO_KEYCHAIN").is_some()
    }

    /// Secret from the user's keychain (generic password `service`/`account`).
    pub fn secret_get(service: &str, account: &str) -> Option<String> {
        if keychain_disabled() {
            return None;
        }
        imp::voice::secret_get(service, account)
    }
    pub fn secret_set(service: &str, account: &str, value: &str) -> Result<(), PlatformError> {
        if keychain_disabled() {
            return Err(PlatformError("KESTREL_NO_KEYCHAIN is set".into()));
        }
        imp::voice::secret_set(service, account, value)
    }
    pub fn secret_delete(service: &str, account: &str) -> Result<(), PlatformError> {
        if keychain_disabled() {
            return Err(PlatformError("KESTREL_NO_KEYCHAIN is set".into()));
        }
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

    /// Make a click-through overlay window (`configure_overlay` with `OverlayLevel::Hud`)
    /// accept clicks, for a HUD that shows an action. `ns_view` as in `configure_overlay`.
    pub fn set_overlay_clickable(ns_view: *mut std::ffi::c_void, clickable: bool) {
        imp::voice::set_overlay_clickable(ns_view, clickable)
    }

    /// Display (id as in `DisplayGeometry::id`) holding the frontmost app's window.
    pub fn focused_display() -> Option<u32> {
        imp::voice::focused_display()
    }
}

/// HTTPS with the system stack and SHA-256 (ADR-0021, ADR-0064). Call the blocking
/// functions from a background thread.
pub mod net {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    pub struct HttpRequest {
        pub method: &'static str,
        pub url: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        pub timeout: Duration,
        /// Follow 3xx redirects. Off for requests carrying a secret (cloud dictation's
        /// API key): a redirect would re-send it to another host, and a 3xx then comes
        /// back as the response instead (ADR-0059, ADR-0070). GitHub release downloads
        /// need it on.
        pub follow_redirects: bool,
    }

    pub struct HttpResponse {
        pub status: u16,
        pub body: Vec<u8>,
    }

    /// Blocking HTTP(S) request. `progress` receives bytes received so far; setting
    /// `cancel` aborts.
    pub fn http_send(
        req: &HttpRequest,
        progress: Option<&AtomicU64>,
        cancel: Option<&AtomicBool>,
    ) -> Result<HttpResponse, PlatformError> {
        imp::http::send(req, progress, cancel)
    }

    /// Streaming HTTP(S) request for large downloads (ADR-0042): `on_data(status, bytes)`
    /// gets the body piece by piece as it arrives; return false to stop early. There is no
    /// total deadline, only `idle` (no bytes for that long fails). Returns the status.
    pub fn http_stream(
        req: &HttpRequest,
        idle: Duration,
        cancel: Option<&AtomicBool>,
        on_data: &mut dyn FnMut(u16, &[u8]) -> bool,
    ) -> Result<u16, PlatformError> {
        imp::http::stream(req, idle, cancel, on_data)
    }

    pub fn sha256(data: &[u8]) -> [u8; 32] {
        imp::sha256::sha256(data)
    }

    pub fn sha256_file(path: &std::path::Path) -> Result<[u8; 32], PlatformError> {
        imp::sha256::sha256_file(path)
    }
}

/// Self-update primitives (ADR-0064): manifest signature check, code-signature check of a
/// downloaded bundle against the running app, atomic swap and relaunch.
pub mod update {
    use super::*;
    use std::path::Path;

    /// True if `sig_der` (ASN.1 DER ECDSA, as written by `openssl dgst -sha256 -sign`) is a
    /// valid P-256 signature of `message` under `public_key` (65-byte uncompressed point).
    pub fn verify_signature(public_key: &[u8], message: &[u8], sig_der: &[u8]) -> bool {
        imp::update::verify_signature(public_key, message, sig_der)
    }

    /// The `.app` this process runs from, if any (`None` for a bare binary).
    pub fn running_bundle() -> Option<PathBuf> {
        imp::update::running_bundle()
    }

    /// Strictly validates the signature of the bundle at `app` (all nested code, no
    /// unsigned resources) and requires it to satisfy the running app's designated
    /// requirement: same identifier, same signing certificate (or Team ID).
    pub fn check_same_signer(app: &Path) -> Result<(), PlatformError> {
        imp::update::check_same_signer(app)
    }

    /// As `check_same_signer`, against an explicit requirement (tests, diagnostics).
    pub fn check_requirement(app: &Path, requirement: &str) -> Result<(), PlatformError> {
        imp::update::check_requirement(app, requirement)
    }

    /// Atomically exchanges two paths on the same volume (`renamex_np` RENAME_SWAP).
    pub fn swap(a: &Path, b: &Path) -> Result<(), PlatformError> {
        imp::update::swap(a, b)
    }

    /// True if this process may create entries in `dir`.
    pub fn writable(dir: &Path) -> bool {
        imp::update::writable(dir)
    }

    /// Opens `app` once this process has exited (a detached `/bin/sh` waits for our pid).
    pub fn relaunch_after_exit(app: &Path) -> Result<(), PlatformError> {
        imp::update::relaunch_after_exit(app)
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

/// Keeping a MacBook awake with the lid closed (ADR-0066): `pmset -a disablesleep`
/// through a sudoers rule installed once with an admin prompt. Every function blocks;
/// call from a background thread.
/// File-system access for the launcher's own file index (ADR-0072). Spotlight is not
/// used: the user keeps it disabled. All functions block; call them off the main thread.
pub mod fsindex {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    /// Sentinel parent of a walk root.
    pub const NO_PARENT: u32 = u32::MAX;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum EntryKind {
        File,
        Dir,
        /// A package directory (`.app`, `.framework`, `.photoslibrary`, …) indexed as a
        /// single item and never descended into.
        Bundle,
        Symlink,
    }

    /// One entry from a crawl. Entries reference their parent by index into the same
    /// `Vec`; roots have `parent == NO_PARENT` and their full path as `name`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct WalkEntry {
        pub parent: u32,
        pub name: String,
        pub kind: EntryKind,
        /// Modification time, seconds since the Unix epoch (saturating).
        pub mtime: u32,
    }

    /// What to do with a directory the walker reached.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Visit {
        /// Index it and its children.
        Descend,
        /// Index it but not its children (bundles, depth limit).
        Leaf,
        /// Neither (node_modules, .git, caches, user exclusions).
        Skip,
    }

    /// `decide(dir_name, full_path, depth)` is asked for every directory (and bundle)
    /// below a root; files are always indexed.
    pub type Decide = dyn Fn(&str, &Path, u32) -> Visit + Sync;

    pub struct Walk {
        pub entries: Vec<WalkEntry>,
        /// Directories that could not be read (permission, vanished).
        pub errors: u32,
    }

    /// Crawl `roots` with `threads` workers (`getattrlistbulk` on macOS). Stops early,
    /// returning what it has, when `cancel` is set.
    pub fn walk(roots: &[PathBuf], threads: usize, decide: &Decide, cancel: &AtomicBool) -> Walk {
        imp::fsindex::walk(roots, threads, decide, cancel)
    }

    /// One directory's direct children: `(name, kind, mtime)`. Used to apply a change
    /// event by diffing the directory against the index.
    pub fn list_dir(dir: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>> {
        imp::fsindex::list_dir(dir)
    }

    /// A change reported by the file-system event stream.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum FsEvent {
        /// Something changed directly inside `dir`: re-list it. With `subtree`, rescan
        /// everything below it too (`MustScanSubDirs`).
        Changed { dir: PathBuf, subtree: bool },
        /// Events were dropped, IDs wrapped or a root moved: rebuild the whole index.
        RescanAll,
        /// Replay of history since the requested event ID finished.
        HistoryDone,
    }

    /// File-system event stream (FSEvents) over `paths`, delivering on its own queue.
    /// `since`: replay history from this event ID (`None` = now). Stops on drop.
    pub struct FsWatch(#[allow(dead_code)] imp::fsindex::FsWatch);

    impl FsWatch {
        pub fn start(
            paths: &[PathBuf],
            since: Option<u64>,
            latency: Duration,
            events: async_channel::Sender<FsEvent>,
        ) -> Result<Self, PlatformError> {
            imp::fsindex::FsWatch::start(paths, &[], since, latency, events).map(Self)
        }
        /// Like [`FsWatch::start`], but events at or below `exclude` (at most 8 paths,
        /// extra ones are ignored) are filtered out by the OS before they reach us, e.g.
        /// `~/Library`, whose caches change constantly.
        pub fn start_excluding(
            paths: &[PathBuf],
            exclude: &[PathBuf],
            since: Option<u64>,
            latency: Duration,
            events: async_channel::Sender<FsEvent>,
        ) -> Result<Self, PlatformError> {
            imp::fsindex::FsWatch::start(paths, exclude, since, latency, events).map(Self)
        }
        /// Deliver pending events now (call when the launcher opens).
        pub fn flush(&self) {
            self.0.flush()
        }
        /// Last event ID delivered so far; persist it to resume after a restart.
        pub fn last_event_id(&self) -> u64 {
            self.0.last_event_id()
        }
    }

    /// The newest event ID system-wide; with `history_uuid` decides replay vs recrawl.
    pub fn current_event_id() -> u64 {
        imp::fsindex::current_event_id()
    }

    /// Identifies the volume's FSEvents history; a different value means saved event
    /// IDs are meaningless (history was discarded).
    pub fn history_uuid(path: &Path) -> Option<String> {
        imp::fsindex::history_uuid(path)
    }

    /// An installed application.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct AppInfo {
        /// Display name ("Visual Studio Code").
        pub name: String,
        pub bundle_id: Option<String>,
        pub path: PathBuf,
    }

    /// Apps in /Applications, /System/Applications, ~/Applications and CoreServices
    /// (with their Utilities / one level of subfolders).
    pub fn list_apps() -> Vec<AppInfo> {
        imp::fsindex::list_apps()
    }

    /// Open a file, folder or app with its default handler.
    pub fn open(path: &Path) -> Result<(), PlatformError> {
        imp::fsindex::open(path)
    }

    /// Show the item selected in a Finder window.
    pub fn reveal(path: &Path) {
        imp::fsindex::reveal(path)
    }

    /// The Finder icon of `path` as PNG bytes, `px` square (≤ 256). Cheap to call for a
    /// few dozen visible rows; cache by path.
    pub fn icon_png(path: &Path, px: u32) -> Option<Vec<u8>> {
        imp::fsindex::icon_png(path, px)
    }
}

/// Dim the built-in screen and turn the keyboard light off while the display stays awake
/// (ADR-0078).
pub mod dim {
    use super::*;

    /// Dimmed while alive; dropping it restores the earlier brightness.
    pub struct Dimmed(imp::dim::Dimmed);

    impl Dimmed {
        /// `level` is 0.0 (backlight off) to 1.0; never brightens the screen.
        pub fn start(level: f32) -> Result<Self, PlatformError> {
            imp::dim::Dimmed::start(level).map(Self)
        }
        pub fn set_level(&mut self, level: f32) {
            self.0.set_level(level)
        }
        /// Someone turned the brightness up while it was dimmed.
        pub fn brightened(&self) -> bool {
            self.0.brightened()
        }
    }

    /// Sends `()` for real keyboard, mouse and trackpad input, not for simulated input.
    /// Main thread only; stops when dropped.
    pub struct RealInputWatch(#[allow(dead_code)] imp::dim::RealInputWatch);

    impl RealInputWatch {
        pub fn start(events: async_channel::Sender<()>) -> Self {
            Self(imp::dim::RealInputWatch::start(events))
        }
    }

    /// Whether this Mac has a built-in screen we can dim.
    pub fn supported() -> bool {
        imp::dim::supported()
    }
    /// Seconds since any input, simulated input included.
    pub fn seconds_since_any_input() -> f64 {
        imp::dim::seconds_since_any_input()
    }
    /// Whether [`RealInputWatch`] sees key presses right now.
    pub fn sees_keys() -> bool {
        imp::dim::sees_keys()
    }
    /// Whether simulated input can be told from real input (Accessibility granted).
    pub fn can_tell_agents_apart() -> bool {
        imp::dim::can_tell_agents_apart()
    }
    /// Another app keeps the screen on (video, call). Blocks for a process spawn.
    pub fn screen_wanted_by_other_app() -> bool {
        imp::dim::screen_wanted_by_other_app()
    }
    /// Restore brightness left dimmed by a Kestrel that died; true if there was any.
    pub fn restore_leftover() -> bool {
        imp::dim::restore_leftover()
    }
    /// Runs the crash helper when launched as one; returns its exit code.
    pub fn helper_main_if_requested() -> Option<i32> {
        imp::dim::helper_main_if_requested()
    }
}

pub mod lid {
    use super::*;
    use std::path::Path;

    pub fn helper_installed() -> bool {
        imp::lid::helper_installed()
    }
    /// Shows the macOS admin password dialog.
    pub fn install_helper() -> Result<(), PlatformError> {
        imp::lid::install_helper()
    }
    /// Shows the macOS admin password dialog; also resets `disablesleep 0`.
    pub fn uninstall_helper() -> Result<(), PlatformError> {
        imp::lid::uninstall_helper()
    }
    pub fn set_sleep_disabled(on: bool) -> Result<(), PlatformError> {
        imp::lid::set_sleep_disabled(on)
    }
    pub fn sleep_disabled() -> bool {
        imp::lid::sleep_disabled()
    }
    pub fn lease_path() -> PathBuf {
        imp::lid::lease_path()
    }
    /// What to write into the lease: this process's pid and start time (ADR-0070).
    pub fn lease_text() -> String {
        imp::lid::lease_text()
    }
    /// The lease's pid if that exact process is still running (pid reuse counts as dead).
    pub fn lease_owner(text: &str) -> Option<u32> {
        imp::lid::lease_owner(text)
    }
    /// Resets `disablesleep 0` after this process exits unless a newer Kestrel holds the
    /// lease. Returns the watchdog's pid.
    pub fn spawn_watchdog(lease: &Path) -> Result<u32, PlatformError> {
        imp::lid::spawn_watchdog(lease)
    }
    /// Whether the built-in lid is closed right now (false without one).
    pub fn lid_closed() -> bool {
        imp::lid::lid_closed()
    }
    /// Whether a display other than the built-in one is on.
    pub fn external_display_active() -> bool {
        imp::lid::external_display_active()
    }
    /// Turn the displays off now. Blocks for one process spawn.
    pub fn sleep_displays_now() -> Result<(), PlatformError> {
        imp::lid::sleep_displays_now()
    }
    /// Sends `true` when the lid closes and `false` when it opens; stops on drop.
    /// Create it on the main thread.
    pub struct LidWatch(#[allow(dead_code)] imp::lid::LidWatch);
    impl LidWatch {
        pub fn start(events: async_channel::Sender<bool>) -> Result<Self, PlatformError> {
            imp::lid::LidWatch::start(events).map(Self)
        }
    }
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

/// The Mac's own "turn display off when idle" delays, in minutes (0 = never). `None` for
/// a power source this Mac does not have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplaySleep {
    pub on_battery: Option<u32>,
    pub on_power: Option<u32>,
}

/// Reads the display-sleep delays; spawns a process, so call it off the main thread.
pub fn display_sleep() -> Option<DisplaySleep> {
    imp::display_sleep()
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

/// Sends `()` each time the Mac wakes from sleep, while alive (no polling).
pub struct WakeWatch(#[allow(dead_code)] imp::watch::WakeWatch);

impl WakeWatch {
    pub fn start(events: async_channel::Sender<()>) -> Self {
        Self(imp::watch::WakeWatch::start(events))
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
/// The user's system accent colour as 0xRRGGBB, if the OS has one.
pub fn system_accent() -> Option<u32> {
    imp::system_accent()
}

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
        /// Plain text was present but larger than the text limit (its byte length); no
        /// text, RTF or HTML was read.
        pub text_skipped: Option<usize>,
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
    /// Read the current contents. Images larger than `max_bytes` and text / RTF / HTML
    /// larger than `max_text` are skipped; text length is checked before it is converted.
    pub fn read(max_bytes: usize, max_text: usize) -> Snapshot {
        imp::clipboard::read(max_bytes, max_text)
    }
    /// The pasteboard's text if it holds nothing but plain text (no rich text, images,
    /// files or concealed content) of at most `max_text` bytes. Reads no other data.
    pub fn plain_text(max_text: usize) -> Option<String> {
        imp::clipboard::plain_text(max_text)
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
    /// Decode an encoded image downscaled so its longer side is at most `max_px`, as
    /// premultiplied BGRA `(width, height, pixels)`. Safe to call off the main thread.
    pub fn thumbnail(image: &[u8], max_px: u32) -> Option<(u32, u32, Vec<u8>)> {
        imp::clipboard::thumbnail(image, max_px)
    }
    /// Seconds since the last keyboard/mouse input anywhere in the session.
    pub fn input_idle_seconds() -> f64 {
        imp::clipboard::input_idle_seconds()
    }
    /// One-off probe (a WindowServer round trip): use [`SessionWatch`] to follow changes.
    pub fn screen_locked() -> bool {
        imp::clipboard::screen_locked()
    }
    /// Cryptographically secure random bytes.
    pub fn random_bytes(buf: &mut [u8]) {
        imp::clipboard::random_bytes(buf)
    }
    /// HMAC-SHA-256 of `data` under `key` (OS crypto library; ADR-0056).
    pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
        imp::clipboard::hmac_sha256(key, data)
    }
    /// Why the keychain key is unavailable.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct KeychainError {
        pub message: String,
        /// The keychain was locked or the prompt dismissed: trying again later may work.
        pub retryable: bool,
    }

    impl std::fmt::Display for KeychainError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.message)
        }
    }

    /// Get (or create) a 32-byte secret in the OS keychain. May block on a system prompt:
    /// call off the main thread.
    pub fn keychain_key(service: &str, account: &str) -> Result<[u8; 32], KeychainError> {
        imp::clipboard::keychain_key(service, account)
    }

    /// Session changes a pasteboard poller cares about (ADR-0057).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SessionEvent {
        /// Screen locked or the session switched away (fast user switching).
        Locked,
        /// Screen unlocked or the session became active again.
        Unlocked,
        /// The Mac or its displays woke.
        Woke,
        /// Another app became frontmost (a copy there is likely complete).
        AppActivated,
    }

    /// Sends a [`SessionEvent`] on lock / unlock, session switches, wake and app
    /// activation, so pollers can stop while locked and check right after an app switch.
    /// Observers are removed on drop.
    pub struct SessionWatch(#[allow(dead_code)] imp::clipboard::SessionWatch);

    impl SessionWatch {
        pub fn start(events: async_channel::Sender<SessionEvent>) -> Self {
            Self(imp::clipboard::SessionWatch::start(events))
        }
    }
    pub fn keychain_delete(service: &str, account: &str) {
        imp::clipboard::keychain_delete(service, account)
    }
}

// ---------------------------------------------------------------- capture
// Screenshots, image encode/decode, pasteboard images and Vision OCR (ADR-0019,
// ADR-0020, ADR-0028). Compiled only with the `capture` cargo feature.

#[cfg(all(feature = "capture", not(target_os = "macos")))]
mod fallback_capture;

#[cfg(feature = "capture")]
pub mod capture {
    use super::PlatformError;
    use std::path::Path;

    #[cfg(not(target_os = "macos"))]
    use crate::fallback_capture as cap;
    #[cfg(target_os = "macos")]
    use crate::macos::capture as cap;

    /// A screenshot (or any image) as premultiplied BGRA, sRGB, top-left origin, rows
    /// tightly packed (`width * 4` bytes). BGRA is what GPUI's `RenderImage` expects.
    #[derive(Clone, PartialEq)]
    pub struct CapturedImage {
        pub width: u32,
        pub height: u32,
        /// Pixels per point of the display it came from (2.0 on Retina).
        pub scale: f32,
        pub bgra: Vec<u8>,
    }

    impl std::fmt::Debug for CapturedImage {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "CapturedImage({}×{} @{}x)",
                self.width, self.height, self.scale
            )
        }
    }

    /// Integer pixel rectangle, top-left origin.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PixelRect {
        pub x: u32,
        pub y: u32,
        pub w: u32,
        pub h: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ImageFormat {
        Png,
        Jpeg,
    }

    impl ImageFormat {
        pub fn extension(self) -> &'static str {
            match self {
                ImageFormat::Png => "png",
                ImageFormat::Jpeg => "jpg",
            }
        }
    }

    impl CapturedImage {
        pub fn new(width: u32, height: u32, scale: f32, bgra: Vec<u8>) -> Self {
            debug_assert_eq!(bgra.len(), width as usize * height as usize * 4);
            Self {
                width,
                height,
                scale,
                bgra,
            }
        }

        /// Copy of `rect` (clamped to the image); `None` if empty.
        pub fn crop(&self, rect: PixelRect) -> Option<CapturedImage> {
            let x0 = rect.x.min(self.width);
            let y0 = rect.y.min(self.height);
            let x1 = rect.x.saturating_add(rect.w).min(self.width);
            let y1 = rect.y.saturating_add(rect.h).min(self.height);
            if x1 <= x0 || y1 <= y0 {
                return None;
            }
            let (w, h) = (x1 - x0, y1 - y0);
            let stride = self.width as usize * 4;
            let mut out = Vec::with_capacity(w as usize * h as usize * 4);
            for y in y0..y1 {
                let start = y as usize * stride + x0 as usize * 4;
                out.extend_from_slice(&self.bgra[start..start + w as usize * 4]);
            }
            Some(CapturedImage::new(w, h, self.scale, out))
        }

        /// Encode as PNG/JPEG (ImageIO on macOS), with DPI set from `scale`.
        pub fn encode(&self, format: ImageFormat) -> Result<Vec<u8>, PlatformError> {
            cap::encode(self, format)
        }

        /// Encode and write atomically; returns the byte size written.
        pub fn save(&self, path: &Path, format: ImageFormat) -> Result<u64, PlatformError> {
            let bytes = self.encode(format)?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| PlatformError(e.to_string()))?;
            }
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, &bytes)
                .and_then(|_| std::fs::rename(&tmp, path))
                .map_err(|e| PlatformError(format!("{}: {e}", path.display())))?;
            Ok(bytes.len() as u64)
        }

        /// Decode PNG/JPEG/... bytes. `scale` is not stored in the file; pass it in.
        pub fn decode(bytes: &[u8], scale: f32) -> Result<CapturedImage, PlatformError> {
            cap::decode(bytes, scale)
        }

        pub fn load(path: &Path, scale: f32) -> Result<CapturedImage, PlatformError> {
            let bytes = std::fs::read(path).map_err(|e| PlatformError(e.to_string()))?;
            Self::decode(&bytes, scale)
        }

        /// Resampled copy (high-quality interpolation), e.g. 2x → 1x export.
        pub fn resized(&self, width: u32, height: u32) -> Result<CapturedImage, PlatformError> {
            cap::resized(self, width, height)
        }

        /// Stroke/fill vector shapes onto the image in pixel coordinates (export of
        /// annotations). Antialiased.
        pub fn draw(&mut self, shapes: &[Shape]) -> Result<(), PlatformError> {
            cap::draw(self, shapes)
        }
    }

    /// Straight (non-premultiplied) RGBA, 0..=1.
    pub type Rgba = [f32; 4];

    /// A vector shape drawn by [`CapturedImage::draw`]. Coordinates are image pixels.
    #[derive(Clone, Debug, PartialEq)]
    pub enum Shape {
        Line {
            from: (f32, f32),
            to: (f32, f32),
            width: f32,
            color: Rgba,
        },
        StrokeRect {
            rect: (f32, f32, f32, f32),
            width: f32,
            color: Rgba,
        },
        FillPolygon {
            points: Vec<(f32, f32)>,
            color: Rgba,
        },
    }

    /// Capture one whole display (`display_id` as in [`crate::displays`]) at native
    /// resolution, excluding Kestrel's own windows. `done` runs on a background thread.
    pub fn capture_display(
        display_id: u32,
        done: impl FnOnce(Result<CapturedImage, PlatformError>) + Send + 'static,
    ) {
        cap::capture_display(display_id, Box::new(done))
    }

    /// Display under the mouse pointer.
    pub fn display_under_cursor() -> Option<u32> {
        cap::display_under_cursor()
    }

    /// SIGKILL a helper process: with `group`, the whole process group it leads (a
    /// child spawned with `process_group(0)`), so helpers it started die with it.
    pub fn kill_helper(pid: u32, group: bool) {
        cap::kill_helper(pid, group)
    }

    /// Put encoded PNG bytes on the clipboard. `internal` adds Kestrel's own marker type
    /// so Kestrel's clipboard history skips it (the capture module records shots itself).
    pub fn copy_png(png: &[u8], internal: bool) {
        cap::copy_png(png, internal)
    }

    /// Global allocator that maps blocks of 1 MiB and more straight from the kernel
    /// (`mmap`/`munmap`) and leaves everything smaller to the system allocator.
    ///
    /// Screenshots are 20+ MB BGRA buffers. Freed through `free()`, macOS keeps them in
    /// the allocator's large-block cache / deferred-reclaim ring and they stay in
    /// phys_footprint for minutes (measured 72–108 MB after closing a full-screen
    /// annotator). Unmapping returns them at once (ADR-0030).
    pub struct ReturningAllocator;

    #[cfg(unix)]
    mod returning {
        use super::ReturningAllocator;
        use std::alloc::{GlobalAlloc, Layout, System};

        const THRESHOLD: usize = 1 << 20;
        /// mmap returns page-aligned memory (16 KiB on Apple silicon, 4 KiB elsewhere).
        const MAX_ALIGN: usize = 4096;

        fn mapped(l: &Layout) -> bool {
            l.size() >= THRESHOLD && l.align() <= MAX_ALIGN
        }

        unsafe fn map(size: usize) -> *mut u8 {
            // SAFETY: anonymous private mapping; no file or fixed address involved.
            let p = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANON,
                    -1,
                    0,
                )
            };
            if p == libc::MAP_FAILED {
                std::ptr::null_mut()
            } else {
                p.cast()
            }
        }

        // SAFETY: every block is released by the same path that allocated it, decided by
        // the layout, which Rust passes unchanged to `dealloc`.
        unsafe impl GlobalAlloc for ReturningAllocator {
            unsafe fn alloc(&self, l: Layout) -> *mut u8 {
                if mapped(&l) {
                    unsafe { map(l.size()) }
                } else {
                    unsafe { System.alloc(l) }
                }
            }

            unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
                if mapped(&l) {
                    // Fresh anonymous pages are already zero.
                    unsafe { map(l.size()) }
                } else {
                    unsafe { System.alloc_zeroed(l) }
                }
            }

            unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
                if mapped(&l) {
                    unsafe { libc::munmap(p.cast(), l.size()) };
                } else {
                    unsafe { System.dealloc(p, l) }
                }
            }

            unsafe fn realloc(&self, p: *mut u8, l: Layout, new_size: usize) -> *mut u8 {
                // SAFETY: `l.align()` is valid (from an existing layout).
                let new = unsafe { Layout::from_size_align_unchecked(new_size, l.align()) };
                if !mapped(&l) && !mapped(&new) {
                    return unsafe { System.realloc(p, l, new_size) };
                }
                let q = unsafe { self.alloc(new) };
                if !q.is_null() {
                    unsafe {
                        std::ptr::copy_nonoverlapping(p, q, l.size().min(new_size));
                        self.dealloc(p, l);
                    }
                }
                q
            }
        }
    }

    // ---- OCR / barcodes (run these in the `--ocr-worker` helper process, ADR-0020)

    /// Normalized rectangle (0..1), top-left origin.
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct NormRect {
        pub x: f32,
        pub y: f32,
        pub w: f32,
        pub h: f32,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct TextLine {
        pub text: String,
        pub confidence: f32,
        pub bbox: NormRect,
        /// Boxes of the byte ranges `find_spans` returned for this line.
        pub spans: Vec<NormRect>,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Barcode {
        pub payload: String,
        pub bbox: NormRect,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum OcrLevel {
        Fast,
        Accurate,
    }

    /// Recognize text in encoded image bytes (synchronous, can take seconds).
    /// `find_spans` maps a line's text to byte ranges whose boxes are wanted (PII).
    pub fn recognize_text(
        image: &[u8],
        level: OcrLevel,
        find_spans: &dyn Fn(&str) -> Vec<std::ops::Range<usize>>,
    ) -> Result<Vec<TextLine>, PlatformError> {
        cap::recognize_text(image, level, find_spans)
    }

    /// QR codes and other barcodes in encoded image bytes.
    pub fn detect_barcodes(image: &[u8]) -> Result<Vec<Barcode>, PlatformError> {
        cap::detect_barcodes(image)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn gradient(w: u32, h: u32) -> CapturedImage {
            let mut px = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    px.extend_from_slice(&[x as u8, y as u8, 0, 255]);
                }
            }
            CapturedImage::new(w, h, 2.0, px)
        }

        #[test]
        fn crop_copies_and_clamps() {
            let img = gradient(10, 8);
            let c = img
                .crop(PixelRect {
                    x: 8,
                    y: 6,
                    w: 5,
                    h: 5,
                })
                .unwrap();
            assert_eq!((c.width, c.height), (2, 2));
            assert_eq!(&c.bgra[..4], &[8, 6, 0, 255]);
            assert!(
                img.crop(PixelRect {
                    x: 10,
                    y: 0,
                    w: 3,
                    h: 3
                })
                .is_none()
            );
        }

        #[cfg(unix)]
        #[test]
        fn returning_allocator_round_trips() {
            use std::alloc::{GlobalAlloc, Layout};
            let a = ReturningAllocator;
            for size in [64, 1 << 20, 3 << 20] {
                let l = Layout::from_size_align(size, 8).unwrap();
                unsafe {
                    let p = a.alloc_zeroed(l);
                    assert!(!p.is_null());
                    assert_eq!(*p.add(size - 1), 0);
                    *p = 7;
                    // Grow across the threshold and back; contents survive.
                    let q = a.realloc(p, l, size * 2);
                    assert_eq!(*q, 7);
                    let l2 = Layout::from_size_align(size * 2, 8).unwrap();
                    let r = a.realloc(q, l2, 32);
                    assert_eq!(*r, 7);
                    a.dealloc(r, Layout::from_size_align(32, 8).unwrap());
                }
            }
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn png_round_trip_and_draw() {
            let mut img = gradient(64, 32);
            img.draw(&[Shape::Line {
                from: (0., 16.),
                to: (64., 16.),
                width: 4.,
                color: [1., 0., 0., 1.],
            }])
            .unwrap();
            let png = img.encode(ImageFormat::Png).unwrap();
            assert_eq!(&png[1..4], b"PNG");
            let back = CapturedImage::decode(&png, 2.0).unwrap();
            assert_eq!((back.width, back.height), (64, 32));
            // The line is red (BGRA: R in byte 2) at row 16, and untouched at row 0.
            let at = |x: usize, y: usize| &back.bgra[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
            assert!(
                at(30, 16)[2] > 200 && at(30, 16)[1] < 60,
                "{:?}",
                at(30, 16)
            );
            assert_eq!(at(5, 0)[0], 5);
            let half = back.resized(32, 16).unwrap();
            assert_eq!(half.bgra.len(), 32 * 16 * 4);
        }
    }
}
