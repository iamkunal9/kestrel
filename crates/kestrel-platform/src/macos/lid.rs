//! Closed-lid keep-awake (ADR-0066): `pmset -a disablesleep` through a narrow sudoers
//! rule installed once with an admin prompt, plus a crash watchdog. All functions block
//! (process spawns, an authorization dialog): call them off the main thread.

use crate::PlatformError;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RULE_PATH: &str = "/etc/sudoers.d/kestrel";
const PMSET: &str = "/usr/bin/pmset";
const SUDO: &str = "/usr/bin/sudo";

fn user_name() -> Result<String, PlatformError> {
    // SAFETY: getpwuid returns a pointer into static storage or null; we copy at once.
    let name = unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() {
            return Err(PlatformError("no user record".into()));
        }
        std::ffi::CStr::from_ptr((*pw).pw_name)
            .to_string_lossy()
            .into_owned()
    };
    valid_user(&name)
        .then_some(name)
        .ok_or_else(|| PlatformError("user name has unexpected characters".into()))
}

/// Only plain account names go into the sudoers line.
fn valid_user(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn rule_line(user: &str) -> String {
    format!("{user} ALL=(root) NOPASSWD: {PMSET} -a disablesleep 1, {PMSET} -a disablesleep 0")
}

/// True if `sudo -n` may run our pmset command (rule installed and current).
pub fn helper_installed() -> bool {
    Command::new(SUDO)
        .args(["-n", "-l", PMSET, "-a", "disablesleep", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Run `script` as root via the standard macOS admin dialog. `args` reach the script as
/// `$1…` (never spliced into its text).
fn run_as_admin(script: &str, args: &[&str]) -> Result<(), PlatformError> {
    // AppleScript builds `sh -c '<script>' kestrel '<arg1>' …` with `quoted form of`.
    let mut osa = Command::new("/usr/bin/osascript");
    osa.args([
        "-e",
        "on run argv",
        "-e",
        "set cmd to \"/bin/sh -c \" & quoted form of (item 1 of argv) & \" kestrel\"",
        "-e",
        "repeat with i from 2 to count of argv",
        "-e",
        "set cmd to cmd & \" \" & quoted form of (item i of argv)",
        "-e",
        "end repeat",
        "-e",
        "do shell script cmd with prompt \"Kestrel needs your permission to keep the Mac awake with the lid closed.\" with administrator privileges",
        "-e",
        "end run",
        script,
    ]);
    osa.args(args);
    let out = osa
        .stdin(Stdio::null())
        .output()
        .map_err(|e| PlatformError(format!("osascript: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("-128") {
        return Err(PlatformError("Cancelled".into()));
    }
    Err(PlatformError(format!("admin step failed: {}", err.trim())))
}

/// Install the sudoers rule (one admin prompt). Root writes the rule text itself into a
/// root-owned temp file, checks it with `visudo -c`, then moves it into place, so no
/// user-writable file is ever installed.
pub fn install_helper() -> Result<(), PlatformError> {
    let rule = rule_line(&user_name()?);
    let script = r#"set -e
umask 077
tmp=$(/usr/bin/mktemp /etc/sudoers.d/.kestrel.XXXXXX)
trap '/bin/rm -f "$tmp"' EXIT
/usr/bin/printf '%s\n' "$1" > "$tmp"
/usr/sbin/chown root:wheel "$tmp"
/bin/chmod 0440 "$tmp"
/usr/sbin/visudo -cqf "$tmp"
/bin/mv -f "$tmp" "$2"
trap - EXIT"#;
    run_as_admin(script, &[&rule, RULE_PATH])?;
    if helper_installed() {
        Ok(())
    } else {
        Err(PlatformError(
            "the rule was installed but sudo does not accept it".into(),
        ))
    }
}

/// Remove the rule and make sure sleep is allowed again (one admin prompt).
pub fn uninstall_helper() -> Result<(), PlatformError> {
    run_as_admin(
        r#"/bin/rm -f "$1"; /usr/bin/pmset -a disablesleep 0"#,
        &[RULE_PATH],
    )
}

/// `pmset -a disablesleep 1|0` through the rule.
pub fn set_sleep_disabled(on: bool) -> Result<(), PlatformError> {
    let out = Command::new(SUDO)
        .args([
            "-n",
            PMSET,
            "-a",
            "disablesleep",
            if on { "1" } else { "0" },
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| PlatformError(format!("sudo: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(PlatformError(format!(
            "pmset failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Current `SleepDisabled` flag from `pmset -g`.
pub fn sleep_disabled() -> bool {
    Command::new(PMSET)
        .arg("-g")
        .stdin(Stdio::null())
        .output()
        .map(|o| parse_sleep_disabled(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(false)
}

pub fn parse_sleep_disabled(pmset_g: &str) -> bool {
    pmset_g.lines().any(|l| {
        let mut parts = l.split_whitespace();
        parts.next() == Some("SleepDisabled") && parts.next() == Some("1")
    })
}

/// Lease file: holds the pid of the Kestrel that set `disablesleep 1`.
pub fn lease_path() -> PathBuf {
    super::data_dir().join("lid-lease")
}

/// Start time of a live process in microseconds since the epoch; `None` if it is gone.
/// Together with the pid it names one process: pids are reused (and restart from low
/// numbers after a reboot), start times are not.
fn process_start(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    // SAFETY: proc_pidinfo writes at most `size` bytes into a zeroed plain-data struct
    // and returns how many it wrote.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let n = libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
        (n == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
    }
}

/// Lease contents for this process: "<pid> <start µs>" (ADR-0070).
pub fn lease_text() -> String {
    let pid = std::process::id();
    format!("{pid} {}", process_start(pid).unwrap_or(0))
}

/// The pid in `text` if that exact process (same pid and start time) is still running.
/// Old pid-only leases, garbage and reused pids all count as dead.
pub fn lease_owner(text: &str) -> Option<u32> {
    let mut parts = text.split_whitespace();
    let pid: u32 = parts.next()?.parse().ok()?;
    let start: u64 = parts.next()?.parse().ok()?;
    (start != 0 && process_start(pid) == Some(start)).then_some(pid)
}

/// Detached watchdog: once this process exits, reset `disablesleep 0` unless a newer
/// Kestrel (another live pid in the lease) has taken over. Returns its pid.
pub fn spawn_watchdog(lease: &Path) -> Result<u32, PlatformError> {
    let script = r#"pid=$1; lease=$2
while /bin/kill -0 "$pid" 2>/dev/null; do /bin/sleep 1; done
/bin/sleep 2
owner=$(/bin/cat "$lease" 2>/dev/null); owner=${owner%% *}
if [ -n "$owner" ] && [ "$owner" != "$pid" ] && /bin/kill -0 "$owner" 2>/dev/null; then exit 0; fi
/usr/bin/sudo -n /usr/bin/pmset -a disablesleep 0
[ "$owner" = "$pid" ] && /bin/rm -f "$lease"
exit 0"#;
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("kestrel-lid-watchdog")
        .arg(std::process::id().to_string())
        .arg(lease)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|c| c.id())
        .map_err(|e| PlatformError(format!("watchdog: {e}")))
}

// ---------------------------------------------------------------- lid state (ADR-0067)

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::runloop::{
    CFRunLoop, CFRunLoopSource, CFRunLoopSourceRef, kCFRunLoopCommonModes,
};
use core_foundation::string::{CFString, CFStringRef};
use std::ffi::{CStr, c_char, c_void};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IONotificationPortCreate(main_port: u32) -> *mut c_void;
    fn IONotificationPortGetRunLoopSource(port: *mut c_void) -> CFRunLoopSourceRef;
    fn IONotificationPortDestroy(port: *mut c_void);
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IOServiceAddInterestNotification(
        port: *mut c_void,
        service: u32,
        interest: *const c_char,
        callback: extern "C" fn(*mut c_void, u32, u32, *mut c_void),
        refcon: *mut c_void,
        notification: *mut u32,
    ) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: *const c_void,
        options: u32,
    ) -> CFTypeRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

/// iokit_family_msg(sub_iokit_powermanagement, 0x100); the argument's bit 0 is "closed".
const MSG_CLAMSHELL_STATE_CHANGE: u32 = 0xE003_4100;

fn service(name: &CStr) -> Option<u32> {
    // SAFETY: IOServiceMatching returns a dictionary that IOServiceGetMatchingService
    // consumes; a zero service means not found.
    let s = unsafe { IOServiceGetMatchingService(0, IOServiceMatching(name.as_ptr())) };
    (s != 0).then_some(s)
}

fn root_domain() -> Option<u32> {
    service(c"IOPMrootDomain")
}

/// One property of an IOKit service.
pub(super) fn registry_property(name: &CStr, key: &CFString) -> Option<CFType> {
    let s = service(name)?;
    // SAFETY: Create-rule property (or null), wrapped so it is released; service released
    // after.
    unsafe {
        let v = IORegistryEntryCreateCFProperty(s, key.as_concrete_TypeRef(), std::ptr::null(), 0);
        IOObjectRelease(s);
        (!v.is_null()).then(|| CFType::wrap_under_create_rule(v))
    }
}

/// Whether the built-in lid is closed right now (false on Macs without one).
pub fn lid_closed() -> bool {
    registry_property(c"IOPMrootDomain", &CFString::new("AppleClamshellState"))
        .and_then(|v| v.downcast::<CFBoolean>())
        .is_some_and(bool::from)
}

/// Whether any display other than the built-in one is on (closed-lid with a monitor).
pub fn external_display_active() -> bool {
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    // SAFETY: the buffer holds `ids.len()` entries; `n` receives how many were written.
    unsafe {
        if CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) != 0 {
            return false;
        }
        ids[..n as usize]
            .iter()
            .any(|&d| CGDisplayIsBuiltin(d) == 0)
    }
}

/// Turn the displays off now (no admin rights needed). Blocks for one process spawn.
pub fn sleep_displays_now() -> Result<(), PlatformError> {
    let ok = Command::new(PMSET)
        .arg("displaysleepnow")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| PlatformError(format!("pmset: {e}")))?
        .success();
    ok.then_some(())
        .ok_or_else(|| PlatformError("pmset displaysleepnow failed".into()))
}

/// Sends `true` when the lid closes and `false` when it opens, from IOKit's power
/// management notifications on the main run loop. Stops on drop.
pub struct LidWatch {
    port: *mut c_void,
    notifier: u32,
    source: CFRunLoopSource,
    ctx: *mut async_channel::Sender<bool>,
}

extern "C" fn lid_message(ctx: *mut c_void, _service: u32, msg: u32, arg: *mut c_void) {
    if msg != MSG_CLAMSHELL_STATE_CHANGE {
        return;
    }
    // SAFETY: ctx is the boxed sender owned by the live LidWatch.
    let tx = unsafe { &*(ctx as *const async_channel::Sender<bool>) };
    let _ = tx.try_send(arg as usize & 1 != 0);
}

impl LidWatch {
    pub fn start(events: async_channel::Sender<bool>) -> Result<Self, PlatformError> {
        let root = root_domain().ok_or_else(|| PlatformError("no IOPMrootDomain".into()))?;
        // SAFETY: standard IOKit notification setup; every failure path releases what was
        // created, and the context box outlives the source (see Drop).
        unsafe {
            let port = IONotificationPortCreate(0);
            if port.is_null() {
                IOObjectRelease(root);
                return Err(PlatformError("IONotificationPortCreate failed".into()));
            }
            let ctx = Box::into_raw(Box::new(events));
            let mut notifier = 0u32;
            let rc = IOServiceAddInterestNotification(
                port,
                root,
                c"IOGeneralInterest".as_ptr(),
                lid_message,
                ctx.cast(),
                &mut notifier,
            );
            IOObjectRelease(root);
            if rc != 0 {
                IONotificationPortDestroy(port);
                drop(Box::from_raw(ctx));
                return Err(PlatformError(format!("lid watch failed: {rc:#x}")));
            }
            // Get-rule source owned by the port.
            let source =
                CFRunLoopSource::wrap_under_get_rule(IONotificationPortGetRunLoopSource(port));
            CFRunLoop::get_main().add_source(&source, kCFRunLoopCommonModes);
            Ok(Self {
                port,
                notifier,
                source,
                ctx,
            })
        }
    }
}

impl Drop for LidWatch {
    fn drop(&mut self) {
        // SAFETY: as in `start`; once the source is removed and the port destroyed the
        // callback cannot fire, so the sender box can be freed.
        unsafe {
            CFRunLoop::get_main().remove_source(&self.source, kCFRunLoopCommonModes);
            IOObjectRelease(self.notifier);
            IONotificationPortDestroy(self.port);
            drop(Box::from_raw(self.ctx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_are_checked() {
        assert!(valid_user("kunal"));
        assert!(valid_user("first.last_2"));
        assert!(!valid_user(""));
        assert!(!valid_user("-x"));
        assert!(!valid_user("a b"));
        assert!(!valid_user("a\nALL ALL=(ALL) ALL"));
        assert!(!valid_user("a,b"));
    }

    #[test]
    fn rule_is_exactly_two_commands() {
        assert_eq!(
            rule_line("kunal"),
            "kunal ALL=(root) NOPASSWD: /usr/bin/pmset -a disablesleep 1, /usr/bin/pmset -a disablesleep 0"
        );
    }

    #[test]
    fn parses_pmset_flag() {
        assert!(parse_sleep_disabled(" SleepDisabled\t\t1\n sleep 1"));
        assert!(!parse_sleep_disabled(" SleepDisabled\t\t0\n"));
        assert!(!parse_sleep_disabled(
            " sleep 1 (sleep prevented by powerd)\n"
        ));
    }

    /// The sudoers line must pass visudo (no root needed for -c on a user file).
    #[test]
    fn rule_passes_visudo() {
        let dir = std::env::temp_dir().join(format!("kestrel-visudo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("rule");
        std::fs::write(&f, format!("{}\n", rule_line("kunal"))).unwrap();
        let out = Command::new("/usr/sbin/visudo")
            .arg("-cf")
            .arg(&f)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("parsed OK"),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn lid_state_reads_without_panicking() {
        // Open or closed, the query must succeed quietly; desktops report open.
        let _ = lid_closed();
        let _ = external_display_active();
        let (tx, _rx) = async_channel::unbounded();
        drop(LidWatch::start(tx).expect("lid watch"));
    }

    #[test]
    fn lease_names_one_process() {
        let me = std::process::id();
        assert_eq!(lease_owner(&lease_text()), Some(me));
        // Same pid, different start time: a reused pid is not the owner.
        let start = process_start(me).unwrap();
        assert_eq!(lease_owner(&format!("{me} {}", start + 1)), None);
        // Old pid-only format, garbage, and a pid that does not exist.
        assert_eq!(lease_owner(&me.to_string()), None);
        assert_eq!(lease_owner("not a lease"), None);
        assert_eq!(lease_owner(&format!("{} {start}", i32::MAX)), None);
    }
}
