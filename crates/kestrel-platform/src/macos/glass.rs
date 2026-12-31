//! Glass behind a transparent GPUI panel (ADR-0076): one native view under the Metal
//! layer, drawn by the window server, so Kestrel spends no frames or memory on blur.

use crate::PanelBacking;
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{NSView, NSWorkspace};
use objc2_foundation::{NSRect, NSString};
use std::ffi::c_void;

/// `NSViewWidthSizable | NSViewHeightSizable`.
const FILL_PARENT: usize = 2 | 16;
/// `NSWindowBelow`.
const BELOW: isize = -1;

/// The user asked macOS for solid windows (System Settings › Accessibility › Display).
pub fn reduce_transparency() -> bool {
    // SAFETY: plain property reads on the shared workspace.
    unsafe {
        let ws = NSWorkspace::sharedWorkspace();
        let reduce: bool = msg_send![&ws, accessibilityDisplayShouldReduceTransparency];
        let contrast: bool = msg_send![&ws, accessibilityDisplayShouldIncreaseContrast];
        reduce || contrast
    }
}

/// System Settings › Accessibility › Motion › Reduce motion.
pub fn reduce_motion() -> bool {
    // SAFETY: plain property read on the shared workspace.
    unsafe {
        msg_send![
            &NSWorkspace::sharedWorkspace(),
            accessibilityDisplayShouldReduceMotion
        ]
    }
}

pub fn attach(ns_view: *mut c_void, radius: f32, dark: bool) -> PanelBacking {
    let Some(_mtm) = MainThreadMarker::new() else {
        return PanelBacking::Solid;
    };
    if ns_view.is_null() || reduce_transparency() {
        return PanelBacking::Solid;
    }
    // SAFETY: `ns_view` is the live GPUI view of an open window (caller contract), used on
    // the main thread. Selectors are checked by class availability before use.
    unsafe {
        let view: &NSView = &*ns_view.cast::<NSView>();
        let Some(parent) = view.superview() else {
            return PanelBacking::Solid;
        };
        let frame: NSRect = parent.bounds();
        let (glass, backing): (Retained<AnyObject>, _) =
            if let Some(cls) = AnyClass::get(c"NSGlassEffectView") {
                let g: Retained<AnyObject> = {
                    let a: objc2::rc::Allocated<AnyObject> = msg_send![cls, alloc];
                    msg_send![a, initWithFrame: frame]
                };
                let _: () = msg_send![&g, setCornerRadius: f64::from(radius)];
                (g, PanelBacking::Glass)
            } else if let Some(cls) = AnyClass::get(c"NSVisualEffectView") {
                let v: Retained<AnyObject> = {
                    let a: objc2::rc::Allocated<AnyObject> = msg_send![cls, alloc];
                    msg_send![a, initWithFrame: frame]
                };
                // Popover material, behind-window blending, always active.
                let _: () = msg_send![&v, setMaterial: 6isize];
                let _: () = msg_send![&v, setBlendingMode: 0isize];
                let _: () = msg_send![&v, setState: 1isize];
                if let Some(mask) = rounded_mask(f64::from(radius)) {
                    let _: () = msg_send![&v, setMaskImage: &*mask];
                }
                (v, PanelBacking::Blur)
            } else {
                return PanelBacking::Solid;
            };
        // Follow Kestrel's own light/dark choice, which may differ from the system's.
        let name = NSString::from_str(if dark {
            "NSAppearanceNameDarkAqua"
        } else {
            "NSAppearanceNameAqua"
        });
        if let Some(cls) = AnyClass::get(c"NSAppearance") {
            let appearance: Option<Retained<AnyObject>> = msg_send![cls, appearanceNamed: &*name];
            if let Some(a) = appearance {
                let _: () = msg_send![&glass, setAppearance: &*a];
            }
        }
        let _: () = msg_send![&glass, setAutoresizingMask: FILL_PARENT];
        let _: () = msg_send![&parent, addSubview: &*glass, positioned: BELOW,
            relativeTo: None::<&AnyObject>];
        fade_in(view);
        backing
    }
}

/// Fade the window in through its own alpha: Core Animation does it, GPUI draws no extra
/// frames, and it ends by itself.
const FADE_SECS: f64 = 0.12;

fn fade_in(view: &NSView) {
    // SAFETY: documented AppKit calls on a live view's window, on the main thread.
    unsafe {
        let window: Option<Retained<AnyObject>> = msg_send![view, window];
        let (Some(window), Some(ctx)) = (window, AnyClass::get(c"NSAnimationContext")) else {
            return;
        };
        if reduce_motion() {
            return;
        }
        let _: () = msg_send![&window, setAlphaValue: 0f64];
        let _: () = msg_send![ctx, beginGrouping];
        let current: Retained<AnyObject> = msg_send![ctx, currentContext];
        let _: () = msg_send![&current, setDuration: FADE_SECS];
        let animator: Retained<AnyObject> = msg_send![&window, animator];
        let _: () = msg_send![&animator, setAlphaValue: 1f64];
        let _: () = msg_send![ctx, endGrouping];
    }
}

/// `NSEdgeInsets`.
#[repr(C)]
struct Insets(f64, f64, f64, f64);
// SAFETY: matches `NSEdgeInsets` (four CGFloats).
unsafe impl Encode for Insets {
    const ENCODING: Encoding = Encoding::Struct(
        "NSEdgeInsets",
        &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING],
    );
}

/// A stretchable rounded rectangle: `NSVisualEffectView` has no corner radius of its own.
unsafe fn rounded_mask(r: f64) -> Option<Retained<AnyObject>> {
    use objc2_foundation::{NSPoint, NSSize};
    let side = r * 2.0 + 1.0;
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(side, side));
    // SAFETY: standard AppKit drawing into an image on the main thread.
    unsafe {
        let a: objc2::rc::Allocated<AnyObject> = msg_send![AnyClass::get(c"NSImage")?, alloc];
        let image: Retained<AnyObject> = msg_send![a, initWithSize: rect.size];
        let _: () = msg_send![&image, lockFocus];
        let black: Retained<AnyObject> = msg_send![AnyClass::get(c"NSColor")?, blackColor];
        let _: () = msg_send![&black, set];
        let path: Retained<AnyObject> = msg_send![AnyClass::get(c"NSBezierPath")?,
            bezierPathWithRoundedRect: rect, xRadius: r, yRadius: r];
        let _: () = msg_send![&path, fill];
        let _: () = msg_send![&image, unlockFocus];
        let _: () = msg_send![&image, setCapInsets: Insets(r, r, r, r)];
        let _: () = msg_send![&image, setResizingMode: 1isize];
        Some(image)
    }
}
