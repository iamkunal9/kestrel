//! Launch at login via `SMAppService.mainAppService` (macOS 13+; ADR-0037).
//! Works only from a signed `.app` bundle; a bare `cargo run` binary reports `Unavailable`.

use crate::{LoginItemStatus, PlatformError};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// Bundle identifier of the running app, if it was launched from a bundle.
pub fn bundle_id() -> Option<String> {
    let cls = AnyClass::get(c"NSBundle")?;
    // SAFETY: +[NSBundle mainBundle] and -bundleIdentifier are plain getters.
    let bundle: Option<Retained<AnyObject>> = unsafe { msg_send![cls, mainBundle] };
    let id: Option<Retained<NSString>> = unsafe { msg_send![&*bundle?, bundleIdentifier] };
    id.map(|s| s.to_string())
}

pub fn status() -> LoginItemStatus {
    if bundle_id().is_none() {
        return LoginItemStatus::Unavailable;
    }
    // SAFETY: class method with no arguments; `status` is a getter.
    let s = unsafe { SMAppService::mainAppService().status() };
    match s {
        SMAppServiceStatus::Enabled => LoginItemStatus::Enabled,
        SMAppServiceStatus::RequiresApproval => LoginItemStatus::RequiresApproval,
        // A main app that was never registered (or whose registration was removed)
        // can report NotFound; registering is still possible, and any failure is
        // surfaced by `set`.
        SMAppServiceStatus::NotRegistered | SMAppServiceStatus::NotFound => {
            LoginItemStatus::Disabled
        }
        other => {
            log::warn!("login item: unexpected SMAppService status {}", other.0);
            LoginItemStatus::Unavailable
        }
    }
}

pub fn set(enabled: bool) -> Result<(), PlatformError> {
    if bundle_id().is_none() {
        return Err(PlatformError(
            "Launch at login needs the signed Kestrel.app (scripts/bundle.sh)".into(),
        ));
    }
    // SAFETY: documented SMAppService calls on the main app service.
    let result = unsafe {
        let svc = SMAppService::mainAppService();
        if enabled {
            svc.registerAndReturnError()
        } else {
            svc.unregisterAndReturnError()
        }
    };
    result.map_err(|e| {
        let msg = e.localizedDescription().to_string();
        log::warn!("login item ({enabled}): {msg} (code {})", e.code());
        PlatformError(msg)
    })
}

pub fn open_settings() {
    // SAFETY: class method with no arguments.
    unsafe { SMAppService::openSystemSettingsLoginItems() };
}
