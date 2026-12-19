//! TCC permission checks, prompts and System Settings deep links (ADR-0016).
//! No polling: callers re-check when the app becomes active.

use crate::{Permission, PermissionState};
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use objc2::msg_send;
use objc2::runtime::AnyClass;
use objc2_foundation::NSString;
use std::ffi::c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

pub fn accessibility_granted() -> bool {
    // SAFETY: no arguments.
    unsafe { AXIsProcessTrusted() }
}

fn mic_status() -> isize {
    let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
        return 2;
    };
    let media = NSString::from_str("soun"); // AVMediaTypeAudio
    // SAFETY: class method with an NSString argument returning NSInteger.
    unsafe { msg_send![cls, authorizationStatusForMediaType: &*media] }
}

pub fn check(p: Permission) -> PermissionState {
    match p {
        Permission::Accessibility => state(accessibility_granted()),
        // SAFETY: no arguments.
        Permission::ScreenRecording => state(unsafe { CGPreflightScreenCaptureAccess() }),
        Permission::Microphone => match mic_status() {
            0 => PermissionState::NotDetermined,
            3 => PermissionState::Granted,
            _ => PermissionState::Denied,
        },
        // SAFETY: no arguments.
        Permission::InputMonitoring => state(unsafe { CGPreflightListenEventAccess() }),
    }
}

fn state(granted: bool) -> PermissionState {
    if granted {
        PermissionState::Granted
    } else {
        PermissionState::Denied
    }
}

pub fn request(p: Permission) {
    match p {
        Permission::Accessibility => {
            // SAFETY: kAXTrustedCheckOptionPrompt's value is the documented string key.
            let key = CFString::new("AXTrustedCheckOptionPrompt");
            let opts = CFDictionary::from_CFType_pairs(&[(
                key.as_CFType(),
                CFBoolean::true_value().as_CFType(),
            )]);
            unsafe { AXIsProcessTrustedWithOptions(opts.as_concrete_TypeRef().cast()) };
        }
        Permission::ScreenRecording => {
            // SAFETY: no arguments; prompts once.
            unsafe { CGRequestScreenCaptureAccess() };
        }
        Permission::InputMonitoring => {
            // SAFETY: no arguments; prompts once, then only registers the app in the list.
            unsafe { CGRequestListenEventAccess() };
        }
        Permission::Microphone => {
            let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
                return;
            };
            let media = NSString::from_str("soun");
            let block = block2::RcBlock::new(|_granted: objc2::runtime::Bool| {});
            // SAFETY: documented class method; the block is copied by the callee.
            let _: () = unsafe {
                msg_send![cls, requestAccessForMediaType: &*media, completionHandler: &*block]
            };
        }
    }
}

pub fn open_settings(p: Permission) {
    let anchor = match p {
        Permission::Accessibility => "Privacy_Accessibility",
        Permission::ScreenRecording => "Privacy_ScreenCapture",
        Permission::Microphone => "Privacy_Microphone",
        Permission::InputMonitoring => "Privacy_ListenEvent",
    };
    let modern =
        format!("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?{anchor}");
    let legacy = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    if !super::input::open_url(&modern) {
        super::input::open_url(&legacy);
    }
}
