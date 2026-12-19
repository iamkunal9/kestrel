//! Lets the (normally click-through) voice HUD take clicks while it shows an action,
//! e.g. "Retry" after a failed transcription (ADR-0042).

use objc2::rc::Retained;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{NSView, NSWindow};
use std::ffi::c_void;

pub fn set_overlay_clickable(ns_view: *mut c_void, clickable: bool) {
    if MainThreadMarker::new().is_none() || ns_view.is_null() {
        return;
    }
    // SAFETY: the caller passes GPUI's live NSView from the raw window handle.
    let view: &NSView = unsafe { &*(ns_view as *const NSView) };
    let Some(window): Option<Retained<NSWindow>> = view.window() else {
        return;
    };
    // SAFETY: plain property setter on a live window, main thread.
    let _: () = unsafe { msg_send![&*window, setIgnoresMouseEvents: !clickable] };
}
