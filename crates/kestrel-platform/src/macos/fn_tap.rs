//! Hold-fn detection via a CGEventTap on flagsChanged (ADR-0016, ADR-0041).
//!
//! The tap runs on its own thread with its own CFRunLoop, so a busy UI thread can never
//! delay it (or, for an active tap, the user's typing). It is listen-only when Input
//! Monitoring is granted; with only Accessibility it falls back to an active tap that
//! passes every event through unchanged. While fn is held, Esc is reported as a cancel.
//! The callback only updates a tiny state machine and `try_send`s.
//!
//! If the system disables the tap and the grant it runs on is gone (permission revoked),
//! the tap is invalidated instead of re-enabled: the thread exits and the event channel
//! closes, which tells the owner to drop the monitor (ADR-0058).

use crate::{FnKeyEvent, PlatformError};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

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
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGPreflightListenEventAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(
        alloc: *const c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRemoveSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: bool) -> i32;
    fn CFRunLoopStop(rl: *mut c_void);
    fn CFRunLoopWakeUp(rl: *mut c_void);
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    static kCFRunLoopDefaultMode: *const c_void;
}

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const OPTION_ACTIVE: u32 = 0;
const OPTION_LISTEN_ONLY: u32 = 1;
const FLAGS_CHANGED: u32 = 12;
const KEY_DOWN: u32 = 10;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
const FLAG_FN: u64 = 1 << 23;
const FIELD_KEYCODE: u32 = 9;
const KEY_ESCAPE: i64 = 53;
/// kCGEventSourceStateCombinedSessionState.
const COMBINED_SESSION: i32 = 0;
/// kCFRunLoopRunFinished: no sources left (the port was invalidated).
const RUN_FINISHED: i32 = 1;

/// Whether fn/Globe is held right now, from the session's combined modifier state.
/// Needs no permission; used to resync after a missed event and by the dictation watchdog.
pub fn fn_held() -> bool {
    // SAFETY: plain query of the session's modifier state.
    unsafe { CGEventSourceFlagsState(COMBINED_SESSION) & FLAG_FN != 0 }
}

/// The tap's state machine, free of FFI so it can be tested.
#[derive(Debug, Default)]
pub(crate) struct FnState {
    down: bool,
}

impl FnState {
    /// A flagsChanged event with the fn bit `fn_down`.
    pub(crate) fn flags(&mut self, fn_down: bool) -> Option<FnKeyEvent> {
        if fn_down == self.down {
            return None;
        }
        self.down = fn_down;
        Some(if fn_down {
            FnKeyEvent::Down
        } else {
            FnKeyEvent::Up
        })
    }

    /// A keyDown event: only interesting while fn is held.
    pub(crate) fn key_down(&self, keycode: i64) -> Option<FnKeyEvent> {
        self.down.then_some(if keycode == KEY_ESCAPE {
            FnKeyEvent::Cancel
        } else {
            FnKeyEvent::Chord
        })
    }

    /// The tap was re-enabled after being disabled: events may have been missed. Adopt
    /// the real fn state and report a release that happened meanwhile (never a press: a
    /// spurious start is worse than a missed one).
    pub(crate) fn resync(&mut self, fn_down: bool) -> Option<FnKeyEvent> {
        let was = std::mem::replace(&mut self.down, fn_down);
        (was && !fn_down).then_some(FnKeyEvent::Up)
    }
}

struct Ctx {
    tx: async_channel::Sender<FnKeyEvent>,
    state: FnState,
    port: *mut c_void,
    listen_only: bool,
}

/// After the system disabled the tap: re-enable it only while the grant it was created
/// with still holds. An active tap (Accessibility) must never be put back into the event
/// path once Accessibility is revoked; a listen-only tap needs Input Monitoring.
pub(crate) fn may_reenable(listen_only: bool, listen_granted: bool, ax_granted: bool) -> bool {
    if listen_only {
        listen_granted
    } else {
        ax_granted
    }
}

/// Live check of the grant the tap runs on (one TCC query; only on a disable event).
fn still_trusted(listen_only: bool) -> bool {
    // SAFETY: argument-free TCC queries.
    unsafe {
        if listen_only {
            may_reenable(true, CGPreflightListenEventAccess(), false)
        } else {
            may_reenable(false, false, AXIsProcessTrusted())
        }
    }
}

