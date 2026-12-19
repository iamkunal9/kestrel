//! Pasteboard writes, synthetic ⌘V, and frontmost-app tracking (ADR-0016, ADR-0057).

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
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
}

// Text Input Sources + Unicode key layouts (HIToolbox / CarbonCore, both in Carbon).
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
    fn LMGetKbdType() -> u8;
    #[allow(clippy::too_many_arguments)]
    fn UCKeyTranslate(
        layout: *const c_void,
        key_code: u16,
        key_action: u16,
        modifier_state: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_len: usize,
        actual_len: *mut usize,
        chars: *mut u16,
    ) -> i32;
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

/// `kVK_ANSI_V`: where V sits on a US keyboard.
const ANSI_V: u16 = 9;

/// The key code that types `target` in the current keyboard layout, preferring the
/// layout's ⌘ mapping (so "Dvorak – QWERTY ⌘" resolves to the QWERTY position).
/// Falls back to `kVK_ANSI_V`. Call on the main thread (Text Input Sources).
fn key_code_for(target: char) -> u16 {
    // SAFETY: TIS returns a +1 input source (released below) or null; the layout data is
    // a CFData owned by the source (Get rule) and only read while the source is alive.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return ANSI_V;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let code = if data.is_null() {
            None
        } else {
            let layout = CFDataGetBytePtr(data).cast::<c_void>();
            let kbd = u32::from(LMGetKbdType());
            let translate = |code: u16, mods: u32| {
                const ACTION_DOWN: u16 = 0;
                const NO_DEAD_KEYS: u32 = 1;
                let mut dead = 0u32;
                let mut buf = [0u16; 4];
                let mut len = 0usize;
                let status = UCKeyTranslate(
                    layout,
                    code,
                    ACTION_DOWN,
                    mods,
                    kbd,
                    NO_DEAD_KEYS,
                    &mut dead,
                    buf.len(),
                    &mut len,
                    buf.as_mut_ptr(),
                );
                (status == 0 && len == 1)
                    .then(|| char::from_u32(u32::from(buf[0])))
                    .flatten()
            };
            find_key_code(target, translate)
        };
        CFRelease(source);
        code.unwrap_or(ANSI_V)
    }
}

/// First key code (0..128) whose ⌘ mapping, else plain mapping, types `target`
/// (case-insensitively). `translate(code, modifier_state)` uses Carbon modifier bits
/// shifted right by 8 (⌘ = 1).
fn find_key_code(target: char, translate: impl Fn(u16, u32) -> Option<char>) -> Option<u16> {
    const CMD: u32 = 1;
    let types = |c: Option<char>| c.is_some_and(|c| c.to_lowercase().eq(target.to_lowercase()));
    [CMD, 0]
        .into_iter()
        .find_map(|mods| (0..128u16).find(|&code| types(translate(code, mods))))
}

/// Post ⌘V to the frontmost app. Needs Accessibility; silently dropped otherwise. The V
/// key code comes from the current keyboard layout. Call on the main thread.
pub fn post_paste() -> Result<(), PlatformError> {
    if !super::permissions::accessibility_granted() {
        return Err(PlatformError("paste needs Accessibility permission".into()));
    }
    let key_v = key_code_for('v');
    // Command flag plus the left-⌘ device bit, as Maccy/Flycut do.
    const FLAGS: u64 = 0x0010_0000 | 0x8;
    // SAFETY: CG objects are created, used, and released locally; null results are
    // skipped.
    unsafe {
        let src = CGEventSourceCreate(0);
        let mut posted = 0;
        for down in [true, false] {
            let e = CGEventCreateKeyboardEvent(src, key_v, down);
            if e.is_null() {
                continue;
            }
            CGEventSetFlags(e, FLAGS);
            CGEventPost(1, e);
            CFRelease(e);
            posted += 1;
        }
        if !src.is_null() {
            CFRelease(src);
        }
        if posted < 2 {
            return Err(PlatformError("could not create the ⌘V key events".into()));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake layout: QWERTY with ⌘, Dvorak without (like "Dvorak – QWERTY ⌘").
    fn dvorak_qwerty_cmd(code: u16, mods: u32) -> Option<char> {
        match (code, mods) {
            (9, 1) => Some('v'),
            (9, 0) => Some('.'),
            (47, 0) => Some('v'),
            _ => Some('x'),
        }
    }

    #[test]
    fn v_key_follows_the_layout() {
        assert_eq!(find_key_code('v', dvorak_qwerty_cmd), Some(9));
        // Plain Dvorak: V is on the ANSI "." key, with or without ⌘.
        let dvorak = |code, _| match code {
            47 => Some('v'),
            9 => Some('.'),
            _ => None,
        };
        assert_eq!(find_key_code('v', dvorak), Some(47));
        // Upper-case mappings count; no V at all means "use the fallback".
        assert_eq!(find_key_code('v', |c, _| (c == 3).then_some('V')), Some(3));
        assert_eq!(find_key_code('v', |_, _| Some('ж')), None);
    }
}
