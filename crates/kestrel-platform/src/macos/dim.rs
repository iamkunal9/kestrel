//! Dim the built-in screen and switch the keyboard light off while keeping the display
//! awake (ADR-0078). macOS has no public API for either, so both go through private
//! frameworks looked up at run time: if a symbol is gone, dimming reports an error and
//! the screen simply stays lit.

use crate::PlatformError;
use block2::RcBlock;
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{class, msg_send, sel};
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::NonNull;
use std::sync::OnceLock;

/// First argument of the helper that restores the screen if Kestrel dies while dimmed.
const HELPER_FLAG: &str = "--restore-screen";
/// A screen this far above the dimmed level was brightened by hand.
const BRIGHTENED: f32 = 0.02;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

// ---------------------------------------------------------------- screen

type GetBrightness = unsafe extern "C" fn(u32, *mut f32) -> i32;
type SetBrightness = unsafe extern "C" fn(u32, f32) -> i32;

type GetAuto = unsafe extern "C" fn(u32, *mut u8) -> i32;
type SetAuto = unsafe extern "C" fn(u32, u8) -> i32;

struct DisplayServices {
    get: GetBrightness,
    set: SetBrightness,
    /// "Automatically adjust brightness".
    auto: Option<(GetAuto, SetAuto)>,
}

fn open(path: &CStr) -> *mut c_void {
    // SAFETY: plain dlopen of a system framework; never closed.
    unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) }
}

fn display_services() -> Option<&'static DisplayServices> {
    static API: OnceLock<Option<DisplayServices>> = OnceLock::new();
    API.get_or_init(|| {
        let h =
            open(c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices");
        if h.is_null() {
            return None;
        }
        // SAFETY: the symbols have had these signatures since macOS 10.13; a missing one is
        // null, which turns the feature (or only its "auto" part) off.
        unsafe {
            let get = libc::dlsym(h, c"DisplayServicesGetBrightness".as_ptr());
            let set = libc::dlsym(h, c"DisplayServicesSetBrightness".as_ptr());
            if get.is_null() || set.is_null() {
                return None;
            }
            let get_auto = libc::dlsym(
                h,
                c"DisplayServicesAmbientLightCompensationEnabled".as_ptr(),
            );
            let set_auto =
                libc::dlsym(h, c"DisplayServicesEnableAmbientLightCompensation".as_ptr());
            Some(DisplayServices {
                auto: (!get_auto.is_null() && !set_auto.is_null()).then(|| {
                    (
                        std::mem::transmute::<*mut c_void, GetAuto>(get_auto),
                        std::mem::transmute::<*mut c_void, SetAuto>(set_auto),
                    )
                }),
                get: std::mem::transmute::<*mut c_void, GetBrightness>(get),
                set: std::mem::transmute::<*mut c_void, SetBrightness>(set),
            })
        }
    })
    .as_ref()
}

/// The built-in screen, also while the lid is closed (it stays online).
fn builtin_display() -> Option<u32> {
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    // SAFETY: the buffer holds `ids.len()` entries; `n` receives how many were written.
    unsafe {
        if CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) != 0 {
            return None;
        }
        ids[..n as usize]
            .iter()
            .copied()
            .find(|&d| CGDisplayIsBuiltin(d) != 0)
    }
}

fn screen_level() -> Option<f32> {
    let (api, id) = (display_services()?, builtin_display()?);
    let mut level = 0f32;
    // SAFETY: `level` is a valid out pointer for the call.
    let rc = unsafe { (api.get)(id, &mut level) };
    (rc == 0 && (0.0..=1.0).contains(&level)).then_some(level)
}

fn set_screen_level(level: f32) -> bool {
    let (Some(api), Some(id)) = (display_services(), builtin_display()) else {
        return false;
    };
    // SAFETY: plain call with an online display id.
    unsafe { (api.set)(id, level.clamp(0., 1.)) == 0 }
}

/// Whether macOS adjusts the screen to the room's light; `None` if it can't tell.
fn screen_auto() -> Option<bool> {
    let ((get, _), id) = (display_services()?.auto?, builtin_display()?);
    let mut on = 0u8;
    // SAFETY: `on` is a valid out pointer for the call.
    (unsafe { get(id, &mut on) } == 0).then_some(on != 0)
}

fn set_screen_auto(on: bool) {
    if let (Some((_, set)), Some(id)) = (display_services().and_then(|d| d.auto), builtin_display())
    {
        // SAFETY: plain call with an online display id.
        unsafe { set(id, u8::from(on)) };
    }
}

