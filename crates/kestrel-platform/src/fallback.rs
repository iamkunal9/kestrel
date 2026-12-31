//! Inert implementations for targets that are not supported yet (Windows/Linux, ADR-0004).

use super::*;

#[cfg(feature = "voice")]
pub mod voice;

pub fn data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(if crate::flavor::IS_DEV {
            ".kestrel-dev"
        } else {
            ".kestrel"
        })
}

pub fn process_sample() -> ProcessSample {
    ProcessSample {
        cpu_time: Duration::ZERO,
        footprint_bytes: 0,
        taken: Instant::now(),
    }
}

pub struct AwakeAssertion;
impl AwakeAssertion {
    pub fn acquire(_: AwakeMode, _: &str) -> Result<Self, PlatformError> {
        Err(PlatformError(
            "keep awake is not implemented on this OS yet".into(),
        ))
    }
}

pub fn display_sleep() -> Option<DisplaySleep> {
    None
}

pub mod glass {
    pub fn reduce_transparency() -> bool {
        true
    }
    pub fn reduce_motion() -> bool {
        false
    }
    pub fn attach(_: *mut std::ffi::c_void, _: f32, _: bool) -> crate::PanelBacking {
        crate::PanelBacking::Solid
    }
}

pub struct StatusItem;
impl StatusItem {
    pub fn anchor(&self) -> Option<StatusClick> {
        None
    }
    pub fn show_menu(&self, _: &[MenuEntry]) {}
    pub fn install(
        _: StatusItemConfig,
        _: async_channel::Sender<StatusClick>,
        _: async_channel::Sender<u32>,
    ) -> Self {
        log::warn!("status item not implemented on this OS yet");
        Self
    }
}

pub fn displays() -> Vec<DisplayGeometry> {
    Vec::new()
}

pub fn active_display() -> Option<u32> {
    None
}

pub mod keyboard {
    pub fn spotlight_shortcut_enabled() -> bool {
        false
    }
    pub fn open_shortcut_settings() -> bool {
        false
    }
}

pub mod process {
    pub fn enter_background() -> bool {
        // SAFETY: plain syscall on the calling process.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) == 0 }
    }
}

pub mod clipboard {
    use crate::clipboard::{Access, KeychainError, Payload, SessionEvent, Snapshot};
    use std::io::Read;

    pub fn change_count() -> isize {
        0
    }
    pub fn plain_text(_: usize) -> Option<String> {
        None
    }
    pub fn thumbnail(_: &[u8], _: u32) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
    pub struct SessionWatch;
    impl SessionWatch {
        pub fn start(_: async_channel::Sender<SessionEvent>) -> Self {
            SessionWatch
        }
    }
    pub fn read(_: usize, _: usize) -> Snapshot {
        Snapshot {
            skip: true,
            ..Default::default()
        }
    }
    pub fn write(_: &Payload) -> isize {
        0
    }
    pub fn access() -> Access {
        Access::Unsupported
    }
    pub fn open_privacy_settings() {}
    pub fn to_png(_: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub fn input_idle_seconds() -> f64 {
        0.0
    }
    pub fn screen_locked() -> bool {
        false
    }
    pub fn random_bytes(buf: &mut [u8]) {
        let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf));
        assert!(ok.is_ok(), "no secure randomness available");
    }
    /// History is never persisted without a keychain, so blob names are never needed.
    pub fn hmac_sha256(_: &[u8], _: &[u8]) -> [u8; 32] {
        unimplemented!("no keychain on this OS, so clipboard history is never persisted")
    }
    pub fn keychain_key(_: &str, _: &str) -> Result<[u8; 32], KeychainError> {
        Err(KeychainError {
            message: "no keychain on this OS yet".into(),
            retryable: false,
        })
    }
    pub fn keychain_delete(_: &str, _: &str) {}
}

pub mod instance {
    pub struct InstanceLock;
    pub struct ActivationObserver;
    pub fn acquire(_: &std::path::Path) -> Result<InstanceLock, std::io::Error> {
        Ok(InstanceLock)
    }
    pub fn notify_running() {}
    pub fn observe(_: async_channel::Sender<()>) -> ActivationObserver {
        ActivationObserver
    }
}

pub fn system_accent() -> Option<u32> {
    None
}

pub mod http {
    use crate::PlatformError;
    use crate::net::{HttpRequest, HttpResponse};
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::time::Duration;

    fn unsupported<T>() -> Result<T, PlatformError> {
        Err(PlatformError(
            "HTTP is not implemented on this OS yet".into(),
        ))
    }
    pub fn send(
        _: &HttpRequest,
        _: Option<&AtomicU64>,
        _: Option<&AtomicBool>,
    ) -> Result<HttpResponse, PlatformError> {
        unsupported()
    }
    pub fn stream(
        _: &HttpRequest,
        _: Duration,
        _: Option<&AtomicBool>,
        _: &mut dyn FnMut(u16, &[u8]) -> bool,
    ) -> Result<u16, PlatformError> {
        unsupported()
    }
}

