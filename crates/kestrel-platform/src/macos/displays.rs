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
