//! Native tweaks GPUI does not expose (ADR-0012, ADR-0019): borderless overlay/HUD
//! windows that may cover the menu bar and notch, at an explicit screen rect.

use crate::OverlayLevel;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{NSScreen, NSView, NSWindow, NSWindowCollectionBehavior};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::c_void;

const BORDERLESS_NONACTIVATING: usize = 1 << 7;

/// `ns_view` is the AppKit view from GPUI's raw window handle. `rect` is in the target
/// display's top-left-origin points.
pub fn configure(
    ns_view: *mut c_void,
    display_id: u32,
    rect: (f32, f32, f32, f32),
    level: OverlayLevel,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // SAFETY: GPUI guarantees the pointer is its live NSView.
    let view: &NSView = unsafe { &*(ns_view as *const NSView) };
    let Some(window): Option<Retained<NSWindow>> = view.window() else {
        return;
    };
    let screens = NSScreen::screens(mtm);
    let Some(screen) = screens
        .iter()
        .find(|s| super::displays::screen_number(s) == display_id)
        .or_else(|| screens.firstObject())
    else {
        return;
    };
    let f = screen.frame();
    let (x, y, w, h) = (rect.0 as f64, rect.1 as f64, rect.2 as f64, rect.3 as f64);
    let frame = NSRect::new(
        NSPoint::new(f.origin.x + x, f.origin.y + f.size.height - y - h),
        NSSize::new(w, h),
    );
    // SAFETY: plain property setters on a live window, main thread.
    unsafe {
        let _: () = msg_send![&*window, setStyleMask: BORDERLESS_NONACTIVATING];
        let lvl: isize = match level {
            OverlayLevel::Hud => 25,         // NSStatusWindowLevel
            OverlayLevel::Selection => 1000, // NSScreenSaverWindowLevel
            OverlayLevel::Floating => 3,     // NSFloatingWindowLevel
        };
        let _: () = msg_send![&*window, setLevel: lvl];
        let _: () = msg_send![&*window, setHasShadow: matches!(level, OverlayLevel::Floating)];
        // The notch HUD is display-only: clicks fall through to the menu bar behind it.
        let _: () = msg_send![&*window, setIgnoresMouseEvents: matches!(level, OverlayLevel::Hud)];
    }
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    window.setFrame_display(frame, true);
}
