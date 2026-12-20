//! Keep Awake via IOKit power assertions (raw FFI, ~40 LOC; ADR-0017).

use crate::{AwakeMode, PlatformError};
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: CFStringRef,
        level: u32,
        name: CFStringRef,
        assertion_id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion_id: u32) -> i32;
}

const LEVEL_ON: u32 = 255;
const SUCCESS: i32 = 0;

/// One or two assertion ids, released on drop.
pub struct AwakeAssertion {
    ids: Vec<u32>,
}

impl AwakeAssertion {
    pub fn acquire(mode: AwakeMode, reason: &str) -> Result<Self, PlatformError> {
        let kinds: &[&str] = match mode {
            AwakeMode::SystemAndDisplay => {
                &["PreventUserIdleSystemSleep", "PreventUserIdleDisplaySleep"]
            }
            AwakeMode::SystemOnly => &["PreventUserIdleSystemSleep"],
            AwakeMode::DisplayOnly => &["PreventUserIdleDisplaySleep"],
        };
        let name = CFString::new(reason);
        let mut this = Self {
            ids: Vec::with_capacity(kinds.len()),
        };
        for kind in kinds {
            let kind = CFString::new(kind);
            let mut id = 0u32;
            // SAFETY: valid CFStrings for the call's duration and a valid out-pointer.
            let rc = unsafe {
                IOPMAssertionCreateWithName(
                    kind.as_concrete_TypeRef(),
                    LEVEL_ON,
                    name.as_concrete_TypeRef(),
                    &mut id,
                )
            };
            if rc != SUCCESS {
                // `this` drops here and releases anything already acquired.
                return Err(PlatformError(format!(
                    "IOPMAssertionCreateWithName failed: {rc:#x}"
                )));
            }
            this.ids.push(id);
        }
        log::info!("keep awake on ({mode:?})");
        Ok(this)
    }
}

impl Drop for AwakeAssertion {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            // SAFETY: id came from a successful IOPMAssertionCreateWithName.
            unsafe { IOPMAssertionRelease(id) };
        }
        log::info!("keep awake released");
    }
}

// ---- power sources (battery guard; event-driven, no polling)

use crate::BatteryReading;
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::runloop::{
    CFRunLoop, CFRunLoopSource, CFRunLoopSourceRef, kCFRunLoopCommonModes,
};
use std::ffi::c_void;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef;
    fn IOPSGetPowerSourceDescription(blob: CFTypeRef, ps: CFTypeRef) -> CFDictionaryRef;
    fn IOPSNotificationCreateRunLoopSource(
        callback: extern "C" fn(*mut c_void),
        context: *mut c_void,
    ) -> CFRunLoopSourceRef;
}

/// Internal battery state, or `None` on Macs without one.
pub fn battery() -> Option<BatteryReading> {
    // SAFETY: Copy-rule results are wrapped (and released) by CFType; Get-rule results
    // are only borrowed while `blob` is alive.
    unsafe {
        let blob = IOPSCopyPowerSourcesInfo();
        if blob.is_null() {
            return None;
        }
        let blob = CFType::wrap_under_create_rule(blob);
        let list = IOPSCopyPowerSourcesList(blob.as_CFTypeRef());
        if list.is_null() {
            return None;
        }
        let list: CFArray<CFType> = CFArray::wrap_under_create_rule(list);
        list.iter().find_map(|ps| {
            let desc = IOPSGetPowerSourceDescription(blob.as_CFTypeRef(), ps.as_CFTypeRef());
            if desc.is_null() {
                return None;
            }
            let desc: CFDictionary<CFString, CFType> = CFDictionary::wrap_under_get_rule(desc);
            let get = |k: &str| desc.find(CFString::new(k)).map(|v| v.clone());
            let ty = get("Type")?.downcast::<CFString>()?.to_string();
            if ty != "InternalBattery" {
                return None;
            }
            let present = get("Is Present")
                .and_then(|v| v.downcast::<CFBoolean>())
                .is_none_or(bool::from);
            let cur = get("Current Capacity")?.downcast::<CFNumber>()?.to_i64()?;
            let max = get("Max Capacity")?
                .downcast::<CFNumber>()?
                .to_i64()?
                .max(1);
            let state = get("Power Source State")?
                .downcast::<CFString>()?
                .to_string();
            present.then(|| BatteryReading {
                on_battery: state == "Battery Power",
                percent: (cur * 100 / max).clamp(0, 100) as u8,
            })
        })
    }
}

/// Fires `events` whenever any power source changes (percent, AC/battery). Lives on the
/// main run loop until dropped.
pub struct PowerSourceWatch {
    source: CFRunLoopSource,
    ctx: *mut async_channel::Sender<()>,
}

extern "C" fn power_changed(ctx: *mut c_void) {
    // SAFETY: ctx is the boxed sender owned by the live PowerSourceWatch.
    let tx = unsafe { &*(ctx as *const async_channel::Sender<()>) };
    let _ = tx.try_send(());
}

impl PowerSourceWatch {
    pub fn start(events: async_channel::Sender<()>) -> Result<Self, PlatformError> {
        let ctx = Box::into_raw(Box::new(events));
        // SAFETY: the callback only reads `ctx`, which outlives the source (see Drop).
        let raw = unsafe { IOPSNotificationCreateRunLoopSource(power_changed, ctx.cast()) };
        if raw.is_null() {
            // SAFETY: reclaim the box we just leaked.
            drop(unsafe { Box::from_raw(ctx) });
            return Err(PlatformError(
                "IOPSNotificationCreateRunLoopSource failed".into(),
            ));
        }
        // SAFETY: Create-rule source.
        let source = unsafe { CFRunLoopSource::wrap_under_create_rule(raw) };
        // SAFETY: kCFRunLoopCommonModes is an immutable framework constant.
        CFRunLoop::get_main().add_source(&source, unsafe { kCFRunLoopCommonModes });
        log::info!("battery guard armed");
        Ok(Self { source, ctx })
    }
}

impl Drop for PowerSourceWatch {
    fn drop(&mut self) {
        // SAFETY: as in `start`; after removal the callback can no longer fire, so the
        // sender box can be freed.
        unsafe {
            CFRunLoop::get_main().remove_source(&self.source, kCFRunLoopCommonModes);
            drop(Box::from_raw(self.ctx));
        }
        log::info!("battery guard disarmed");
    }
}
