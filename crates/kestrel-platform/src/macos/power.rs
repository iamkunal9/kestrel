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