/// Whether this Mac has a built-in screen whose brightness we can read.
pub fn supported() -> bool {
    screen_level().is_some()
}

// ---------------------------------------------------------------- keyboard light

struct Keyboard {
    client: Retained<AnyObject>,
    id: u64,
}

impl Keyboard {
    /// The first built-in keyboard light, `None` without one or if the API changed.
    fn find() -> Option<Self> {
        let h = open(c"/System/Library/PrivateFrameworks/CoreBrightness.framework/CoreBrightness");
        if h.is_null() {
            return None;
        }
        let class = AnyClass::get(c"KeyboardBrightnessClient")?;
        // SAFETY: every selector is checked before use; the ids are an NSArray of NSNumber
        // returned with +1 ("copy").
        unsafe {
            let client: Retained<AnyObject> = msg_send![class, new];
            for s in [
                sel!(copyKeyboardBacklightIDs),
                sel!(brightnessForKeyboard:),
                sel!(setBrightness:forKeyboard:),
                sel!(isAutoBrightnessEnabledForKeyboard:),
                sel!(enableAutoBrightness:forKeyboard:),
            ] {
                class.instance_method(s)?;
            }
            let ids: Option<Retained<AnyObject>> = msg_send![&*client, copyKeyboardBacklightIDs];
            let first: Option<Retained<AnyObject>> = msg_send![&*ids?, firstObject];
            let id: u64 = msg_send![&*first?, unsignedLongLongValue];
            Some(Self { client, id })
        }
    }

    fn level(&self) -> f32 {
        // SAFETY: selector checked in `find`.
        unsafe { msg_send![&*self.client, brightnessForKeyboard: self.id] }
    }
    fn set_level(&self, level: f32) {
        // SAFETY: selector checked in `find`.
        let _: bool =
            unsafe { msg_send![&*self.client, setBrightness: level, forKeyboard: self.id] };
    }
    fn auto(&self) -> bool {
        // SAFETY: selector checked in `find`.
        unsafe { msg_send![&*self.client, isAutoBrightnessEnabledForKeyboard: self.id] }
    }
    fn set_auto(&self, on: bool) {
        // SAFETY: selector checked in `find`.
        let _: bool =
            unsafe { msg_send![&*self.client, enableAutoBrightness: on, forKeyboard: self.id] };
    }
}

// ---------------------------------------------------------------- saved levels

/// What to put back. Written to disk before anything is dimmed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Saved {
    screen: f32,
    /// "Automatically adjust brightness" was on, so it was switched off.
    screen_auto: bool,
    /// Level and "adjust automatically".
    keyboard: Option<(f32, bool)>,
}

fn saved_path() -> PathBuf {
    super::data_dir().join("screen-dim")
}

fn write_saved(s: &Saved) -> String {
    match s.keyboard {
        Some((level, auto)) => format!("{} {} {level} {auto}", s.screen, s.screen_auto),
        None => format!("{} {}", s.screen, s.screen_auto),
    }
}

fn parse_saved(text: &str) -> Option<Saved> {
    let level = |t: &str| t.parse::<f32>().ok().filter(|l| (0.0..=1.0).contains(l));
    let mut parts = text.split_whitespace();
    let screen = level(parts.next()?)?;
    let screen_auto = parts.next()?.parse().ok()?;
    let keyboard = match (parts.next(), parts.next()) {
        (Some(l), Some(auto)) => level(l).zip(auto.parse().ok()),
        _ => None,
    };
    Some(Saved {
        screen,
        screen_auto,
        keyboard,
    })
}

/// Always puts the user's own levels back, whatever happened to them while dimmed.
fn apply_saved(s: &Saved) {
    // Automatic first: switching it on makes macOS pick a level of its own, and the level
    // set after that is taken as the user's choice.
    if s.screen_auto {
        set_screen_auto(true);
    }
    if !set_screen_level(s.screen) {
        log::warn!("dim: could not restore the screen brightness");
    }
    if let (Some((level, auto)), Some(k)) = (s.keyboard, Keyboard::find()) {
        k.set_level(level);
        k.set_auto(auto);
    }
}

/// Put back levels left on disk by a Kestrel that died while the screen was dimmed.
pub fn restore_leftover() -> bool {
    restore_file(&saved_path())
}

fn restore_file(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    if let Some(s) = parse_saved(&text) {
        apply_saved(&s);
    }
    let _ = std::fs::remove_file(path);
    true
}

