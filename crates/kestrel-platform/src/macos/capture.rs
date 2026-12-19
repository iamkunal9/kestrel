//! Screenshots via ScreenCaptureKit, image I/O via ImageIO + CoreGraphics, clipboard
//! images, and Vision OCR (ADR-0019, ADR-0020, ADR-0028).
//!
//! CoreGraphics and ImageIO are called through a handful of raw C prototypes (ADR-0003):
//! the C API is tiny and stable, and it avoids another binding crate.

use crate::PlatformError;
use crate::capture::{Barcode, CapturedImage, ImageFormat, NormRect, OcrLevel, Shape, TextLine};
use block2::RcBlock;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, msg_send};
use objc2_app_kit::NSPasteboard;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSRange, NSString};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration,
};
use objc2_vision::{
    VNDetectBarcodesRequest, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
    VNRequestTextRecognitionLevel,
};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

type Ref = *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: CFStringRef;
    fn CGColorSpaceCreateWithName(name: CFStringRef) -> Ref;
    fn CGColorSpaceRelease(cs: Ref);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Ref,
        bitmap_info: u32,
    ) -> Ref;
    fn CGBitmapContextCreateImage(ctx: Ref) -> Ref;
    fn CGContextRelease(ctx: Ref);
    fn CGContextDrawImage(ctx: Ref, rect: CGRect, image: Ref);
    fn CGContextSetBlendMode(ctx: Ref, mode: i32);
    fn CGContextSetInterpolationQuality(ctx: Ref, quality: i32);
    fn CGContextTranslateCTM(ctx: Ref, tx: f64, ty: f64);
    fn CGContextScaleCTM(ctx: Ref, sx: f64, sy: f64);
    fn CGContextSetRGBStrokeColor(ctx: Ref, r: f64, g: f64, b: f64, a: f64);
    fn CGContextSetRGBFillColor(ctx: Ref, r: f64, g: f64, b: f64, a: f64);
    fn CGContextSetLineWidth(ctx: Ref, width: f64);
    fn CGContextSetLineCap(ctx: Ref, cap: i32);
    fn CGContextSetLineJoin(ctx: Ref, join: i32);
    fn CGContextBeginPath(ctx: Ref);
    fn CGContextMoveToPoint(ctx: Ref, x: f64, y: f64);
    fn CGContextAddLineToPoint(ctx: Ref, x: f64, y: f64);
    fn CGContextClosePath(ctx: Ref);
    fn CGContextStrokePath(ctx: Ref);
    fn CGContextFillPath(ctx: Ref);
    fn CGContextStrokeRectWithWidth(ctx: Ref, rect: CGRect, width: f64);
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGImageRelease(image: Ref);
    fn CGEventCreate(source: Ref) -> Ref;
    fn CGEventGetLocation(event: Ref) -> CGPoint;
    fn CGGetDisplaysWithPoint(point: CGPoint, max: u32, displays: *mut u32, count: *mut u32)
    -> i32;
    fn CGMainDisplayID() -> u32;
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageDestinationLossyCompressionQuality: CFStringRef;
    static kCGImagePropertyDPIWidth: CFStringRef;
    static kCGImagePropertyDPIHeight: CFStringRef;
    fn CGImageDestinationCreateWithData(
        data: Ref,
        uti: CFStringRef,
        count: usize,
        options: Ref,
    ) -> Ref;
    fn CGImageDestinationAddImage(dest: Ref, image: Ref, properties: Ref);
    fn CGImageDestinationFinalize(dest: Ref) -> bool;
    fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
    fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFDataCreateMutable(allocator: Ref, capacity: isize) -> Ref;
    fn CFDataCreate(allocator: Ref, bytes: *const u8, len: isize) -> Ref;
    fn CFDataGetLength(data: Ref) -> isize;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
}

// ScreenCaptureKit is loaded by the objc2 crate's #[link]; nothing else to declare.

/// kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little → BGRA bytes in memory.
const BGRA_INFO: u32 = 2 | (2 << 12);
const BLEND_COPY: i32 = 17;
const INTERPOLATION_HIGH: i32 = 3;
const LINE_CAP_ROUND: i32 = 1;
const LINE_JOIN_ROUND: i32 = 1;

fn err(msg: impl Into<String>) -> PlatformError {
    PlatformError(msg.into())
}

/// An owned CoreFoundation-style reference released on drop.
struct Owned(Ref, unsafe extern "C" fn(Ref));
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference to a live CF object.
            unsafe { (self.1)(self.0) }
        }
    }
}

unsafe extern "C" fn cf_release(r: Ref) {
    // SAFETY: forwarded from Owned::drop with a live object.
    unsafe { CFRelease(r.cast_const()) }
}

/// Bitmap context drawing directly into `data` (BGRA, sRGB, `w * 4` stride).
///
/// # Safety
/// `data` must point to `w * h * 4` writable bytes that outlive the context.
unsafe fn bitmap_context(data: *mut u8, w: usize, h: usize) -> Result<Owned, PlatformError> {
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

fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

/// Render any CGImage into a fresh sRGB BGRA buffer.
///
/// # Safety
/// `image` must be a live CGImageRef.
unsafe fn image_to_bgra(image: Ref, scale: f32) -> Result<CapturedImage, PlatformError> {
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
        Ok(CapturedImage::new(w as u32, h as u32, scale, buf))
    }
}

/// A CGImage snapshot of `img` (the caller keeps `img` borrowed while it is used).
fn to_cgimage(img: &CapturedImage) -> Result<Owned, PlatformError> {
    // SAFETY: CGBitmapContextCreateImage copies (copy-on-write) the pixels; the context
    // never writes, and `img` outlives this call.
    unsafe {
        let ctx = bitmap_context(
            img.bgra.as_ptr().cast_mut(),
            img.width as usize,
            img.height as usize,
        )?;
        let image = CGBitmapContextCreateImage(ctx.0);
        if image.is_null() {
            return Err(err("CGBitmapContextCreateImage failed"));
        }
        Ok(Owned(image, CGImageRelease))
    }
}

pub fn encode(img: &CapturedImage, format: ImageFormat) -> Result<Vec<u8>, PlatformError> {
    let image = to_cgimage(img)?;
    let uti = CFString::from_static_string(match format {
        ImageFormat::Png => "public.png",
        ImageFormat::Jpeg => "public.jpeg",
    });
    let dpi = CFNumber::from(72.0 * img.scale.max(1.0) as f64);
    // SAFETY: framework string constants; CF objects are released by their wrappers.
    unsafe {
        let mut pairs: Vec<(CFString, CFType)> = vec![
            (
                CFString::wrap_under_get_rule(kCGImagePropertyDPIWidth),
                dpi.as_CFType(),
            ),
            (
                CFString::wrap_under_get_rule(kCGImagePropertyDPIHeight),
                dpi.as_CFType(),
            ),
        ];
        if format == ImageFormat::Jpeg {
            pairs.push((
                CFString::wrap_under_get_rule(kCGImageDestinationLossyCompressionQuality),
                CFNumber::from(0.9f64).as_CFType(),
            ));
        }
        let props = CFDictionary::from_CFType_pairs(&pairs);
        let data = Owned(CFDataCreateMutable(std::ptr::null_mut(), 0), cf_release);
        let dest = CGImageDestinationCreateWithData(
            data.0,
            uti.as_concrete_TypeRef(),
            1,
            std::ptr::null_mut(),
        );
        if dest.is_null() {
            return Err(err("CGImageDestinationCreateWithData failed"));
        }
        let dest = Owned(dest, cf_release);
        CGImageDestinationAddImage(dest.0, image.0, props.as_concrete_TypeRef() as Ref);
        if !CGImageDestinationFinalize(dest.0) {
            return Err(err("image encoding failed"));
        }
        let len = CFDataGetLength(data.0) as usize;
        Ok(std::slice::from_raw_parts(CFDataGetBytePtr(data.0), len).to_vec())
    }
}

