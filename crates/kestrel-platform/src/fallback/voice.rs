//! Voice services on not-yet-supported OSes: everything reports "unavailable" (ADR-0004).

use crate::PlatformError;
use crate::voice::{AudioFormat, AudioSink, HttpRequest, HttpResponse, SpeechEngine};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;

fn unsupported<T>() -> Result<T, PlatformError> {
    Err(PlatformError(
        "voice is not implemented on this OS yet".into(),
    ))
}

pub struct AudioInput;
impl AudioInput {
    pub fn start(_: AudioSink) -> Result<(Self, AudioFormat), PlatformError> {
        unsupported()
    }
}

pub fn speech_engine() -> SpeechEngine {
    SpeechEngine::Unavailable
}

pub struct SpeechSession;
impl SpeechSession {
    pub fn begin(_: Option<&str>) -> Result<Self, PlatformError> {
        unsupported()
    }
    pub fn feed(&mut self, _: &[f32]) {}
    pub fn finish(self, _: Duration) -> Result<String, PlatformError> {
        unsupported()
    }
}

pub fn http_send(
    _: &HttpRequest,
    _: Option<&AtomicU64>,
    _: Option<&AtomicBool>,
) -> Result<HttpResponse, PlatformError> {
    unsupported()
}

pub fn sha256(_: &[u8]) -> [u8; 32] {
    [0; 32]
}
pub fn sha256_file(_: &std::path::Path) -> Result<[u8; 32], PlatformError> {
    unsupported()
}
pub fn secret_get(_: &str, _: &str) -> Option<String> {
    None
}
pub fn secret_set(_: &str, _: &str, _: &str) -> Result<(), PlatformError> {
    unsupported()
}
pub fn secret_delete(_: &str, _: &str) -> Result<(), PlatformError> {
    Ok(())
}
pub fn read_fn_usage() -> Option<i64> {
    None
}
pub fn write_fn_usage(_: Option<i64>) -> bool {
    false
}
pub fn apply_fn_usage(_: i64) -> bool {
    false
}
pub fn focused_display() -> Option<u32> {
    None
}
pub fn http_stream(
    _: &HttpRequest,
    _: Duration,
    _: Option<&AtomicBool>,
    _: &mut dyn FnMut(u16, &[u8]) -> bool,
) -> Result<u16, PlatformError> {
    unsupported()
}
pub fn set_overlay_clickable(_: *mut std::ffi::c_void, _: bool) {}