// ---------------------------------------------------------------- the dimmed state

/// The screen is dimmed and the keyboard light off while this lives; dropping it puts
/// both back.
pub struct Dimmed {
    saved: Saved,
    level: f32,
    helper: Option<Child>,
}

impl Dimmed {
    pub fn start(level: f32) -> Result<Self, PlatformError> {
        let screen = screen_level()
            .ok_or_else(|| PlatformError("this Mac's screen brightness can't be set".into()))?;
        let keyboard = Keyboard::find()
            .filter(|k| keyboard_level_is_the_users(super::lid::lid_closed(), k.level()));
        let saved = Saved {
            screen,
            screen_auto: screen_auto() == Some(true),
            keyboard: keyboard.as_ref().map(|k| (k.level(), k.auto())),
        };
        let path = saved_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // No record, no dimming: a dark screen must always be recoverable.
        std::fs::write(&path, write_saved(&saved))
            .map_err(|e| PlatformError(format!("dim: {e}")))?;
        let helper = spawn_helper()
            .map_err(|e| log::warn!("dim: no crash helper: {e}"))
            .ok();
        // Already darker than that: leave the screen, still turn the keyboard light off.
        let level = level.min(screen);
        let dimmed = Self {
            saved,
            level,
            helper,
        };
        // Before the level: macOS would raise the dimmed screen when the room gets lighter,
        // and would learn the dimmed level as the user's preference.
        if saved.screen_auto {
            set_screen_auto(false);
        }
        if !set_screen_level(level) {
            return Err(PlatformError("the screen brightness did not change".into()));
        }
        if let Some(k) = keyboard {
            // Automatic adjustment would light the keys again in a dark room.
            k.set_auto(false);
            k.set_level(0.);
        }
        Ok(dimmed)
    }

    /// Go darker or lighter without losing the levels to put back.
    pub fn set_level(&mut self, level: f32) {
        self.level = level.min(self.saved.screen);
        set_screen_level(self.level);
    }

    /// Someone turned the brightness up, which the event monitors do not see for every
    /// keyboard. Says no while macOS adjusts the screen by itself.
    pub fn brightened(&self) -> bool {
        screen_level().is_some_and(|now| now > self.level + BRIGHTENED)
            && screen_auto() != Some(true)
    }
}

impl Drop for Dimmed {
    fn drop(&mut self) {
        // Already this dark when we started, for example dimmed by a second Kestrel (the
        // dev build runs next to the official one): there is no level of the user's to put
        // back, and doing it would undo the other one's restore.
        if self.saved.screen > self.level + 0.005 {
            apply_saved(&self.saved);
        } else {
            log::info!("dim: the screen was dark already, left as it is");
        }
        let _ = std::fs::remove_file(saved_path());
        if let Some(mut h) = self.helper.take() {
            let _ = h.kill();
            let _ = h.wait();
        }
    }
}

/// macOS switches the keys off by itself when the lid closes, and then reports level 0.
/// Saving that and putting it back later would leave the keyboard dark for good, so a
/// keyboard that is off already is left to macOS.
fn keyboard_level_is_the_users(lid_closed: bool, level: f32) -> bool {
    !lid_closed && level > 0.
}

fn spawn_helper() -> std::io::Result<Child> {
    Command::new(std::env::current_exe()?)
        .arg(HELPER_FLAG)
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// `kestrel --restore-screen <pid>`: sleep in the kernel until that Kestrel exits, then
/// put the brightness back if it could not. `None` when this is a normal launch.
pub fn helper_main_if_requested() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(HELPER_FLAG) {
        return None;
    }
    let Some(pid) = args.next().and_then(|p| p.parse::<i32>().ok()) else {
        return Some(2);
    };
    wait_for_exit(pid);
    restore_leftover();
    Some(0)
}

fn wait_for_exit(pid: i32) {
    // SAFETY: kqueue with one NOTE_EXIT filter; kevent copies the structs. Registering a
    // pid that is already gone fails with ESRCH and returns at once.
    unsafe {
        let kq = libc::kqueue();
        if kq < 0 {
            return;
        }
        let change = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let mut out = change;
        while libc::kevent(kq, &change, 1, &mut out, 1, std::ptr::null()) < 0
            && *libc::__error() == libc::EINTR
        {}
        libc::close(kq);
    }
}

// ---------------------------------------------------------------- who is at the Mac

