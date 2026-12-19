//! The Globe (fn) key's system action, `com.apple.HIToolbox AppleFnUsageType`
//! (0 Do Nothing, 1 Change Input Source, 2 Emoji & Symbols, 3 Start Dictation; absent =
//! Emoji & Symbols). HIToolbox caches the value; the private `TISUpdateFnUsageType(int32)`
//! applies it live and is looked up with dlsym so a missing symbol degrades to
//! "takes effect after logout" (ADR-0016, ADR-0033).

use core_foundation::base::{CFType, TCFType};
use core_foundation::number::CFNumber;
use core_foundation::propertylist::CFPropertyListRef;
use core_foundation::string::{CFString, CFStringRef};
use std::ffi::c_void;

pub(crate) const DOMAIN: &str = "com.apple.HIToolbox";
const KEY: &str = "AppleFnUsageType";

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFPreferencesCopyAppValue(key: CFStringRef, app: CFStringRef) -> CFPropertyListRef;
    fn CFPreferencesSetAppValue(key: CFStringRef, value: CFPropertyListRef, app: CFStringRef);
    fn CFPreferencesAppSynchronize(app: CFStringRef) -> bool;
}

pub(crate) fn read_in(domain: &str) -> Option<i64> {
    let (k, d) = (CFString::new(KEY), CFString::new(domain));
    // SAFETY: valid CFStrings; the result is +1 (copy rule) or null.
    let v = unsafe { CFPreferencesCopyAppValue(k.as_concrete_TypeRef(), d.as_concrete_TypeRef()) };
    if v.is_null() {
        return None;
    }
    // SAFETY: owned reference from a Copy function.
    let v = unsafe { CFType::wrap_under_create_rule(v) };
    v.downcast::<CFNumber>().and_then(|n| n.to_i64())
}

pub(crate) fn write_in(domain: &str, value: Option<i64>) -> bool {
    let (k, d) = (CFString::new(KEY), CFString::new(domain));
    let n = value.map(CFNumber::from);
    let ptr = n
        .as_ref()
        .map_or(std::ptr::null(), |n| n.as_CFTypeRef() as CFPropertyListRef);
    // SAFETY: valid CFStrings; null value removes the key.
    unsafe {
        CFPreferencesSetAppValue(k.as_concrete_TypeRef(), ptr, d.as_concrete_TypeRef());
        CFPreferencesAppSynchronize(d.as_concrete_TypeRef())
    }
}

pub fn read_fn_usage() -> Option<i64> {
    read_in(DOMAIN)
}

pub fn write_fn_usage(value: Option<i64>) -> bool {
    write_in(DOMAIN, value)
}

/// Ask HIToolbox to pick up `value` now. False when the private symbol is missing.
pub fn apply_fn_usage(value: i64) -> bool {
    type UpdateFn = unsafe extern "C" fn(i32);
    // SAFETY: dlopen/dlsym with valid C strings; HIToolbox is already loaded by AppKit.
    unsafe {
        let lib = libc::dlopen(
            c"/System/Library/Frameworks/Carbon.framework/Frameworks/HIToolbox.framework/HIToolbox"
                .as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_NOLOAD,
        );
        let handle = if lib.is_null() {
            libc::RTLD_DEFAULT
        } else {
            lib
        };
        let sym: *mut c_void = libc::dlsym(handle, c"TISUpdateFnUsageType".as_ptr());
        if sym.is_null() {
            return false;
        }
        let f: UpdateFn = std::mem::transmute(sym);
        f(value as i32);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_in_a_scratch_domain() {
        // Never touch the user's real HIToolbox domain in tests.
        let domain = format!("dev.kestrel.test-fnusage-{}", std::process::id());
        assert_eq!(read_in(&domain), None);
        write_in(&domain, Some(0));
        assert_eq!(read_in(&domain), Some(0));
        write_in(&domain, None);
        assert_eq!(read_in(&domain), None);
        let home = std::env::var("HOME").unwrap_or_default();
        let _ = std::fs::remove_file(format!("{home}/Library/Preferences/{domain}.plist"));
    }
}
