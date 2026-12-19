//! API keys in the login Keychain (generic passwords) via Security.framework FFI.

use crate::PlatformError;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: CFStringRef;
    static kSecClassGenericPassword: CFStringRef;
    static kSecAttrService: CFStringRef;
    static kSecAttrAccount: CFStringRef;
    static kSecValueData: CFStringRef;
    static kSecReturnData: CFStringRef;
    static kSecMatchLimit: CFStringRef;
    static kSecMatchLimitOne: CFStringRef;
    fn SecItemAdd(attrs: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
    fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
    fn SecItemUpdate(query: CFDictionaryRef, attrs: CFDictionaryRef) -> i32;
    fn SecItemDelete(query: CFDictionaryRef) -> i32;
}

const ERR_DUPLICATE: i32 = -25299;
const ERR_NOT_FOUND: i32 = -25300;

fn key(k: CFStringRef) -> CFString {
    // SAFETY: Security framework constants are valid, immortal CFStrings.
    unsafe { CFString::wrap_under_get_rule(k) }
}

fn base(service: &str, account: &str) -> Vec<(CFString, CFType)> {
    // SAFETY: reading framework constants.
    unsafe {
        vec![
            (key(kSecClass), key(kSecClassGenericPassword).as_CFType()),
            (key(kSecAttrService), CFString::new(service).as_CFType()),
            (key(kSecAttrAccount), CFString::new(account).as_CFType()),
        ]
    }
}

fn dict(pairs: Vec<(CFString, CFType)>) -> CFDictionary<CFString, CFType> {
    CFDictionary::from_CFType_pairs(&pairs)
}

pub fn secret_get(service: &str, account: &str) -> Option<String> {
    let mut q = base(service, account);
    // SAFETY: reading framework constants.
    unsafe {
        q.push((key(kSecReturnData), CFBoolean::true_value().as_CFType()));
        q.push((key(kSecMatchLimit), key(kSecMatchLimitOne).as_CFType()));
    }
    let q = dict(q);
    let mut out: CFTypeRef = std::ptr::null();
    // SAFETY: valid query dictionary; on success `out` is a +1 CFData.
    let status = unsafe { SecItemCopyMatching(q.as_concrete_TypeRef(), &mut out) };
    if status != 0 || out.is_null() {
        return None;
    }
    // SAFETY: kSecReturnData with match-limit one yields a CFData we own.
    let data = unsafe { CFData::wrap_under_create_rule(out as _) };
    String::from_utf8(data.bytes().to_vec()).ok()
}

pub fn secret_set(service: &str, account: &str, value: &str) -> Result<(), PlatformError> {
    let data = CFData::from_buffer(value.as_bytes());
    let mut attrs = base(service, account);
    // SAFETY: reading framework constants.
    attrs.push((unsafe { key(kSecValueData) }, data.as_CFType()));
    // SAFETY: valid attribute dictionary; we do not ask for the result.
    let mut status = unsafe { SecItemAdd(dict(attrs).as_concrete_TypeRef(), std::ptr::null_mut()) };
    if status == ERR_DUPLICATE {
        let update = dict(vec![(unsafe { key(kSecValueData) }, data.as_CFType())]);
        // SAFETY: valid query and update dictionaries.
        status = unsafe {
            SecItemUpdate(
                dict(base(service, account)).as_concrete_TypeRef(),
                update.as_concrete_TypeRef(),
            )
        };
    }
    match status {
        0 => Ok(()),
        s => Err(PlatformError(format!("keychain: OSStatus {s}"))),
    }
}

pub fn secret_delete(service: &str, account: &str) -> Result<(), PlatformError> {
    // SAFETY: valid query dictionary.
    match unsafe { SecItemDelete(dict(base(service, account)).as_concrete_TypeRef()) } {
        0 | ERR_NOT_FOUND => Ok(()),
        s => Err(PlatformError(format!("keychain: OSStatus {s}"))),
    }
}