#[repr(C)]
struct CGEventOpaque {
    _private: [u8; 0],
}
// SAFETY: matches the Objective-C type encoding of `CGEventRef`.
unsafe impl RefEncode for CGEventOpaque {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

/// kCGEventSourceUnixProcessID: the process that made the event, 0 for real hardware.
const FIELD_SOURCE_PID: u32 = 41;
/// NSEventMask bits: mouse buttons (1–4, 25, 26), moved, drags (6, 7, 27), keys (10, 12),
/// scroll (22).
const INPUT_MASK: u64 =
    (0b1111 << 1) | (1 << 5) | (0b11 << 6) | (1 << 10) | (1 << 12) | (1 << 22) | (0b111 << 25);

/// Sends `()` for input from the real keyboard, mouse or trackpad, and stays silent for
/// input made by other programs (agents clicking around). Main thread only. Key presses
/// are seen only with the Accessibility permission.
pub struct RealInputWatch {
    monitors: Vec<Retained<AnyObject>>,
}

impl RealInputWatch {
    pub fn start(events: async_channel::Sender<()>) -> Self {
        let report = move |ev: NonNull<AnyObject>| {
            // SAFETY: AppKit passes a live NSEvent; CGEvent may be null.
            let pid = unsafe {
                let cg: *const CGEventOpaque = msg_send![ev.as_ref(), CGEvent];
                if cg.is_null() {
                    return;
                }
                CGEventGetIntegerValueField(cg.cast_mut().cast(), FIELD_SOURCE_PID)
            };
            if pid == 0 {
                let _ = events.try_send(());
            }
        };
        let r = report.clone();
        let global = RcBlock::new(move |ev: NonNull<AnyObject>| r(ev));
        // The global monitor skips events sent to Kestrel's own windows.
        let local = RcBlock::new(move |ev: NonNull<AnyObject>| -> *mut AnyObject {
            report(ev);
            ev.as_ptr()
        });
        // SAFETY: documented NSEvent class methods; the blocks are copied by AppKit and
        // the returned tokens retained until `Drop`.
        let monitors = unsafe {
            let g: Option<Retained<AnyObject>> = msg_send![class!(NSEvent),
                addGlobalMonitorForEventsMatchingMask: INPUT_MASK, handler: &*global];
            let l: Option<Retained<AnyObject>> = msg_send![class!(NSEvent),
                addLocalMonitorForEventsMatchingMask: INPUT_MASK, handler: &*local];
            g.into_iter().chain(l).collect()
        };
        Self { monitors }
    }
}

impl Drop for RealInputWatch {
    fn drop(&mut self) {
        for m in &self.monitors {
            // SAFETY: tokens from `start`, removed once.
            unsafe {
                let _: () = msg_send![class!(NSEvent), removeMonitor: &**m];
            }
        }
    }
}

/// Seconds since any input at all, including simulated clicks. Needs no permission.
pub fn seconds_since_any_input() -> f64 {
    use core_foundation::base::CFType;
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    let key = CFString::new("HIDIdleTime");
    super::lid::registry_property(c"IOHIDSystem", &key)
        .and_then(|v: CFType| v.downcast::<CFNumber>())
        .and_then(|n| n.to_i64())
        .map_or(0., |ns| ns as f64 / 1e9)
}

/// Whether key presses reach [`RealInputWatch`]: Accessibility granted and no password
/// field or lock screen hiding them right now.
pub fn sees_keys() -> bool {
    // SAFETY: argument-free state queries.
    unsafe { AXIsProcessTrusted() && IsSecureEventInputEnabled() == 0 }
}

pub fn can_tell_agents_apart() -> bool {
    // SAFETY: argument-free state query.
    unsafe { AXIsProcessTrusted() }
}

/// Another app asked macOS to keep the screen on (a video, a call). `caffeinate` and other
/// Kestrels do not count. Spawns a process: call it off the main thread.
pub fn screen_wanted_by_other_app() -> bool {
    Command::new("/usr/bin/pmset")
        .args(["-g", "assertions"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| parse_wants_screen(&String::from_utf8_lossy(&o.stdout)))
}

fn parse_wants_screen(pmset: &str) -> bool {
    pmset.lines().any(|l| {
        let l = l.trim();
        let Some(rest) = l.strip_prefix("pid ") else {
            return false;
        };
        let name = rest
            .split_once('(')
            .and_then(|(_, r)| r.split_once("): "))
            .map_or("", |(n, _)| n);
        // The part before `named:` holds the type; the name is the app's own text.
        let kind = l.split(" named: ").next().unwrap_or(l);
        !matches!(name, "caffeinate" | "kestrel")
            && (kind.contains("PreventUserIdleDisplaySleep")
                || kind.contains("NoDisplaySleepAssertion"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_levels_round_trip() {
        for keyboard in [None, Some((0.25, true)), Some((0., false))] {
            let s = Saved {
                screen: 0.634,
                screen_auto: keyboard.is_some(),
                keyboard,
            };
            assert_eq!(parse_saved(&write_saved(&s)), Some(s));
        }
        for bad in ["", "x", "7 true", "-1 true 0.2 true", "NaN true", "0.5"] {
            assert_eq!(parse_saved(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_keyboard_macos_switched_off_is_left_alone() {
        assert!(keyboard_level_is_the_users(false, 0.96));
        assert!(!keyboard_level_is_the_users(false, 0.));
        // Just after the lid closed the light may still be fading.
        assert!(!keyboard_level_is_the_users(true, 0.));
        assert!(!keyboard_level_is_the_users(true, 0.4));
    }

    #[test]
    fn videos_hold_the_screen_but_caffeinate_and_kestrel_do_not() {
        let line = |who: &str, kind: &str| {
            format!("   pid 42({who}): [0x0004] 00:01:02 {kind} named: \"x\"  \n")
        };
        let d = "PreventUserIdleDisplaySleep";
        assert!(parse_wants_screen(&line("Google Chrome Helper", d)));
        assert!(parse_wants_screen(&line(
            "zoom.us",
            "NoDisplaySleepAssertion"
        )));
        assert!(!parse_wants_screen(&line("caffeinate", d)));
        assert!(!parse_wants_screen(&line("kestrel", d)));
        assert!(!parse_wants_screen(&line(
            "Safari",
            "PreventUserIdleSystemSleep"
        )));
        assert!(!parse_wants_screen("   PreventUserIdleDisplaySleep    1\n"));
    }

    #[test]
    fn waiting_for_a_dead_process_returns() {
        let mut c = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = c.id() as i32;
        c.wait().unwrap();
        wait_for_exit(pid);
    }

    /// Changes this Mac's brightness for a second:
    /// `cargo test -p kestrel-platform dims_and_restores -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dims_and_restores() {
        let before = (
            screen_level().unwrap(),
            Keyboard::find().map(|k| (k.level(), k.auto())),
        );
        let d = Dimmed::start(0.05).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let during = (
            screen_level().unwrap(),
            Keyboard::find().map(|k| (k.level(), k.auto())),
        );
        drop(d);
        std::thread::sleep(std::time::Duration::from_millis(6000));
        let after = (
            screen_level().unwrap(),
            Keyboard::find().map(|k| (k.level(), k.auto())),
        );
        println!("before {before:?}\nduring {during:?}\nafter  {after:?}");
        assert!(during.0 <= 0.06);
        assert!((after.0 - before.0).abs() < 0.05);
    }

    /// The light sensor or a brightness key raised the screen while it was dimmed; the
    /// user's own level must still come back.
    /// `cargo test -p kestrel-platform restores_after -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn restores_after_the_level_moved_while_dimmed() {
        let (before, auto) = (screen_level().unwrap(), screen_auto());
        let d = Dimmed::start(0.05).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1000));
        assert_ne!(screen_auto(), Some(true));
        assert!(!d.brightened());
        set_screen_level(0.22);
        std::thread::sleep(std::time::Duration::from_millis(1000));
        assert!(d.brightened());
        drop(d);
        std::thread::sleep(std::time::Duration::from_millis(6000));
        let after = screen_level().unwrap();
        set_screen_level(before);
        println!("before {before} after {after}, automatic {auto:?}");
        assert_eq!(screen_auto(), auto);
        assert!((after - before).abs() < 0.05);
    }

    /// Two Kestrels dim at once; the one that dimmed second leaves last.
    #[test]
    #[ignore]
    fn restores_with_two_dimming() {
        let before = (screen_level().unwrap(), screen_auto());
        let first = Dimmed::start(0.05).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let second = Dimmed::start(0.05).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1000));
        drop(first);
        drop(second);
        std::thread::sleep(std::time::Duration::from_millis(3000));
        println!(
            "before {before:?} after {:?}",
            (screen_level(), screen_auto())
        );
        assert!((screen_level().unwrap() - before.0).abs() < 0.05);
        assert_eq!(screen_auto(), before.1);
    }
}
