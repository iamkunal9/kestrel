//! Inert capture backend for targets without one yet (ADR-0004). Windows/Linux would use
//! Windows.Graphics.Capture / the xdg Screenshot portal (see docs/research/04).

use crate::PlatformError;
use crate::capture::*;

fn unsupported<T>() -> Result<T, PlatformError> {
    Err(PlatformError(
        "screen capture is not implemented on this OS yet".into(),
    ))
}

pub fn encode(_: &CapturedImage, _: ImageFormat) -> Result<Vec<u8>, PlatformError> {
    unsupported()
}
pub fn decode(_: &[u8], _: f32) -> Result<CapturedImage, PlatformError> {
    unsupported()
}
pub fn resized(_: &CapturedImage, _: u32, _: u32) -> Result<CapturedImage, PlatformError> {
    unsupported()
}
pub fn draw(_: &mut CapturedImage, _: &[Shape]) -> Result<(), PlatformError> {
    unsupported()
}
pub fn capture_display(_: u32, done: Box<dyn FnOnce(Result<CapturedImage, PlatformError>) + Send>) {
    done(unsupported())
}
pub fn display_under_cursor() -> Option<u32> {
    None
}
pub fn copy_png(_: &[u8], _: bool) {}
pub fn kill_helper(pid: u32, group: bool) {
    #[cfg(unix)]
    {
        let target = if group {
            -(pid as libc::pid_t)
        } else {
            pid as libc::pid_t
        };
        // SAFETY: plain syscall; a negative pid addresses the process group.
        unsafe {
            libc::kill(target, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = (pid, group);
}
pub fn recognize_text(
    _: &[u8],
    _: OcrLevel,
    _: &dyn Fn(&str) -> Vec<std::ops::Range<usize>>,
) -> Result<Vec<TextLine>, PlatformError> {
    unsupported()
}
pub fn detect_barcodes(_: &[u8]) -> Result<Vec<Barcode>, PlatformError> {
    unsupported()
}
