//! Per-display geometry including the camera housing (ADR-0008).

use crate::DisplayGeometry;
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSNumber, ns_string};

pub(crate) fn screen_number(screen: &NSScreen) -> u32 {
    screen
        .deviceDescription()
        .objectForKey(ns_string!("NSScreenNumber"))
        .and_then(|o| o.downcast::<NSNumber>().ok())
        .map(|n| n.unsignedIntValue())
        .unwrap_or(0)
}

pub(crate) fn geometry(screen: &NSScreen) -> DisplayGeometry {
    let frame = screen.frame();
    let visible = screen.visibleFrame();
    let top = frame.origin.y + frame.size.height;
    let visible_top = visible.origin.y + visible.size.height;
    let inset = screen.safeAreaInsets().top;
    let notch = (inset > 0.0).then(|| {
        let left = screen.auxiliaryTopLeftArea();
        let right = screen.auxiliaryTopRightArea();
        let x = left.size.width;
        let width = right.origin.x - (left.origin.x + left.size.width);
        (x as f32, width as f32, inset as f32)
    });
    DisplayGeometry {
        id: screen_number(screen),
        width: frame.size.width as f32,
        height: frame.size.height as f32,
        scale: screen.backingScaleFactor() as f32,
        // With an auto-hidden menu bar visible == frame; fall back to the notch inset.
        menu_bar_height: ((top - visible_top) as f32).max(inset as f32),
        notch,
    }
}

pub fn displays() -> Vec<DisplayGeometry> {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("displays() called off the main thread");
        return Vec::new();
    };
    NSScreen::screens(mtm)
        .iter()
        .map(|s| geometry(&s))
        .collect()
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn CGEventGetLocation(event: *mut std::ffi::c_void) -> CGPoint;
    fn CGGetDisplaysWithPoint(p: CGPoint, max: u32, displays: *mut u32, count: *mut u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const std::ffi::c_void);
}

/// The display under the mouse pointer. `CGEventCreate(NULL)` carries the current
/// pointer position in global display coordinates; no permission is involved.
pub fn active_display() -> Option<u32> {
    // SAFETY: CGEventCreate returns a +1 CGEventRef or NULL; it is released after reading
    // its location. CGGetDisplaysWithPoint writes at most one id into `id`.
    unsafe {
        let event = CGEventCreate(std::ptr::null_mut());
        if event.is_null() {
            return None;
        }
        let at = CGEventGetLocation(event);
        CFRelease(event.cast_const());
        let (mut id, mut count) = (0u32, 0u32);
        let err = CGGetDisplaysWithPoint(at, 1, &mut id, &mut count);
        (err == 0 && count == 1).then_some(id)
    }
}