pub fn decode(bytes: &[u8], scale: f32) -> Result<CapturedImage, PlatformError> {
    // SAFETY: CFData copies the bytes; every object is released by `Owned`.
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
        let image = CGImageSourceCreateImageAtIndex(src.0, 0, std::ptr::null_mut());
        if image.is_null() {
            return Err(err("could not decode image"));
        }
        let image = Owned(image, CGImageRelease);
        image_to_bgra(image.0, scale)
    }
}

pub fn resized(
    img: &CapturedImage,
    width: u32,
    height: u32,
) -> Result<CapturedImage, PlatformError> {
    let src = to_cgimage(img)?;
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let mut buf = vec![0u8; w * h * 4];
    // SAFETY: the buffer outlives the context; `src` is live.
    unsafe {
        let ctx = bitmap_context(buf.as_mut_ptr(), w, h)?;
        CGContextSetInterpolationQuality(ctx.0, INTERPOLATION_HIGH);
        CGContextDrawImage(ctx.0, rect(0., 0., w as f64, h as f64), src.0);
    }
    let scale = img.scale * width as f32 / img.width.max(1) as f32;
    Ok(CapturedImage::new(w as u32, h as u32, scale, buf))
}

pub fn draw(img: &mut CapturedImage, shapes: &[Shape]) -> Result<(), PlatformError> {
    let (w, h) = (img.width as usize, img.height as usize);
    // SAFETY: the context draws into `img.bgra`, which outlives it.
    unsafe {
        let ctx = bitmap_context(img.bgra.as_mut_ptr(), w, h)?;
        let c = ctx.0;
        // Use top-left-origin pixel coordinates like the rest of Kestrel.
        CGContextTranslateCTM(c, 0., h as f64);
        CGContextScaleCTM(c, 1., -1.);
        CGContextSetLineCap(c, LINE_CAP_ROUND);
        CGContextSetLineJoin(c, LINE_JOIN_ROUND);
        for shape in shapes {
            match shape {
                Shape::Line {
                    from,
                    to,
                    width,
                    color,
                } => {
                    let [r, g, b, a] = color.map(f64::from);
                    CGContextSetRGBStrokeColor(c, r, g, b, a);
                    CGContextSetLineWidth(c, *width as f64);
                    CGContextBeginPath(c);
                    CGContextMoveToPoint(c, from.0 as f64, from.1 as f64);
                    CGContextAddLineToPoint(c, to.0 as f64, to.1 as f64);
                    CGContextStrokePath(c);
                }
                Shape::StrokeRect {
                    rect: r,
                    width,
                    color,
                } => {
                    let [cr, cg, cb, ca] = color.map(f64::from);
                    CGContextSetRGBStrokeColor(c, cr, cg, cb, ca);
                    CGContextStrokeRectWithWidth(
                        c,
                        rect(r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64),
                        *width as f64,
                    );
                }
                Shape::FillPolygon { points, color } => {
                    let Some(first) = points.first() else {
                        continue;
                    };
                    let [r, g, b, a] = color.map(f64::from);
                    CGContextSetRGBFillColor(c, r, g, b, a);
                    CGContextBeginPath(c);
                    CGContextMoveToPoint(c, first.0 as f64, first.1 as f64);
                    for p in &points[1..] {
                        CGContextAddLineToPoint(c, p.0 as f64, p.1 as f64);
                    }
                    CGContextClosePath(c);
                    CGContextFillPath(c);
                }
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ capture

type Done = Box<dyn FnOnce(Result<CapturedImage, PlatformError>) + Send>;

/// Runs `done` exactly once, whichever completion handler gets there.
#[derive(Clone)]
struct Once(Arc<Mutex<Option<Done>>>);
impl Once {
    fn finish(&self, r: Result<CapturedImage, PlatformError>) {
        let f = self.0.lock().ok().and_then(|mut g| g.take());
        if let Some(f) = f {
            f(r)
        }
    }
}

fn ns_error_text(e: *mut NSError, fallback: &str) -> String {
    // SAFETY: the completion handler passes either null or a live NSError.
    match unsafe { e.as_ref() } {
        Some(e) => e.localizedDescription().to_string(),
        None => fallback.to_owned(),
    }
}

pub fn capture_display(display_id: u32, done: Done) {
    let once = Once(Arc::new(Mutex::new(Some(done))));
    let on_content = RcBlock::new(move |content: *mut SCShareableContent, e: *mut NSError| {
        // SAFETY: SCK passes a live (autoreleased) object or null.
        let Some(content) = (unsafe { content.as_ref() }) else {
            once.finish(Err(err(ns_error_text(
                e,
                "screen capture unavailable (Screen Recording permission?)",
            ))));
            return;
        };
        // SAFETY: plain getters on a live SCShareableContent.
        let displays = unsafe { content.displays() };
        let display = displays
            .iter()
            .find(|d| unsafe { d.displayID() } == display_id)
            .or_else(|| displays.firstObject());
        let Some(display) = display else {
            once.finish(Err(err("no display to capture")));
            return;
        };
        let me = std::process::id() as i32;
        let own: Vec<_> = unsafe { content.applications() }
            .iter()
            .filter(|a| unsafe { a.processID() } == me)
            .collect();
        let excluded = NSArray::from_retained_slice(&own);
        // SAFETY: documented initializer with live arguments (macOS 12.3+).
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &excluded,
                &NSArray::new(),
            )
        };
        // SAFETY: macOS 14+ class method; the filter is live.
        let info = unsafe { SCShareableContent::infoForFilter(&filter) };
        let (frame, scale) = unsafe { (info.contentRect(), info.pointPixelScale()) };
        let config = unsafe { SCStreamConfiguration::new() };
        // SAFETY: property setters on a fresh configuration.
        unsafe {
            config.setWidth((frame.size.width * scale as f64).round() as usize);
            config.setHeight((frame.size.height * scale as f64).round() as usize);
            config.setShowsCursor(false);
            config.setCaptureResolution(SCCaptureResolutionType::Best);
        }
        let once = once.clone();
        let on_image = RcBlock::new(move |image: *mut CGImage, e: *mut NSError| {
            let result = if image.is_null() {
                Err(err(ns_error_text(e, "capture failed")))
            } else {
                // SAFETY: the image is valid for the duration of the handler.
                unsafe { image_to_bgra(image.cast(), scale) }
            };
            once.finish(result);
        });
        // SAFETY: macOS 14+; the handler block is copied by the callee.
        unsafe {
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &config,
                Some(&on_image),
            )
        };
    });
    // SAFETY: the handler block is copied by the callee.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&on_content) };
}

pub fn display_under_cursor() -> Option<u32> {
    // SAFETY: a null-source event just reports the current pointer location.
    unsafe {
        let ev = CGEventCreate(std::ptr::null_mut());
        if ev.is_null() {
            return Some(CGMainDisplayID());
        }
        let at = CGEventGetLocation(ev);
        CFRelease(ev.cast_const());
        let (mut id, mut count) = (0u32, 0u32);
        if CGGetDisplaysWithPoint(at, 1, &mut id, &mut count) == 0 && count > 0 {
            Some(id)
        } else {
            Some(CGMainDisplayID())
        }
    }
}

unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
}