unsafe extern "C" fn callback(
    _proxy: *mut c_void,
    ty: u32,
    event: *mut c_void,
    user: *mut c_void,
) -> *mut c_void {
    // SAFETY: `user` is the Ctx leaked by `run`; it is freed on the same (tap) thread only
    // after the run loop has exited, so no callback can observe it afterwards.
    let ctx = unsafe { &mut *(user as *mut Ctx) };
    let out = match ty {
        TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER => {
            if still_trusted(ctx.listen_only) {
                // SAFETY: the port is live while the run loop runs.
                unsafe { CGEventTapEnable(ctx.port, true) };
            } else {
                // Permission revoked: take the tap out of the event path for good.
                // Invalidating removes the run loop's only source, so `run` returns
                // RUN_FINISHED, tears down and drops the sender (the owner sees the
                // channel close).
                // SAFETY: the port is live while the run loop runs (the owner and the
                // thread each hold a reference); invalidation is idempotent.
                unsafe { CFMachPortInvalidate(ctx.port) };
            }
            ctx.state.resync(fn_held())
        }
        // SAFETY: `event` is a valid CGEventRef for these event types.
        FLAGS_CHANGED => ctx
            .state
            .flags(unsafe { CGEventGetFlags(event) } & FLAG_FN != 0),
        KEY_DOWN => ctx
            .state
            .key_down(unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) }),
        _ => None,
    };
    if let Some(e) = out {
        let _ = ctx.tx.try_send(e);
    }
    event
}

/// Raw CF handles handed back to the owner thread (pointers are only used for
/// thread-safe CF calls there). Both carry a +1 reference owned by `FnTap`, released in
/// its `Drop` after the thread has been joined, so they outlive the tap thread even when
/// it exits on its own (port invalidated by a revoked permission).
struct Handles {
    port: usize,
    run_loop: usize,
    listen_only: bool,
}

pub struct FnTap {
    port: usize,
    run_loop: usize,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    listen_only: bool,
}

impl FnTap {
    pub fn start(tx: async_channel::Sender<FnKeyEvent>) -> Result<Self, PlatformError> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let thread = std::thread::Builder::new()
            .name("kestrel-fn-tap".into())
            .spawn(move || run(tx, ready_tx, &stop_thread))
            .map_err(|e| PlatformError(format!("fn tap thread: {e}")))?;
        match ready_rx.recv() {
            Ok(Ok(h)) => Ok(Self {
                port: h.port,
                run_loop: h.run_loop,
                stop,
                thread: Some(thread),
                listen_only: h.listen_only,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(PlatformError("fn tap thread exited".into())),
        }
    }

    /// True for the preferred listen-only tap; false for the active fallback.
    pub fn listen_only(&self) -> bool {
        self.listen_only
    }
}

fn run(
    tx: async_channel::Sender<FnKeyEvent>,
    ready: std::sync::mpsc::Sender<Result<Handles, PlatformError>>,
    stop: &AtomicBool,
) {
    // SAFETY: argument-free TCC queries.
    let (listen, ax) = unsafe { (CGPreflightListenEventAccess(), AXIsProcessTrusted()) };
    let options = if listen {
        OPTION_LISTEN_ONLY
    } else if ax {
        OPTION_ACTIVE
    } else {
        let _ = ready.send(Err(PlatformError(
            "fn key tap refused: grant Input Monitoring (or Accessibility) to Kestrel".into(),
        )));
        return;
    };
    let ctx = Box::into_raw(Box::new(Ctx {
        tx,
        state: FnState::default(),
        port: std::ptr::null_mut(),
        listen_only: options == OPTION_LISTEN_ONLY,
    }));
    let mask = (1u64 << FLAGS_CHANGED) | (1u64 << KEY_DOWN);
    // SAFETY: ctx stays valid until freed below, after the tap is invalidated and the run
    // loop has exited.
    let port = unsafe {
        CGEventTapCreate(
            SESSION_TAP,
            HEAD_INSERT,
            options,
            mask,
            callback,
            ctx.cast(),
        )
    };
    if port.is_null() {
        // SAFETY: never shared with a tap.
        drop(unsafe { Box::from_raw(ctx) });
        let _ = ready.send(Err(PlatformError(
            "fn key tap refused: grant Input Monitoring (or Accessibility) to Kestrel".into(),
        )));
        return;
    }
    // SAFETY: valid port from CGEventTapCreate (+1, owned by this thread).
    let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0) };
    if source.is_null() {
        // SAFETY: the tap was never added to a run loop; drop our only reference, then the
        // context no callback can reach any more.
        unsafe {
            CFMachPortInvalidate(port);
            CFRelease(port);
            drop(Box::from_raw(ctx));
        }
        let _ = ready.send(Err(PlatformError("fn key tap: no run loop source".into())));
        return;
    }
    // SAFETY: valid port, source and this thread's run loop. The port and the run loop are
    // each retained once more for the owner (released in `FnTap::drop` after the join), so
    // the owner's `CFMachPortInvalidate` never touches a freed port.
    let rl = unsafe {
        (*ctx).port = port;
        let rl = CFRunLoopGetCurrent();
        CFRetain(rl);
        CFRetain(port);
        CFRunLoopAddSource(rl, source, kCFRunLoopDefaultMode);
        CGEventTapEnable(port, true);
        rl
    };
    let _ = ready.send(Ok(Handles {
        port: port as usize,
        run_loop: rl as usize,
        listen_only: options == OPTION_LISTEN_ONLY,
    }));
    while !stop.load(Ordering::Acquire) {
        // SAFETY: running this thread's own run loop.
        let r = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0e10, false) };
        if r == RUN_FINISHED {
            break;
        }
    }
    // SAFETY: tear down on the owning thread in reverse order; invalidate is idempotent.
    // These releases drop only this thread's references; the owner keeps its own.
    unsafe {
        CGEventTapEnable(port, false);
        CFRunLoopRemoveSource(rl, source, kCFRunLoopDefaultMode);
        CFMachPortInvalidate(port);
        CFRelease(source);
        CFRelease(port);
        drop(Box::from_raw(ctx));
    }
}

