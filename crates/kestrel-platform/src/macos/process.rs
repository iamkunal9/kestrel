//! Helper-process scheduling (ADR-0073).

/// `<sys/resource.h>`: `PRIO_DARWIN_PROCESS` with `PRIO_DARWIN_BG` puts the process in
/// the background band (low CPU priority, throttled I/O), as `taskpolicy -b` does.
const PRIO_DARWIN_PROCESS: libc::c_int = 4;
const PRIO_DARWIN_BG: libc::c_int = 0x1000;

pub fn enter_background() -> bool {
    // SAFETY: plain syscall on the calling process (who = 0).
    unsafe { libc::setpriority(PRIO_DARWIN_PROCESS, 0, PRIO_DARWIN_BG) == 0 }
}