pub fn trim_memory() {
    // SAFETY: a null zone means "all zones"; goal 0 means "as much as possible".
    let freed = unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    log::debug!("trim_memory released {freed} bytes");
}

pub fn copy_png(png: &[u8], internal: bool) {
    // Drain the pool right away so AppKit's temporaries for this multi-MB write do not
    // linger in the footprint until the run loop's next pool pop.
    objc2::rc::autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        let data = NSData::with_bytes(png);
        pb.setData_forType(Some(&data), &NSString::from_str("public.png"));
        if internal {
            pb.setString_forType(
                &NSString::from_str(""),
                &NSString::from_str(super::input::KESTREL_TYPE),
            );
        }
    });
}

// ------------------------------------------------------------------ Vision

fn handler(image: &[u8]) -> Retained<VNImageRequestHandler> {
    let data = NSData::with_bytes(image);
    VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &data,
        &NSDictionary::new(),
    )
}

/// Vision boxes are normalized with a bottom-left origin; flip to top-left.
fn norm(r: CGRect) -> NormRect {
    NormRect {
        x: r.origin.x as f32,
        y: (1.0 - r.origin.y - r.size.height) as f32,
        w: r.size.width as f32,
        h: r.size.height as f32,
    }
}

/// UTF-8 byte range → UTF-16 NSRange within `s`.
fn utf16_range(s: &str, r: &std::ops::Range<usize>) -> NSRange {
    let start = s[..r.start].encode_utf16().count();
    let len = s[r.start..r.end].encode_utf16().count();
    NSRange::new(start, len)
}