impl Drop for FnTap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // SAFETY: CFMachPortInvalidate / CFRunLoopStop / CFRunLoopWakeUp are thread-safe,
        // and both objects are kept alive by the owner's reference taken in `run`, even if
        // the thread has already exited and released its own. Invalidating removes the
        // only source, so the run loop also exits if it had not started running yet.
        unsafe {
            CFMachPortInvalidate(self.port as *mut c_void);
            CFRunLoopStop(self.run_loop as *mut c_void);
            CFRunLoopWakeUp(self.run_loop as *mut c_void);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // SAFETY: the owner's references, retained in `run`; the thread no longer runs.
        unsafe {
            CFRelease(self.port as *const c_void);
            CFRelease(self.run_loop as *const c_void);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_release_and_chords() {
        let mut s = FnState::default();
        assert_eq!(s.key_down(KEY_ESCAPE), None, "Esc without fn is ignored");
        assert_eq!(s.flags(true), Some(FnKeyEvent::Down));
        assert_eq!(s.flags(true), None, "other modifier changed, fn still held");
        assert_eq!(s.key_down(KEY_ESCAPE), Some(FnKeyEvent::Cancel));
        assert_eq!(s.key_down(96), Some(FnKeyEvent::Chord));
        assert_eq!(s.flags(false), Some(FnKeyEvent::Up));
        assert_eq!(s.flags(false), None);
    }

    #[test]
    fn resync_reports_a_missed_release() {
        let mut s = FnState::default();
        s.flags(true);
        // Tap disabled; fn released meanwhile; tap re-enabled.
        assert_eq!(s.resync(false), Some(FnKeyEvent::Up));
        assert_eq!(s.flags(false), None, "no duplicate Up afterwards");
    }

    #[test]
    fn resync_never_invents_a_press() {
        let mut s = FnState::default();
        assert_eq!(s.resync(true), None);
        // The state follows reality, so the eventual release is still reported.
        assert_eq!(s.flags(false), Some(FnKeyEvent::Up));
        let mut held = FnState::default();
        held.flags(true);
        assert_eq!(held.resync(true), None, "still held: nothing missed");
    }

    #[test]
    fn start_and_drop_never_hang() {
        // Without a grant this exercises the refusal path; with one, the run loop
        // thread's teardown. Either way it must return promptly.
        let (tx, _rx) = async_channel::unbounded();
        if let Ok(tap) = FnTap::start(tx) {
            drop(tap);
        }
    }

    /// Regression for the owner/thread port lifetime (ADR-0058): start and drop many times,
    /// with drops racing the thread's own teardown at different points. Without a grant
    /// (CI, a fresh terminal) only the refusal path runs, which is still checked to return
    /// promptly; with Input Monitoring or Accessibility granted to the test runner this
    /// exercises `Drop` invalidating the port concurrently with `run` releasing its
    /// reference, which used to touch a freed CFMachPort.
    #[test]
    fn repeated_start_and_drop_is_sound() {
        for i in 0..40 {
            let (tx, rx) = async_channel::unbounded();
            match FnTap::start(tx) {
                Ok(tap) => {
                    if i % 2 == 0 {
                        std::thread::yield_now();
                    }
                    drop(tap);
                    assert!(rx.is_closed(), "the tap thread dropped its sender");
                }
                Err(_) => return, // no grant: nothing more to exercise
            }
        }
    }

    #[test]
    fn reenables_only_with_the_grant_the_tap_runs_on() {
        // Listen-only tap: needs Input Monitoring; Accessibility does not count.
        assert!(may_reenable(true, true, false));
        assert!(!may_reenable(true, false, true));
        // Active fallback: needs Accessibility, even if Input Monitoring appeared.
        assert!(may_reenable(false, false, true));
        assert!(!may_reenable(false, true, false));
        assert!(!may_reenable(false, false, false));
    }

    #[test]
    fn fn_state_query_does_not_crash() {
        let _ = fn_held();
    }
}
