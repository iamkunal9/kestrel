//! Single home for ImageIO / CFData FFI used by clipboard (TIFF→PNG) and capture
//! (encode/decode). Declaring them once avoids clashing extern signatures.

use core_foundation::string::CFStringRef;
use std::ffi::c_void;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    pub fn CGImageDestinationCreateWithData(
        data: *mut c_void,
        uti: CFStringRef,
        count: usize,
        options: *const c_void,
    ) -> *mut c_void;
    pub fn CGImageDestinationAddImage(
        dest: *mut c_void,
        image: *mut c_void,
        properties: *const c_void,
    );
    pub fn CGImageDestinationFinalize(dest: *mut c_void) -> bool;
    pub fn CGImageSourceCreateWithData(data: *const c_void, options: *const c_void) -> *mut c_void;
    pub fn CGImageSourceCreateImageAtIndex(
        source: *mut c_void,
        index: usize,
        options: *const c_void,
    ) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> *mut c_void;
    #[allow(dead_code)] // capture-only
    pub fn CFDataCreate(allocator: *const c_void, bytes: *const u8, len: isize) -> *mut c_void;
    pub fn CFDataGetLength(data: *const c_void) -> isize;
    pub fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
}
