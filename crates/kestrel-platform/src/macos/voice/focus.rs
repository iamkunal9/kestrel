//! Which display holds the frontmost app's front window (for placing the voice HUD).
//! Window bounds and owner PIDs need no permission; titles are never read.

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFArrayRef;
    fn CGGetDisplaysWithPoint(p: CGPoint, max: u32, displays: *mut u32, count: *mut u32) -> i32;
}

const ON_SCREEN_ONLY: u32 = 1;
const EXCLUDE_DESKTOP: u32 = 16;

fn number(d: &CFDictionary<CFString, CFType>, key: &str) -> Option<f64> {
    d.find(CFString::new(key))
        .and_then(|v| v.downcast::<CFNumber>())
        .and_then(|n| n.to_f64())
}

/// CGDirectDisplayID (= NSScreenNumber) under the centre of the frontmost app's
/// front normal-level window, if any.
pub fn focused_display() -> Option<u32> {
    let pid = super::super::input::frontmost_app()?.pid;
    // SAFETY: returns a +1 CFArray of CFDictionary or null.
    let list = unsafe { CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | EXCLUDE_DESKTOP, 0) };
    if list.is_null() {
        return None;
    }
    // SAFETY: owned array of dictionaries (documented element type).
    let list: CFArray<CFDictionary<CFString, CFType>> =
        unsafe { CFArray::wrap_under_create_rule(list) };
    let center = list.iter().find_map(|w| {
        let owner = number(&w, "kCGWindowOwnerPID")? as i32;
        let layer = number(&w, "kCGWindowLayer")?;
        if owner != pid || layer != 0.0 {
            return None;
        }
        let b = w
            .find(CFString::new("kCGWindowBounds"))?
            .downcast::<CFDictionary>()?;
        // SAFETY: kCGWindowBounds is a CFDictionary of CFString → CFNumber.
        let b: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule(b.as_concrete_TypeRef()) };
        let (x, y) = (number(&b, "X")?, number(&b, "Y")?);
        let (w, h) = (number(&b, "Width")?, number(&b, "Height")?);
        Some(CGPoint {
            x: x + w / 2.0,
            y: y + h / 2.0,
        })
    })?;
    let (mut id, mut count) = (0u32, 0u32);
    // SAFETY: room for exactly one display id.
    let err = unsafe { CGGetDisplaysWithPoint(center, 1, &mut id, &mut count) };
    (err == 0 && count == 1).then_some(id)
}
