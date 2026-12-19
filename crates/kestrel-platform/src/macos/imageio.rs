//! Single home for ImageIO / CFData / CoreGraphics bitmap FFI used by clipboard (TIFF→PNG,
//! preview thumbnails) and capture (encode/decode). Declaring them once avoids clashing
//! extern signatures.

use crate::PlatformError;
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::c_void;

pub type Ref = *mut c_void;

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
    pub fn CGImageSourceCreateThumbnailAtIndex(
        source: *mut c_void,
        index: usize,
        options: *const c_void,
    ) -> *mut c_void;
    pub static kCGImageSourceCreateThumbnailFromImageAlways: CFStringRef;
    pub static kCGImageSourceCreateThumbnailWithTransform: CFStringRef;
    pub static kCGImageSourceThumbnailMaxPixelSize: CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub static kCGColorSpaceSRGB: CFStringRef;
    pub fn CGColorSpaceCreateWithName(name: CFStringRef) -> Ref;
    pub fn CGColorSpaceRelease(cs: Ref);
    pub fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Ref,
        bitmap_info: u32,
    ) -> Ref;
    pub fn CGContextRelease(ctx: Ref);
    pub fn CGContextDrawImage(ctx: Ref, rect: NSRect, image: Ref);
    pub fn CGContextSetBlendMode(ctx: Ref, mode: i32);
    pub fn CGImageGetWidth(image: Ref) -> usize;
    pub fn CGImageGetHeight(image: Ref) -> usize;
    pub fn CGImageRelease(image: Ref);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> *mut c_void;
    #[allow(dead_code)] // capture-only
    pub fn CFDataCreate(allocator: *const c_void, bytes: *const u8, len: isize) -> *mut c_void;
    pub fn CFDataGetLength(data: *const c_void) -> isize;
    pub fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRelease(cf: *const c_void);
}

/// kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little → BGRA bytes in memory.
pub const BGRA_INFO: u32 = 2 | (2 << 12);
pub const BLEND_COPY: i32 = 17;

pub fn err(msg: impl Into<String>) -> PlatformError {
    PlatformError(msg.into())
}

/// An owned CoreFoundation-style reference released on drop.
pub struct Owned(pub Ref, pub unsafe extern "C" fn(Ref));
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference to a live CF object.
            unsafe { (self.1)(self.0) }
        }
    }
}

pub unsafe extern "C" fn cf_release(r: Ref) {
    // SAFETY: forwarded from Owned::drop with a live object.
    unsafe { CFRelease(r.cast_const()) }
}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// Bitmap context drawing directly into `data` (BGRA, sRGB, `w * 4` stride).
///
/// # Safety
/// `data` must point to `w * h * 4` writable bytes that outlive the context.
pub unsafe fn bitmap_context(data: *mut u8, w: usize, h: usize) -> Result<Owned, PlatformError> {
    // SAFETY: arguments follow the CoreGraphics contract documented above.
    unsafe {
        let space = Owned(
            CGColorSpaceCreateWithName(kCGColorSpaceSRGB),
            CGColorSpaceRelease,
        );
        let ctx = CGBitmapContextCreate(data.cast(), w, h, 8, w * 4, space.0, BGRA_INFO);
        if ctx.is_null() {
            return Err(err("CGBitmapContextCreate failed"));
        }
        Ok(Owned(ctx, CGContextRelease))
    }
}

/// Render a CGImage into a fresh sRGB BGRA buffer: `(width, height, pixels)`.
///
/// # Safety
/// `image` must be a live CGImageRef.
pub unsafe fn cgimage_to_bgra(image: Ref) -> Result<(u32, u32, Vec<u8>), PlatformError> {
    // SAFETY: `image` is live; the buffer outlives the context.
    unsafe {
        let (w, h) = (CGImageGetWidth(image), CGImageGetHeight(image));
        if w == 0 || h == 0 {
            return Err(err("empty image"));
        }
        let mut buf = vec![0u8; w * h * 4];
        let ctx = bitmap_context(buf.as_mut_ptr(), w, h)?;
        CGContextSetBlendMode(ctx.0, BLEND_COPY);
        CGContextDrawImage(ctx.0, rect(0., 0., w as f64, h as f64), image);
        drop(ctx);
        Ok((w as u32, h as u32, buf))
    }
}

/// Decode any ImageIO-readable image downscaled so its longer side is at most `max_px`
/// (never upscaled), as BGRA. Only the thumbnail is ever decoded at full depth.
pub fn thumbnail_bgra(bytes: &[u8], max_px: u32) -> Result<(u32, u32, Vec<u8>), PlatformError> {
    // SAFETY: CFData copies the bytes; every object is released by `Owned` or the CF
    // wrappers; framework constants are valid for the process lifetime.
    unsafe {
        let data = Owned(
            CFDataCreate(std::ptr::null_mut(), bytes.as_ptr(), bytes.len() as isize),
            cf_release,
        );
        let src = CGImageSourceCreateWithData(data.0, std::ptr::null_mut());
        if src.is_null() {
            return Err(err("not an image"));
        }
        let src = Owned(src, cf_release);
        let key = |k: CFStringRef| CFString::wrap_under_get_rule(k);
        let opts = CFDictionary::from_CFType_pairs(&[
            (
                key(kCGImageSourceCreateThumbnailFromImageAlways),
                CFBoolean::true_value().as_CFType(),
            ),
            (
                key(kCGImageSourceCreateThumbnailWithTransform),
                CFBoolean::true_value().as_CFType(),
            ),
            (
                key(kCGImageSourceThumbnailMaxPixelSize),
                CFNumber::from(i64::from(max_px.max(1))).as_CFType(),
            ),
        ]);
        let thumb =
            CGImageSourceCreateThumbnailAtIndex(src.0, 0, opts.as_concrete_TypeRef().cast());
        if thumb.is_null() {
            return Err(err("could not decode image"));
        }
        let thumb = Owned(thumb, CGImageRelease);
        cgimage_to_bgra(thumb.0)
    }
}
