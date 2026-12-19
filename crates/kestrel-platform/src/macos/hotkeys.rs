//! Global hotkeys via Carbon `RegisterEventHotKey` (no TCC permission; ADR-0016).
//! The handler runs on the main run loop and only forwards to a channel.

use crate::keys::{Chord, key_code};
use crate::{HotkeyEvent, PlatformError};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

type OSStatus = i32;
type EventHandlerUPP = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> OSStatus;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandlerUPP,
        count: u32,
        list: *const EventTypeSpec,
        user: *mut c_void,
        out: *mut *mut c_void,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> OSStatus;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> OSStatus;
    fn GetEventKind(event: *mut c_void) -> u32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OSStatus;
}

const SIGNATURE: u32 = u32::from_be_bytes(*b"KSTL");
const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const K_EVENT_HOTKEY_PRESSED: u32 = 5;
const K_EVENT_HOTKEY_RELEASED: u32 = 6;
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_EVENT_HOTKEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const HOTKEY_EXCLUSIVE: u32 = 1;
const ERR_HOTKEY_EXISTS: OSStatus = -9878;

static SENDER: OnceLock<async_channel::Sender<HotkeyEvent>> = OnceLock::new();
/// id → EventHotKeyRef (stored as usize so the map is Send).
static REGISTERED: Mutex<Option<HashMap<u32, usize>>> = Mutex::new(None);

unsafe extern "C" fn on_hotkey(
    _call: *mut c_void,
    event: *mut c_void,
    _user: *mut c_void,
) -> OSStatus {
    let mut hk = EventHotKeyID::default();
    // SAFETY: Carbon passes a valid hotkey event; we read the fixed-size id parameter.
    let status = unsafe {
        GetEventParameter(
            event,
            K_EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOTKEY_ID,
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyID>(),
            std::ptr::null_mut(),
            (&mut hk as *mut EventHotKeyID).cast(),
        )
    };
    if status == 0 && hk.signature == SIGNATURE {
        // SAFETY: event is valid for the duration of the callback.
        let pressed = unsafe { GetEventKind(event) } == K_EVENT_HOTKEY_PRESSED;
        if let Some(tx) = SENDER.get() {
            let _ = tx.try_send(HotkeyEvent { id: hk.id, pressed });
        }
    }
    0
}

pub fn init(events: async_channel::Sender<HotkeyEvent>) {
    if SENDER.set(events).is_err() {
        return;
    }
    let specs = [
        EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOTKEY_PRESSED,
        },
        EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOTKEY_RELEASED,
        },
    ];
    // SAFETY: static handler, specs outlive the call; the handler ref is never removed.
    let status = unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            on_hotkey,
            specs.len() as u32,
            specs.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        log::error!("InstallEventHandler failed: {status}");
    }
}

fn carbon_modifiers(c: &Chord) -> u32 {
    let m = c.mods;
    (if m.cmd { 1 << 8 } else { 0 })
        | (if m.shift { 1 << 9 } else { 0 })
        | (if m.alt { 1 << 11 } else { 0 })
        | (if m.ctrl { 1 << 12 } else { 0 })
}

pub fn register(id: u32, chord: &Chord) -> Result<(), PlatformError> {
    unregister(id);
    let code = key_code(&chord.key)
        .ok_or_else(|| PlatformError(format!("unsupported key {}", chord.key)))?;
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid target and out-pointer.
    let status = unsafe {
        RegisterEventHotKey(
            code,
            carbon_modifiers(chord),
            EventHotKeyID {
                signature: SIGNATURE,
                id,
            },
            GetApplicationEventTarget(),
            HOTKEY_EXCLUSIVE,
            &mut out,
        )
    };
    match status {
        0 => {
            REGISTERED
                .lock()
                .unwrap()
                .get_or_insert_default()
                .insert(id, out as usize);
            Ok(())
        }
        ERR_HOTKEY_EXISTS => Err(PlatformError(format!(
            "{} is already used by another app",
            chord.label()
        ))),
        s => Err(PlatformError(format!(
            "RegisterEventHotKey {}: {s}",
            chord.label()
        ))),
    }
}

pub fn unregister(id: u32) {
    if let Some(r) = REGISTERED
        .lock()
        .unwrap()
        .get_or_insert_default()
        .remove(&id)
    {
        // SAFETY: r came from a successful RegisterEventHotKey.
        unsafe { UnregisterEventHotKey(r as *mut c_void) };
    }
}