pub mod sha256 {
    use crate::PlatformError;
    pub fn sha256(_: &[u8]) -> [u8; 32] {
        [0; 32]
    }
    pub fn sha256_file(_: &std::path::Path) -> Result<[u8; 32], PlatformError> {
        Err(PlatformError(
            "SHA-256 is not implemented on this OS yet".into(),
        ))
    }
}

pub mod update {
    use crate::PlatformError;
    use std::path::{Path, PathBuf};

    fn unsupported<T>() -> Result<T, PlatformError> {
        Err(PlatformError(
            "self-update is not implemented on this OS yet".into(),
        ))
    }
    pub fn verify_signature(_: &[u8], _: &[u8], _: &[u8]) -> bool {
        false
    }
    pub fn running_bundle() -> Option<PathBuf> {
        None
    }
    pub fn check_same_signer(_: &Path) -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn check_requirement(_: &Path, _: &str) -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn swap(_: &Path, _: &Path) -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn writable(_: &Path) -> bool {
        false
    }
    pub fn relaunch_after_exit(_: &Path) -> Result<(), PlatformError> {
        unsupported()
    }
}

pub mod dim {
    use crate::PlatformError;

    pub struct Dimmed;
    impl Dimmed {
        pub fn start(_: f32) -> Result<Self, PlatformError> {
            Err(PlatformError("dimming is macOS only".into()))
        }
        pub fn set_level(&mut self, _: f32) {}
        pub fn brightened(&self) -> bool {
            false
        }
    }
    pub struct RealInputWatch;
    impl RealInputWatch {
        pub fn start(_: async_channel::Sender<()>) -> Self {
            Self
        }
    }
    pub fn supported() -> bool {
        false
    }
    pub fn seconds_since_any_input() -> f64 {
        0.
    }
    pub fn sees_keys() -> bool {
        false
    }
    pub fn can_tell_agents_apart() -> bool {
        false
    }
    pub fn screen_wanted_by_other_app() -> bool {
        false
    }
    pub fn restore_leftover() -> bool {
        false
    }
    pub fn helper_main_if_requested() -> Option<i32> {
        None
    }
}

pub mod lid {
    use crate::PlatformError;
    use std::path::{Path, PathBuf};

    fn unsupported<T>() -> Result<T, PlatformError> {
        Err(PlatformError("closed-lid mode is macOS only".into()))
    }
    pub fn helper_installed() -> bool {
        false
    }
    pub fn install_helper() -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn uninstall_helper() -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn set_sleep_disabled(_: bool) -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn sleep_disabled() -> bool {
        false
    }
    pub fn lease_path() -> PathBuf {
        PathBuf::new()
    }
    pub fn lease_text() -> String {
        String::new()
    }
    pub fn lease_owner(_: &str) -> Option<u32> {
        None
    }
    pub fn spawn_watchdog(_: &Path) -> Result<u32, PlatformError> {
        unsupported()
    }
    pub fn lid_closed() -> bool {
        false
    }
    pub fn external_display_active() -> bool {
        false
    }
    pub fn sleep_displays_now() -> Result<(), PlatformError> {
        unsupported()
    }
    pub struct LidWatch;
    impl LidWatch {
        pub fn start(_: async_channel::Sender<bool>) -> Result<Self, PlatformError> {
            unsupported()
        }
    }
}

pub mod fsindex {
    use crate::PlatformError;
    use crate::fsindex::{AppInfo, Decide, EntryKind, FsEvent, Walk};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    fn unsupported<T>() -> Result<T, PlatformError> {
        Err(PlatformError(
            "the launcher index is macOS only for now".into(),
        ))
    }
    pub fn walk(_: &[PathBuf], _: usize, _: &Decide, _: &AtomicBool) -> Walk {
        Walk {
            entries: Vec::new(),
            errors: 0,
        }
    }
    pub fn list_dir(_: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>> {
        Ok(Vec::new())
    }
    pub struct FsWatch;
    impl FsWatch {
        pub fn start(
            _: &[PathBuf],
            _: &[PathBuf],
            _: Option<u64>,
            _: Duration,
            _: async_channel::Sender<FsEvent>,
        ) -> Result<Self, PlatformError> {
            unsupported()
        }
        pub fn flush(&self) {}
        pub fn last_event_id(&self) -> u64 {
            0
        }
    }
    pub fn current_event_id() -> u64 {
        0
    }
    pub fn history_uuid(_: &Path) -> Option<String> {
        None
    }
    pub fn list_apps() -> Vec<AppInfo> {
        Vec::new()
    }
    pub fn open(_: &Path) -> Result<(), PlatformError> {
        unsupported()
    }
    pub fn reveal(_: &Path) {}
    pub fn icon_png(_: &Path, _: u32) -> Option<Vec<u8>> {
        None
    }
}
