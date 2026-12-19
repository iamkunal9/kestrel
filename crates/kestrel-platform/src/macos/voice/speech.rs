//! Rust side of the Swift speech shim (`swift/SpeechShim.swift`, built by build.rs).

use crate::PlatformError;
use crate::voice::SpeechEngine;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::OnceLock;
use std::time::Duration;

unsafe extern "C" {
    fn kestrel_speech_engine() -> i32;
    fn kestrel_speech_begin(locale: *const c_char) -> *mut c_void;
    fn kestrel_speech_feed(h: *mut c_void, pcm: *const f32, n: isize);
    fn kestrel_speech_finish(h: *mut c_void, timeout_ms: i32, status: *mut i32) -> *mut c_char;
    fn kestrel_speech_cancel(h: *mut c_void);
    fn kestrel_speech_free(s: *mut c_char);
}

/// Cached for the process lifetime: the query constructs an SFSpeechRecognizer, which
/// is too slow for a render path, and the answer depends only on OS and hardware.
pub fn speech_engine() -> SpeechEngine {
    static ENGINE: OnceLock<SpeechEngine> = OnceLock::new();
    // SAFETY: no arguments; only queries availability.
    *ENGINE.get_or_init(|| match unsafe { kestrel_speech_engine() } {
        2 => SpeechEngine::Transcriber,
        1 => SpeechEngine::Legacy,
        _ => SpeechEngine::Unavailable,
    })
}

/// An in-flight recognition. Dropping it without `finish` cancels it.
pub struct SpeechSession(*mut c_void);

// SAFETY: the Swift session is internally synchronized (AsyncStream continuation + locks).
unsafe impl Send for SpeechSession {}

impl SpeechSession {
    pub fn begin(locale: Option<&str>) -> Result<Self, PlatformError> {
        let locale = locale.and_then(|l| CString::new(l).ok());
        let ptr = locale.as_ref().map_or(std::ptr::null(), |l| l.as_ptr());
        // SAFETY: ptr is null or a valid C string for the duration of the call.
        let h = unsafe { kestrel_speech_begin(ptr) };
        if h.is_null() {
            return Err(PlatformError("speech: could not start a session".into()));
        }
        Ok(Self(h))
    }

    pub fn feed(&mut self, pcm: &[f32]) {
        // SAFETY: valid handle; the shim copies the samples before returning.
        unsafe { kestrel_speech_feed(self.0, pcm.as_ptr(), pcm.len() as isize) }
    }

    pub fn finish(mut self, timeout: Duration) -> Result<String, PlatformError> {
        let h = std::mem::replace(&mut self.0, std::ptr::null_mut());
        let mut status = 1;
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: consumes the handle exactly once; the returned string is freed below.
        let text = unsafe {
            let s = kestrel_speech_finish(h, ms, &mut status);
            let text = if s.is_null() {
                String::new()
            } else {
                CStr::from_ptr(s).to_string_lossy().into_owned()
            };
            kestrel_speech_free(s);
            text
        };
        match status {
            0 => Ok(text),
            _ => Err(PlatformError(format!("speech: {text}"))),
        }
    }
}

impl Drop for SpeechSession {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle not yet consumed by finish.
            unsafe { kestrel_speech_cancel(self.0) }
        }
    }
}