pub fn recognize_text(
    image: &[u8],
    level: OcrLevel,
    find_spans: &dyn Fn(&str) -> Vec<std::ops::Range<usize>>,
) -> Result<Vec<TextLine>, PlatformError> {
    let req = VNRecognizeTextRequest::new();
    req.setRecognitionLevel(match level {
        OcrLevel::Fast => VNRequestTextRecognitionLevel::Fast,
        OcrLevel::Accurate => VNRequestTextRecognitionLevel::Accurate,
    });
    req.setUsesLanguageCorrection(level == OcrLevel::Accurate);
    req.setAutomaticallyDetectsLanguage(true);
    let as_request: Retained<VNRequest> = Retained::into_super(Retained::into_super(req.clone()));
    handler(image)
        .performRequests_error(&NSArray::from_retained_slice(&[as_request]))
        .map_err(|e| err(e.localizedDescription().to_string()))?;
    let mut lines = Vec::new();
    for obs in req.results().unwrap_or_default().iter() {
        let Some(top) = obs.topCandidates(1).firstObject() else {
            continue;
        };
        let text = top.string().to_string();
        let spans = find_spans(&text)
            .into_iter()
            .filter(|r| r.start < r.end && r.end <= text.len())
            .filter_map(|r| {
                let range = utf16_range(&text, &r);
                // SAFETY: documented method; returns nil (with error) for bad ranges.
                let rect: Result<Retained<AnyObject>, Retained<NSError>> =
                    unsafe { msg_send![&*top, boundingBoxForRange: range, error: _] };
                let rect = rect.ok()?;
                // SAFETY: VNRectangleObservation (a VNDetectedObjectObservation).
                let bb: CGRect = unsafe { msg_send![&*rect, boundingBox] };
                Some(norm(bb))
            })
            .collect();
        lines.push(TextLine {
            confidence: top.confidence(),
            bbox: norm(unsafe { obs.boundingBox() }),
            text,
            spans,
        });
    }
    Ok(lines)
}

pub fn detect_barcodes(image: &[u8]) -> Result<Vec<Barcode>, PlatformError> {
    let req = unsafe { VNDetectBarcodesRequest::new() };
    let as_request: Retained<VNRequest> = Retained::into_super(Retained::into_super(req.clone()));
    handler(image)
        .performRequests_error(&NSArray::from_retained_slice(&[as_request]))
        .map_err(|e| err(e.localizedDescription().to_string()))?;
    let results = unsafe { req.results() }.unwrap_or_default();
    Ok(results
        .iter()
        .filter_map(|obs| {
            let payload = unsafe { obs.payloadStringValue() }?.to_string();
            Some(Barcode {
                payload,
                bbox: norm(unsafe { obs.boundingBox() }),
            })
        })
        .collect())
}
