//! Inert implementations for targets that are not supported yet (Windows/Linux, ADR-0004).

use super::*;

#[cfg(feature = "voice")]
pub mod voice;

pub fn data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".kestrel")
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

pub struct StatusItem;
impl StatusItem {
    pub fn anchor(&self) -> Option<StatusClick> {
        None
    }
    pub fn install(_: StatusItemConfig, _: async_channel::Sender<StatusClick>) -> Self {
        log::warn!("status item not implemented on this OS yet");
        Self
    }
}

pub fn displays() -> Vec<DisplayGeometry> {
    Vec::new()
}

pub mod clipboard {
    use crate::PlatformError;
    use crate::clipboard::{Access, Payload, Snapshot};
    use std::io::Read;

    pub fn change_count() -> isize {
        0
    }
    pub fn read(_: usize) -> Snapshot {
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
    pub fn keychain_key(_: &str, _: &str) -> Result<[u8; 32], PlatformError> {
        Err(PlatformError("no keychain on this OS yet".into()))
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
