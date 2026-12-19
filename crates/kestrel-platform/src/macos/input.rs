//! Pasteboard writes, synthetic ⌘V, and frontmost-app tracking (ADR-0016).

use crate::{AppInfo, PlatformError};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardTypeString, NSRunningApplication,
    NSWorkspace,
};
use objc2_foundation::{NSString, NSURL};
use std::ffi::c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state: i32) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

/// Marker so clipboard managers (including ours) skip text Kestrel writes itself.
pub const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";
pub const KESTREL_TYPE: &str = "dev.kestrel.internal";

pub fn pasteboard_change_count() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

/// Replace the clipboard with `text`. `transient` marks it so history managers ignore it.
pub fn write_text(text: &str, transient: bool) -> isize {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: NSPasteboardTypeString is an immutable framework constant.
    let ty = unsafe { NSPasteboardTypeString };
    pb.setString_forType(&NSString::from_str(text), ty);
    if transient {
        for marker in [TRANSIENT_TYPE, KESTREL_TYPE] {
            pb.setString_forType(&NSString::from_str(""), &NSString::from_str(marker));
        }
    }
    pb.changeCount()
}

/// Post ⌘V to the frontmost app. Needs Accessibility; silently dropped otherwise.
pub fn post_paste() -> Result<(), PlatformError> {
    if !super::permissions::accessibility_granted() {
        return Err(PlatformError("paste needs Accessibility permission".into()));
    }
    const KEY_V: u16 = 9;
    // Command flag plus the left-⌘ device bit, as Maccy/Flycut do.
    const FLAGS: u64 = 0x0010_0000 | 0x8;
    // SAFETY: CG objects are created, used, and released locally.
    unsafe {
        let src = CGEventSourceCreate(0);
        for down in [true, false] {
            let e = CGEventCreateKeyboardEvent(src, KEY_V, down);
            CGEventSetFlags(e, FLAGS);
            CGEventPost(1, e);
            CFRelease(e);
        }
        if !src.is_null() {
            CFRelease(src);
        }
    }
    Ok(())
}

fn info(app: &NSRunningApplication) -> AppInfo {
    AppInfo {
        pid: app.processIdentifier(),
        bundle_id: app
            .bundleIdentifier()
            .map(|s| s.to_string())
            .unwrap_or_default(),
        name: app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_default(),
    }
}

pub fn frontmost_app() -> Option<AppInfo> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|a| info(&a))
}

pub fn activate_app(pid: i32) -> bool {
    match NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        Some(app) => app.activateWithOptions(NSApplicationActivationOptions::empty()),
        None => false,
    }
}

/// Bundle ids of running apps (for "while app is running" triggers).
pub fn running_bundle_ids() -> Vec<String> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter_map(|a| a.bundleIdentifier().map(|s| s.to_string()))
        .collect()
}

pub fn open_url(url: &str) -> bool {
    match NSURL::URLWithString(&NSString::from_str(url)) {
        Some(u) => NSWorkspace::sharedWorkspace().openURL(&u),
        None => false,
    }
}
