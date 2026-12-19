//! Hold-fn detection via an active CGEventTap on flagsChanged (needs Accessibility; ADR-0016).
//! While fn is held, Esc is reported as a cancel. The callback only forwards to a channel.

use crate::{FnKeyEvent, PlatformError};
use std::ffi::c_void;

type CGEventTapCallBack =
    unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(
        alloc: *const c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRemoveSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRelease(cf: *const c_void);
    static kCFRunLoopCommonModes: *const c_void;
}

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const OPTION_DEFAULT: u32 = 0;
const FLAGS_CHANGED: u32 = 12;
const KEY_DOWN: u32 = 10;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
const FLAG_FN: u64 = 1 << 23;
const FIELD_KEYCODE: u32 = 9;
const KEY_ESCAPE: i64 = 53;

struct Ctx {
    tx: async_channel::Sender<FnKeyEvent>,
    down: bool,
    port: *mut c_void,
}

unsafe extern "C" fn callback(
    _proxy: *mut c_void,
    ty: u32,
    event: *mut c_void,
    user: *mut c_void,
) -> *mut c_void {
    // SAFETY: `user` is the boxed Ctx owned by FnTap, alive while the tap exists.
    let ctx = unsafe { &mut *(user as *mut Ctx) };
    match ty {
        TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER => unsafe {
            CGEventTapEnable(ctx.port, true)
        },
        FLAGS_CHANGED => {
            let down = unsafe { CGEventGetFlags(event) } & FLAG_FN != 0;
            if down != ctx.down {
                ctx.down = down;
                let _ = ctx.tx.try_send(if down {
                    FnKeyEvent::Down
                } else {
                    FnKeyEvent::Up
                });
            }
        }
        KEY_DOWN if ctx.down => {
            let code = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) };
            let _ = ctx.tx.try_send(if code == KEY_ESCAPE {
                FnKeyEvent::Cancel
            } else {
                FnKeyEvent::Chord
            });
        }
        _ => {}
    }
    event
}

pub struct FnTap {
    port: *mut c_void,
    source: *mut c_void,
    _ctx: Box<Ctx>,
}

impl FnTap {
    pub fn start(tx: async_channel::Sender<FnKeyEvent>) -> Result<Self, PlatformError> {
        let mut ctx = Box::new(Ctx {
            tx,
            down: false,
            port: std::ptr::null_mut(),
        });
        let mask = (1u64 << FLAGS_CHANGED) | (1u64 << KEY_DOWN);
        // SAFETY: ctx is boxed (stable address) and outlives the tap (dropped after invalidation).
        let port = unsafe {
            CGEventTapCreate(
                SESSION_TAP,
                HEAD_INSERT,
                OPTION_DEFAULT,
                mask,
                callback,
                (&mut *ctx as *mut Ctx).cast(),
            )
        };
        if port.is_null() {
            return Err(PlatformError(
                "event tap refused: grant Accessibility to Kestrel".into(),
            ));
        }
        ctx.port = port;
        // SAFETY: valid port; source added to the main run loop in common modes.
        let source = unsafe {
            let src = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
            CFRunLoopAddSource(CFRunLoopGetMain(), src, kCFRunLoopCommonModes);
            CGEventTapEnable(port, true);
            src
        };
        Ok(Self {
            port,
            source,
            _ctx: ctx,
        })
    }
}

impl Drop for FnTap {
    fn drop(&mut self) {
        // SAFETY: tear down in reverse order of creation.
        unsafe {
            CGEventTapEnable(self.port, false);
            CFRunLoopRemoveSource(CFRunLoopGetMain(), self.source, kCFRunLoopCommonModes);
            CFMachPortInvalidate(self.port);
            CFRelease(self.source);
            CFRelease(self.port);
        }
    }
}
