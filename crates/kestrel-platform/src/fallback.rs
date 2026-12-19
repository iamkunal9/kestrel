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
