//! System keyboard shortcuts that collide with Kestrel's (ADR-0073). Spotlight's
//! "Show Spotlight search" is symbolic hotkey 64 in `com.apple.symbolichotkeys`; an
//! absent entry means the default, which is on (⌘Space).

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::propertylist::CFPropertyListRef;
use core_foundation::string::{CFString, CFStringRef};

const DOMAIN: &str = "com.apple.symbolichotkeys";
const KEY: &str = "AppleSymbolicHotKeys";
/// "Show Spotlight search".
const SPOTLIGHT: &str = "64";

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFPreferencesCopyAppValue(key: CFStringRef, app: CFStringRef) -> CFPropertyListRef;
    fn CFPreferencesAppSynchronize(app: CFStringRef) -> bool;
}

fn as_bool(v: &CFType) -> Option<bool> {
    if let Some(b) = v.downcast::<CFBoolean>() {
        return Some(b.into());
    }
    v.downcast::<CFNumber>()
        .and_then(|n| n.to_i64())
        .map(|n| n != 0)
}

pub fn spotlight_shortcut_enabled() -> bool {
    let (k, d) = (CFString::new(KEY), CFString::new(DOMAIN));
    // SAFETY: valid CFStrings. Synchronize drops the cached copy so a change made in
    // System Settings meanwhile is seen; CopyAppValue returns +1 or null.
    let v = unsafe {
        CFPreferencesAppSynchronize(d.as_concrete_TypeRef());
        CFPreferencesCopyAppValue(k.as_concrete_TypeRef(), d.as_concrete_TypeRef())
    };
    if v.is_null() {
        return true;
    }
    // SAFETY: owned reference from a Copy function.
    let v = unsafe { CFType::wrap_under_create_rule(v) };
    let Some(all) = v.downcast::<CFDictionary>() else {
        return true;
    };
    // SAFETY: the preference is a dictionary keyed by CFString ids.
    let all: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_get_rule(all.as_concrete_TypeRef()) };
    let Some(entry) = all
        .find(CFString::new(SPOTLIGHT))
        .and_then(|e| e.downcast::<CFDictionary>())
    else {
        return true;
    };
    // SAFETY: each entry is a dictionary keyed by CFString ("enabled", "value").
    let entry: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_get_rule(entry.as_concrete_TypeRef()) };
    entry
        .find(CFString::new("enabled"))
        .and_then(|e| as_bool(&e))
        .unwrap_or(true)
}

pub fn open_shortcut_settings() -> bool {
    super::input::open_url("x-apple.systempreferences:com.apple.Keyboard-Settings.extension")
        || super::input::open_url(
            "x-apple.systempreferences:com.apple.preference.keyboard?Shortcuts",
        )
}
