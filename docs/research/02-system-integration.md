# 02 — System integration: hotkeys, input monitoring, paste injection, permissions, Keep Awake

Research date: 2026-12-19. Host: macOS 27.0.1 (26A434), rustc 1.100.0, Apple Silicon, SDK `MacOSX27.0.sdk` (Command Line Tools).

Legend: **[measured]** = I ran it on this machine today. **[read]** = from source code, SDK headers, docs or articles (linked). **[inferred]** = my reasoning, not verified.

---

## 0. Summary

| Need | Choice | Version / last release, or "hand-rolled" | Size / dependency impact |
|---|---|---|---|
| Global hotkeys (⌥Space, ⌘⇧V, ⇧⌘1/2, ⌃⌥⌘O, rebindable) | **Hand-rolled Carbon `RegisterEventHotKey`** (the same API `global-hotkey` uses on macOS) | hand-rolled, about 120–150 LOC | 0 new crates. Links `Carbon.framework` (a system dylib). Alternative `global-hotkey` 0.11.0 (released 2026-12-03) added **+35.4 KB** and 23 crates **[measured]** |
| Hold-fn to dictate | **Active `CGEventTap`** (`kCGEventTapOptionDefault`) at the session tap, mask = `flagsChanged` only, on the main run loop. Handle `AppleFnUsageType` separately | hand-rolled, about 100 LOC | 0 crates. Needs Accessibility |
| Paste into the frontmost app | **`CGEventCreateKeyboardEvent` + `CGEventPost(kCGSessionEventTap)`** for ⌘V, then restore the clipboard after a one-shot timer | hand-rolled, about 60 LOC (plus about 60 LOC for saving and restoring the pasteboard) | 0 crates. `enigo` 0.6.1 (released 2025-08-28) would add a second `core-graphics` (0.25, while GPUI pins 0.24) **[read]** |
| Permissions module | `AXIsProcessTrustedWithOptions`, `CGPreflight/RequestListenEventAccess`, `CGPreflight/RequestPostEventAccess`, `CGPreflight/RequestScreenCaptureAccess`, `AVCaptureDevice authorizationStatusForMediaType:`, plus a deep link to System Settings | hand-rolled, about 120 LOC | 0 crates (`objc2` and `block2` already come with GPUI) |
| Keep Awake | Raw `IOPMAssertionCreateWithName` FFI | hand-rolled, about 40 LOC | 0 crates. `keepawake` 0.6.1 (released 2026-08-20) added only +0.5 KB but brings `derive_builder` and `thiserror`, and does less than we need **[measured]** |
| Battery % and AC state | `IOPSNotificationCreateRunLoopSource` + `IOPSCopyPowerSourcesInfo` (event-driven, no polling) | hand-rolled, about 60 LOC | 0 crates |
| "While app is running" | `NSWorkspace` `didLaunch`/`didTerminate` notifications for GUI apps. kqueue `EVFILT_PROC NOTE_EXIT` for CLI pids (e.g. `cargo`) | hand-rolled, about 80 LOC | 0 crates |
| "While file is downloading" | The user picks the file. kqueue `EVFILT_VNODE` on the file and its parent folder, plus a one-shot stall timer | hand-rolled, about 80 LOC | 0 crates (`libc` is already in the tree) |
| Lid-closed awake (clamshell without an external display) | **Not possible without root.** Ship v1 without it. Later: an optional `SMAppService` daemon or a sudoers rule for `pmset -a disablesleep` (Amphetamine's approach) | — | — |
| Frontmost app | `NSWorkspace.frontmostApplication` + `NSWorkspaceDidActivateApplicationNotification` | hand-rolled, about 40 LOC | 0 crates (GPUI already enables the `NSWorkspace` and `NSRunningApplication` features of `objc2-app-kit`) **[read]** |

**Main points**
- GPUI already depends on `objc2` 0.6, `objc2-app-kit` 0.3.2 (with the `NSEvent`, `NSWorkspace`, `NSRunningApplication` and `NSPasteboard` features), `objc2-foundation`, `objc2-core-graphics`, `block2`, `dispatch2`, `core-foundation` and `core-graphics` 0.24. So all of this is FFI declarations plus glue, with zero new crates **[read: `gpui` repo `Cargo.toml` and `crates/gpui_platform_macos/Cargo.toml`, HEAD 2026-12-19]**.
- **GPUI has no global hotkeys, global key monitoring, event posting or power-assertion API.** I grepped the `zed-industries/gpui` repo (HEAD 2026-12-19T12:19Z, crate `gpui` 0.3.0 published 2026-12-09) for `RegisterEventHotKey`, `addGlobalMonitor`, `CGEventTapCreate`, `CGEventPost`, `IOPMAssertion` and `global_hotkey`. None matched. Its `NSWorkspace` use covers only `openURL` and sleep/wake notifications. **[measured: grep]** (GPUI moved out of the zed monorepo; zed now depends on `github.com/zed-industries/gpui` by git rev.)
- Everything here can idle at about 0% CPU. Each piece is a run-loop source (Carbon event handler, CFMachPort event tap, IOPS run-loop source, NSNotificationCenter, kqueue) or a one-shot timer. None of them poll.

---

## 1. Global hotkeys

### Recommended: hand-rolled Carbon `RegisterEventHotKey`

- **No TCC permission needed.** Today I registered ⌥Space, ⌥⇧K, ⌘⇧V, ⌘⇧1 and ⌃⌥⌘O from an unsigned, unsandboxed CLI binary, with no Accessibility or Input Monitoring grant. All returned `OSStatus 0` **[measured: `/tmp/kffi/hk.rs`]**. Caveat: I only measured that registration succeeds. Whether the hotkey fires needs a running NSApp event loop (GPUI provides one), and I did not test that.
- **Event-driven.** The Carbon event handler runs on the main run loop, which GPUI's `NSApplication` already runs. Idle cost is zero.
- **It reports both press and release** (`kEventHotKeyPressed` / `kEventHotKeyReleased`), so the same code can do hold-to-talk on a non-fn key.
- **Pass `kEventHotKeyExclusive`.** You then get `eventHotKeyExistsErr` (-9878) when another app already holds the combination exclusively, and can show "shortcut in use" in the recorder UI. `global-hotkey` 0.10.0 added this because "registration could succeed even though the hotkey would never fire" **[read: CHANGELOG; `CarbonEvents.h`]**.
- `global-hotkey` itself is just this Carbon API on macOS (`platform_impl/macos/mod.rs`, 637 lines, plus `ffi.rs`, 8 KB). It adds a CGEventTap only for media keys, which we don't need **[read]**.

```rust
// ---- Carbon hotkeys (link Carbon.framework) ----
#[repr(C)] pub struct EventHotKeyID { pub signature: u32 /*OSType*/, pub id: u32 }
#[repr(C)] pub struct EventTypeSpec { pub event_class: u32, pub event_kind: u32 }
pub type OSStatus = i32;
pub type EventHandlerUPP = unsafe extern "C" fn(*mut c_void /*EventHandlerCallRef*/, *mut c_void /*EventRef*/, *mut c_void) -> OSStatus;
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;                    // EventTargetRef
    fn InstallEventHandler(target: *mut c_void, h: EventHandlerUPP, n: u32,
        list: *const EventTypeSpec, user: *mut c_void, out: *mut *mut c_void) -> OSStatus;
    fn RegisterEventHotKey(key_code: u32, modifiers: u32, id: EventHotKeyID,
        target: *mut c_void, options: u32 /*kEventHotKeyExclusive=1*/, out: *mut *mut c_void) -> OSStatus;
    fn UnregisterEventHotKey(r: *mut c_void) -> OSStatus;
    fn GetEventKind(e: *mut c_void) -> u32;                           // 5=Pressed 6=Released
    fn GetEventParameter(e: *mut c_void, name: u32 /*'----'*/, ty: u32 /*'hkid'*/,
        out_ty: *mut u32, size: usize, out_size: *mut usize, data: *mut c_void) -> OSStatus;
}
// kEventClassKeyboard = 'keyb' (0x6b657962); modifiers: cmdKey=1<<8 shiftKey=1<<9 optionKey=1<<11 controlKey=1<<12
// kVK_Space=49 kVK_ANSI_V=9 kVK_ANSI_1=18 kVK_ANSI_2=19 kVK_ANSI_O=31
```
LOC estimate: about 30 lines of FFI, 40 for register/unregister/rebind, 25 for the handler (send to a GPUI channel), and about 40 for a GPUI keystroke → `kVK_*` table limited to keys the recorder allows. Total about 135.

### Alternatives considered

| Option | Pros | Cons / why not |
|---|---|---|
| **`global-hotkey` 0.11.0** (tauri-apps). Released 2026-12-03, last commit 2026-12-03, about 4.66 M recent downloads, MIT/Apache | Maintained. Cross-platform (macOS Carbon, Windows `RegisterHotKey`, X11). Has a parser and `keyboard-types` `Code` mapping, plus repeat support (0.11) | **+35,424 bytes** stripped release with LTO and `opt-level="z"` (285,920 → 321,344 B), 23 crates in the normal dep tree **[measured]**. New to us: `crossbeam-channel`, `keyboard-types`, `once_cell`, `thiserror`. **Windows backend detects release by polling in a loop with a 50 ms sleep while held** (0.8.0 changelog). **Linux is X11 only, no Wayland** (README). Must be created on the main thread. Fine as a fallback; not worth it for about 135 LOC |
| **CGEventTap** (keyDown) | Sees every key, so it could do any combination including fn chords | Needs **Accessibility** (active tap) or **Input Monitoring** (listen-only). Wakes the process on **every keystroke system-wide**, which works against the ~0% CPU goal. Disabled on timeout if we're slow. Use it only for the fn key (section 2) |
| `NSEvent addGlobalMonitorForEventsMatchingMask:` (keyDown) | Simple objc2 | Can't swallow the event (the target app still gets ⌘⇧V). Apple: "Key-related events may only be monitored if … trusted for accessibility". Wakes on every keystroke **[read: Apple docs]** |
| `livesplit-hotkey` 0.8.1 (2026-06-15) | — | Low adoption (2.8 k recent downloads) |
| `rdev` 0.5.3 | — | Last release 2023-06-26. Event-tap based |

### Permissions
None for Carbon hotkeys **[measured: registration]**.

**Sandboxing caveat [read]:** macOS 15.0 made `RegisterEventHotKey` fail (-9868) for **sandboxed** apps whose only modifiers are ⌥ or ⌥⇧. ⌥Space falls in that category. Reports say Apple reverted this in 15.2 ([Eternal Storms](https://blog.eternalstorms.at/2024/09/23/keyboard-shortcuts-using-option-and-or-shift-modifiers-only-no-longer-allowed-on-macos-sequoia/), [FB15168205](https://github.com/feedback-assistant/reports/issues/552), [Apple forums](https://developer.apple.com/forums/thread/763878)). Kestrel will not be sandboxed: it needs an event tap, Accessibility and CGEventPost. On 27.0.1 the ⌥Space registration succeeded **[measured]**.

### Shortcut-choice risks
- **⌘⇧V is "Paste and Match Style"** in many apps (Pages, Mail, Slack, Chrome). A global grab takes it from all of them. Flycut uses ⌘⇧V and Maccy uses ⌘⇧C. Keep ⌘⇧V as the default but make it rebindable, and say so in onboarding.
- **⌥Space** is a common default for ChatGPT desktop, Raycast and Alfred-style launchers. The exclusive flag will report a conflict.
- ⇧⌘3/4/5 belong to the system screenshot tool. ⇧⌘1 and ⇧⌘2 are free by default.
- **Keyboard layouts:** Carbon hotkeys use *virtual key codes* (physical keys). If the GPUI recorder captures a logical character, map it through `TISCopyCurrentKeyboardLayoutInputSource` + `UCKeyTranslate`, or store the key code itself. Maccy special-cases the "Dvorak – QWERTY ⌘" layout ([Maccy Clipboard.swift](https://github.com/p0deje/Maccy/blob/master/Maccy/Clipboard.swift)).

### Windows / Linux
- **Windows:** `RegisterHotKey(hwnd, id, MOD_ALT|MOD_NOREPEAT, VK_SPACE)` + `WM_HOTKEY`, about 60 LOC with `windows-sys`. It reports only presses. For hold or release, use a `WH_KEYBOARD_LL` hook only while the hotkey is held, not a sleep loop.
- **Linux:** X11 `XGrabKey`. On Wayland, use the `org.freedesktop.portal.GlobalShortcuts` portal (user-approved). `global-hotkey` covers X11 only.

### Revisit when
- We ship Linux. `global-hotkey` (X11) plus a portal backend may then beat hand-rolling.
- Apple deprecates or removes Carbon `RegisterEventHotKey`. It is still in the 27.0 SDK headers today **[read]**.

---

## 2. Hold-fn (Globe) to dictate

### Recommended
An **active** `CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault, mask = CGEventMaskBit(kCGEventFlagsChanged), cb, ctx)`, added to `CFRunLoopGetMain()` in `kCFRunLoopCommonModes`.

How it works:
- In the callback, read `CGEventGetFlags(e) & kCGEventFlagMaskSecondaryFn (0x800000)`. A rising edge starts recording and a falling edge stops it.
- Only while recording, temporarily widen the mask (or run a second tap) to catch `keyDown` of Esc for cancel, and any other key to abort when fn is used as a chord (fn+F-keys, fn+arrows).
- Handle `kCGEventTapDisabledByTimeout` (0xFFFFFFFE) and `…ByUserInput` by calling `CGEventTapEnable(tap, true)`.
- Do no work in the callback: post to a channel and return.

**CPU:** the tap wakes Kestrel only on modifier-key changes. That is a few events per minute while typing, not every keystroke, so idle CPU is effectively 0 **[inferred]**.

```rust
pub type CGEventTapCallBack = unsafe extern "C" fn(proxy: *mut c_void, ty: u32 /*CGEventType*/,
    event: *mut c_void /*CGEventRef*/, user: *mut c_void) -> *mut c_void /*CGEventRef or NULL to drop*/;
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(tap: u32 /*kCGSessionEventTap=1*/, place: u32 /*Head=0*/, options: u32 /*Default=0, ListenOnly=1*/,
        events_of_interest: u64 /*CGEventMask*/, cb: CGEventTapCallBack, user: *mut c_void) -> *mut c_void /*CFMachPortRef*/;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetFlags(e: *mut c_void) -> u64;                       // CGEventFlags
    fn CGEventGetIntegerValueField(e: *mut c_void, field: u32) -> i64; // kCGKeyboardEventKeycode=9 (fn = 63)
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddSource(rl: *mut c_void, src: *mut c_void, mode: *const c_void /*kCFRunLoopCommonModes*/);
    static kCFRunLoopCommonModes: *const c_void;
}
// kCGEventFlagsChanged = 12; kCGEventKeyDown = 10; kCGEventFlagMaskSecondaryFn = 1<<23
```
About 100 LOC including enable/disable and timeout recovery.

### Permissions [read: `CGEvent.h`, Apple docs]
- **Listen-only tap** (`kCGEventTapOptionListenOnly`) → **Input Monitoring** (`CGPreflightListenEventAccess` / `CGRequestListenEventAccess`, macOS 10.15+).
- **Active tap** (can modify or drop events) → **Accessibility** (`AXIsProcessTrusted`; `CGPreflightPostEventAccess` maps to the same list).
- `NSEvent addGlobalMonitorForEventsMatchingMask:` with `NSEventMaskFlagsChanged` → Apple: "Key-related events may only be monitored if accessibility is enabled or if your application is trusted for accessibility access." It **cannot modify or suppress events** ([docs](https://developer.apple.com/documentation/appkit/nsevent/addglobalmonitorforevents(matching:handler:))). Whether flagsChanged alone is gated was not measured. It needs a signed bundle to test.

Kestrel already needs **Accessibility** to paste (section 3), so an active tap adds no new prompt. A listen-only tap would add a second prompt (Input Monitoring) and still couldn't suppress anything. **Request only Accessibility for input; never request Input Monitoring.**

### Suppressing the system's own fn action (emoji picker, dictation, input-source switch)
- **Dropping the event in a tap (return NULL) does not reliably stop the Globe action.** Several independent projects report that WindowServer handles the Globe key from IOHID, below the CGEventTap layer: holding fn works, but a short tap still opens the emoji picker ([TTP PR #5](https://github.com/AmirK-S/TTP/pull/5), [input0 doc](https://github.com/10xChengTu/input0/blob/master/docs/feature-single-key-hotkey.md), [mockingbird PR #15](https://github.com/NirjharBhattacharjee/mockingbird/pull/15)). Some dispute this ([lexicon #6](https://github.com/jparker2006/lexicon/issues/6)) **[read; not measured]**.
- **What works:** set `com.apple.HIToolbox AppleFnUsageType` to `0` ("Do Nothing"). The values are 0 = Do Nothing, 1 = Change Input Source, 2 = Show Emoji & Symbols, 3 = Start Dictation. HIToolbox caches the value, so a plain `defaults write` takes effect only after logout. [inputalk PR #10](https://github.com/sebi75/inputalk/pull/10) (merged 2026-09-22) also calls the **private** `TISUpdateFnUsageType` to apply it live.
  - Store the user's original value **on disk**, not only in memory: a crash would otherwise snapshot our own `0` as their value. Restore it when fn is unbound or on uninstall.
- **What Wispr Flow does [read]:** its help center says Flow needs Accessibility (plus Microphone) and uses it to "detect Fn or your chosen shortcut in any app and suppress the Mac's usual action for that key" ([docs.wisprflow.ai, macOS 27.3 article](https://docs.wisprflow.ai/articles/5675575363-set-up-wispr-flow-on-macos-27-3), [setup guide](https://docs.wisprflow.ai/articles/3152211871-setup-guide)). Per that article, "macOS 27.3 renames Accessibility to 'System & App Protection Override'", and a per-app ("Choose Apps"/"Ask First") grant is not enough. The host here is 27.0.1, so I could not check this. **Treat the label as variable in onboarding text.**
- **Recommendation for v1:**
  1. Active tap on flagsChanged.
  2. On first enable of "hold fn", read `AppleFnUsageType`. If it is not 0, show a one-click "Set Globe key to Do Nothing" button that writes the default via `CFPreferencesSetAppValue` + `CFPreferencesAppSynchronize` and stores the backup, plus a deep link to Keyboard settings.
  3. Put the private `TISUpdateFnUsageType` behind a feature flag (load it via `dlsym` from HIToolbox so a missing symbol degrades gracefully).
  4. Offer a fallback hold key (Right ⌥, or ⌃⌥) for external keyboards that don't send fn.

### Windows / Linux
- Windows has no fn event (keyboards handle fn in firmware). Use a configurable hold key through `WH_KEYBOARD_LL` (no permission needed), or `RegisterHotKey` press + a low-level hook installed only while held for release.
- Linux X11: `XGrabKey` press/release. Wayland: the GlobalShortcuts portal gives activated/deactivated signals.

### Risks
- An active tap sits in the path of every modifier change system-wide, so a slow callback causes lag and gets the tap disabled.
- Secure Event Input (password fields, some terminals) blocks key events to taps. flagsChanged has the same issue **[inferred]**. Show a "secure input is on" hint if fn stops working.
- `TISUpdateFnUsageType` is private API (not App Store safe; could break).
- The Accessibility label or semantics may change in 27.3.

### Revisit when
- Apple adds a public API for the Globe key's behavior.
- 27.3 ships: re-test that an Accessibility-backed active tap still receives flagsChanged with the renamed permission.

---

## 3. Paste injection into the frontmost app

### Recommended: hand-rolled CGEvent ⌘V (Maccy / Clipy / Flycut pattern)

```rust
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state: i32 /*kCGEventSourceStateCombinedSessionState=0*/) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(src: *mut c_void, key: u16 /*CGKeyCode*/, down: bool) -> *mut c_void;
    fn CGEventSetFlags(e: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32 /*kCGSessionEventTap=1 (Maccy) or kCGHIDEventTap=0*/, e: *mut c_void);
    fn CGEventSourceSetLocalEventsFilterDuringSuppressionState(src: *mut c_void, filter: u32, state: u32);
    fn CGPreflightPostEventAccess() -> bool;   // macOS 10.15+
    fn CGRequestPostEventAccess() -> bool;     // macOS 10.15+, prompts Accessibility
}
// flags = kCGEventFlagMaskCommand (0x100000) | 0x8 (NX_DEVICELCMDKEYMASK, "left ⌘", see Flycut PR #18)
// key = kVK_ANSI_V (9), or the keycode that produces 'v' in the current layout (UCKeyTranslate)
```

Maccy (last commit 2026-12-06) does exactly this. It creates a `combinedSessionState` source, suppresses local keyboard events during the paste, posts down and up with `cmd | 0x08` at `.cgSessionEventTap`, and forces the QWERTY keycode for "⌘ switches to QWERTY" layouts **[read: [Maccy Clipboard.swift](https://github.com/p0deje/Maccy/blob/master/Maccy/Clipboard.swift) L122–149]**.

**Restoring the previous clipboard (about 60 LOC, objc2 `NSPasteboard`):**
1. Save `generalPasteboard.pasteboardItems`: for each item, every `type` → `dataForType:`. Skip types with lazy or huge data, and skip anything over a size cap such as 20 MB.
2. `clearContents`. Write the selected entry plus the marker types `org.nspasteboard.TransientType` (other clipboard managers, and our own watcher, then ignore it; see nspasteboard.org) and a private `dev.kestrel.internal` marker. Record `changeCount`.
3. Hide the Kestrel popover and **reactivate the previous frontmost app** (from section 6) first. Then post ⌘V.
4. Schedule a **one-shot** timer of about 250 ms; make it configurable, since Electron apps can be slow. When it fires, if `changeCount` is unchanged (the user hasn't copied anything since), write the saved items back, also marked transient.

**Risk:** an app that reads the pasteboard lazily after the delay pastes the old content. Make "restore clipboard after paste" a setting (Flycut and Maccy default to *not* restoring).

### Permissions
`CGEventPost` to another app needs **Accessibility**. `CGPreflightPostEventAccess()` returns false without it, and I measured `post=false ax=false` for the unsigned CLI. Prompt with `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})` or `CGRequestPostEventAccess()`. Without the grant, events are silently dropped.

### Alternatives considered

| Option | Pros | Cons |
|---|---|---|
| `enigo` 0.6.1 (released 2025-08-28; last commit 2026-12-07, a deps bump), about 1.77 M recent downloads | Cross-platform `SendInput`/X11/libei | Pulls `core-graphics` 0.25 + `core-foundation` 0.10 + `foreign-types-shared`, which **duplicates GPUI's `core-graphics` 0.24** **[read: crates.io deps vs gpui `Cargo.toml`]**. Not measured (disk ran out during the build). Overkill for one shortcut |
| AppleScript `System Events keystroke "v" using command down` | No FFI | Needs Automation permission for System Events as well as Accessibility. Spawns osascript, which is slow (~100 ms+) |
| AX API `AXUIElementSetAttributeValue(focused, kAXSelectedTextAttribute, text)` | No clipboard clobbering | Works only in AX-compliant native text fields. Fails in Electron and terminals. Keep it as a possible enhancement for dictation output |

### Windows / Linux
- Windows: `SendInput` with `VK_CONTROL` + `V`, no permission. UIPI blocks injection into elevated windows.
- Linux: X11 XTest. Wayland: the RemoteDesktop portal or libei (user prompt). This is where `enigo` might be worth adding later.

### Revisit when
- We add Linux Wayland support (consider `enigo` with its libei feature).

---

## 4. Permissions UX: one `permissions` module

```rust
pub enum Perm { Accessibility, InputMonitoring /*avoid; see §2*/, ScreenRecording, Microphone }
pub enum State { Granted, Denied, NotDetermined /*mic only*/ }
trait Permissions { fn check(p: Perm) -> State; fn request(p: Perm); fn open_settings(p: Perm); }
```

| Perm | Check | Request (prompts once) | Settings deep link (try the new one, then the legacy one) |
|---|---|---|---|
| Accessibility | `AXIsProcessTrustedWithOptions(NULL)` or `CGPreflightPostEventAccess()` | `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt:true})` | `x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility` → `…com.apple.preference.security?Privacy_Accessibility` |
| Input Monitoring | `CGPreflightListenEventAccess()` | `CGRequestListenEventAccess()` | `…?Privacy_ListenEvent` (one report says the legacy URL lands on General on 26.x) |
| Screen Recording | `CGPreflightScreenCaptureAccess()` | `CGRequestScreenCaptureAccess()` (header: "A previously denied process is not re-prompted") | `…?Privacy_ScreenCapture` |
| Microphone | `[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]` (0 = notDetermined, 1 = restricted, 2 = denied, 3 = authorized) | `requestAccessForMediaType:completionHandler:` (block2). **Requires `NSMicrophoneUsageDescription` in Info.plist** or the process is killed | `…?Privacy_Microphone` |

Signatures (all macOS 10.15+ except AX, which is 10.9+) **[read: SDK `CGEvent.h` L399–408, `CGWindow.h` L300/308, `AXUIElement.h` L64]**:
```rust
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" { fn AXIsProcessTrustedWithOptions(opts: *const c_void /*CFDictionaryRef*/) -> bool; static kAXTrustedCheckOptionPrompt: *const c_void; }
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" { fn CGPreflightListenEventAccess() -> bool; fn CGRequestListenEventAccess() -> bool;
                    fn CGPreflightScreenCaptureAccess() -> bool; fn CGRequestScreenCaptureAccess() -> bool; }
// Microphone: objc2 msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio] -> isize
//   AVMediaTypeAudio is an NSString constant: link AVFoundation and declare `static AVMediaTypeAudio: &NSString;`
```
I called all the CG preflight and AX functions from a raw-FFI test binary on 27.0.1: `screen=true listen=false post=false ax=false` **[measured]**. Note: `screen=true` came from the *responsible process* (the terminal host), not the binary. See the dev workflow below.

**No polling.** None of these APIs sends a "permission changed" notification. Re-check on `NSApplicationDidBecomeActiveNotification` (the user returns from System Settings) and when the onboarding window becomes visible. Accessibility grants usually need the tap re-created, and Screen Recording usually needs an app relaunch, so offer a "Relaunch Kestrel" button.

**Screen Recording re-prompts [read]:** Sequoia added recurring "bypass the private window picker" prompts for apps that use screen capture outside the system picker. These were reduced in 15.1, and there is no opt-out except MDM `forceBypassScreenCaptureAlert` ([9to5Mac](https://9to5mac.com/2024/10/07/macos-sequoia-screen-recording-popups/), [mjtsai](https://mjtsai.com/blog/2024/08/08/sequoia-screen-recording-prompts-and-the-persistent-content-capture-entitlement/)). This matters for screenshots (report 0x on capture).

**Deep-link URLs [read]:** [bvanpeski/SystemPreferences](https://github.com/bvanpeski/SystemPreferences/blob/main/macos_preferencepanes-Ventura.md) and [sealdesk PR #67](https://github.com/runseal-labs/sealdesk/pull/67) (Dec 2026). I did not open them on 27.0.1, to avoid hijacking the user's screen. Open with `NSWorkspace.openURL`, and fall back to the legacy form if it returns false.

### Ad-hoc signing and the TCC dev workflow
**[read: [TN3127](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)]** "Ad hoc signed code … has a DR but it's tied to that specific version of the code." The linker ad-hoc signs every arm64 `cargo build` output. Each rebuild therefore gets a new cdhash, and TCC treats it as a new app: grants silently stop matching and the list fills with stale "aio-toolbar" entries.

Recommended dev workflow:
1. **One-time:** create a self-signed *code signing* certificate named "Kestrel Dev" in Keychain Access (Certificate Assistant → Code Signing). A free Apple ID "Apple Development" certificate from Xcode also works and is more robust.
2. Build into a **real bundle** with a fixed `CFBundleIdentifier` (`dev.kestrel.Kestrel.dev`) and an Info.plist containing `NSMicrophoneUsageDescription`, `LSUIElement=true`. A small `xtask`/script, or `cargo-bundle`.
3. `codesign --force --sign "Kestrel Dev" --identifier dev.kestrel.Kestrel.dev Kestrel.app`. The DR becomes `identifier + certificate`, which is stable across rebuilds, so grants persist.
4. Launch with `open Kestrel.app`, **not** from a terminal. Otherwise TCC charges the terminal (the responsible process), and you get false "granted" results, as `screen=true` showed above **[measured]**.
5. To reset: `tccutil reset Accessibility dev.kestrel.Kestrel.dev` (and the same for `ScreenCapture`, `Microphone`, `ListenEvent`).
6. Release: Developer ID + hardened runtime + notarization. Use the entitlement `com.apple.security.device.audio-input` only if hardened runtime requires it for the mic (it does).

### Revisit when
- macOS 27.3 renames or splits Accessibility (Wispr's article). Update onboarding copy and deep links.

---

## 5. Keep Awake (power)

### Recommended: raw IOKit FFI (about 40 LOC)

```rust
pub type IOPMAssertionID = u32; pub type IOReturn = i32;
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(ty: CFStringRef, level: u32 /*kIOPMAssertionLevelOn=255*/,
        name: CFStringRef, out: *mut IOPMAssertionID) -> IOReturn;
    fn IOPMAssertionRelease(id: IOPMAssertionID) -> IOReturn;
    fn IOPMAssertionDeclareUserActivity(name: CFStringRef, ty: u32 /*kIOPMUserActiveLocal=0*/, out: *mut IOPMAssertionID) -> IOReturn;
    // power sources
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef;
    fn IOPSGetPowerSourceDescription(blob: CFTypeRef, ps: CFTypeRef) -> CFDictionaryRef; // "Current Capacity", "Power Source State"
    fn IOPSGetProvidingPowerSourceType(blob: CFTypeRef) -> CFStringRef;                  // "AC Power" | "Battery Power"
    fn IOPSNotificationCreateRunLoopSource(cb: extern "C" fn(*mut c_void), ctx: *mut c_void) -> CFRunLoopSourceRef;
    fn IOPSCreateLimitedPowerNotification(cb: extern "C" fn(*mut c_void), ctx: *mut c_void) -> CFRunLoopSourceRef; // 10.9+, AC<->battery only
}
```
I ran a test binary that created `"PreventUserIdleDisplaySleep"`, which returned `rc=0`. `pmset -g assertions` then listed `PreventUserIdleDisplaySleep named: "Kestrel test"`. `IOPSCopyPowerSourcesInfo` gave 1 source with `capacity=35`. No permission was needed **[measured]**. The header agrees: "No special privileges are necessary".

**Assertion mapping (matches the Amphetamine menu and our Keep Awake design):**
- **Session on, "Allow display sleep" off** → `PreventUserIdleDisplaySleep`. Per the header, while the display is held awake the system cannot idle sleep, so this one assertion is enough.
- **"Allow display sleep" on** → `PreventUserIdleSystemSleep` only.
- **What Amphetamine itself holds:** Amphetamine 5.3.2 is running on this machine. `pmset -g assertions` shows exactly two assertions: `PreventUserIdleSystemSleep "Amphetamine (Single-Use - System)"` + `PreventUserIdleDisplaySleep "Amphetamine (Single-Use - Display)"` **[measured]**. Its entitlements include `app-sandbox` and `files.user-selected.read-write` **[measured: `codesign -d --entitlements`]**.
- **`kIOPMAssertionTypePreventSystemSleep`:** the 27.0 SDK header says "Deprecated in 10.9. This assertion is not supported" **[read]**. But `caffeinate -s` still creates a `PreventSystemSleep` assertion, and its man page says it is "valid only when system is running on AC power" **[measured]**. It does **not** override lid-close sleep. Don't rely on it.
- **Screensaver:** the header says `PreventUserIdleDisplaySleep` stops the display dimming or sleeping due to idle. Whether it also blocks the screensaver idle timer is **unverified** (it needs a multi-minute idle test). Proposal: "Prevent screensaver" = hold the display assertion. "Allow screen saver after N min" (Amphetamine) = arm a one-shot timer for N minutes, release the display assertion when it fires, and keep the system assertion. Re-arm on user activity using `CGEventSourceSecondsSinceLastEventType` checked **once** when the timer fires (not a loop) **[inferred]**.
- **"End when battery below 15%":** use `IOPSNotificationCreateRunLoopSource`. Per the header it fires "whenever any power source is added, removed, or changes", which includes percent changes. Read "Current Capacity" in the callback. Event-driven, no polling.

### Closed lid (clamshell)
- The header says plainly that `PreventUserIdleSystemSleep` still lets the system "sleep for lid close, Apple menu, low battery". **No user-level assertion keeps a laptop awake with the lid closed and no external display** **[read]**.
- Native clamshell (external display + power + input device) works with no help from us.
- **Amphetamine's approach [read]:** "Closed-Display Mode" runs `pmset -a disablesleep 1/0` (the undocumented `SleepDisabled`). Version 5.3 added a script that installs a **sudoers rule** allowing exactly those two commands without a password. The separate *Amphetamine Enhancer* helper adds a "Closed-Display Mode Fail-Safe" ([Amphetamine issue #19](https://github.com/x74353/Amphetamine/issues/19), [keepmacawake](https://keepmacawake.com/blog/amphetamine-alternative-lid-closed)). Issue #19 also shows how fragile this is: `disablesleep` was reset after about 70 s in timed sessions.
  - If `disablesleep` is left at 1 after a crash, the Mac **never sleeps** (heat in a bag).
- **What's feasible:**
  - v1: show the "Allow system sleep when display is closed" checkbox **checked and disabled**, with a note "requires an external display, or the optional helper".
  - v2: optional `SMAppService.daemon` (macOS 13+; the user approves it in Login Items) or the sudoers script. Needs a crash-safe watchdog that resets `disablesleep 0`.

### "While app is running"
- **GUI apps:** `NSWorkspace.sharedWorkspace.notificationCenter` observers for `NSWorkspaceDidLaunchApplicationNotification` / `DidTerminateApplicationNotification`. `userInfo[NSWorkspaceApplicationKey]` is an `NSRunningApplication` with `.bundleIdentifier`. At startup, check `runningApplications`. Zero CPU between events.
- **CLI processes** (the design lists `cargo`): NSWorkspace only sees LaunchServices apps. Amphetamine needs Enhancer to "use all running processes with Triggers" for the same reason.
  - Once the pid is known, kqueue `EVFILT_PROC` + `NOTE_EXIT` gives an exit event with no polling.
  - *Discovering* a new CLI process has no public event source. Endpoint Security needs a restricted entitlement.
  - Cheapest option: `proc_listallpids` + `proc_name` (libproc, about 25 LOC), run only while a CLI trigger is armed and no matching pid is alive, at a slow interval (e.g. 10–15 s with a large timer leeway). That is the one tolerated poll; document it in the UI.

### "While file is downloading"
- **Amphetamine [read]:** the user selects the file (App Store review; Amphetamine has `files.user-selected.read-write`). It has a custom timeout and shows a "% of" progress. Exact detection logic is unknown.
- **Cheap design:**
  1. `NSOpenPanel` picks the in-progress file: Safari `*.download` (a bundle), Chrome `*.crdownload`, Firefox `*.part`.
  2. kqueue `EVFILT_VNODE` on the file (`NOTE_WRITE|NOTE_EXTEND|NOTE_DELETE|NOTE_RENAME`) and on its parent folder (`NOTE_WRITE`).
  3. End the session when the temp file is renamed or deleted (download finished), or when no `NOTE_EXTEND` arrives within the stall timeout. Use a one-shot timer that each event resets.
  - kqueue rather than FSEvents: per-file, no coalescing latency, no CoreServices stream. `libc` already provides `kevent`. About 80 LOC.
  - For Safari, watch the inner data file inside the `.download` bundle.

### Alternatives considered

| Option | Pros | Cons |
|---|---|---|
| `keepawake` 0.6.1 (released 2026-08-20; last commit 2026-09-01; MIT; about 339 k recent downloads) | Cross-platform (IOKit / `PowerSetRequest` / logind+ScreenSaver D-Bus via `zbus`) | +512 B **[measured]**, but deps include `derive_builder` (proc-macro, compile time), `thiserror`, `cfg-if`, `objc2-io-kit`. Only display/idle/sleep flags: no battery, no notifications, no user-activity. 40 LOC of FFI is simpler |
| Spawning `caffeinate -d -i [-w pid]` | Zero code. `-w` waits for a pid | An extra process. Kill-on-crash problems (an orphaned caffeinate keeps the Mac awake). No battery events. Can't change flags live |
| `pmset -a disablesleep` | The only way to stay awake with the lid shut | Needs root (see above) |

### Windows / Linux
- **Windows:** `PowerCreateRequest` + `PowerSetRequest(PowerRequestDisplayRequired | PowerRequestSystemRequired)`, which shows in `powercfg /requests`. Or `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED [| ES_DISPLAY_REQUIRED])` from a long-lived thread.
  - Lid close: the "lid close action" power setting via `PowerWriteACValueIndex`/`DCValueIndex` needs admin on some SKUs.
  - Battery: `GetSystemPowerStatus` + `RegisterPowerSettingNotification(GUID_BATTERY_PERCENTAGE_REMAINING / GUID_ACDC_POWER_SOURCE)` → `WM_POWERBROADCAST`.
  - Apps: WMI `Win32_ProcessStartTrace` (admin) or a slow `EnumProcesses`. Exit: `RegisterWaitForSingleObject` on the process handle.
- **Linux:** logind `Inhibit("idle:sleep", …)` fd over D-Bus, plus `org.freedesktop.ScreenSaver.Inhibit`. UPower D-Bus `PropertiesChanged` for battery.
  - `keepawake` is reasonable here if we want to avoid writing D-Bus code (it brings `zbus`).

### Risks
- The `PreventSystemSleep` deprecation is inconsistent (the header says unsupported, caffeinate still uses it).
- `TimeoutAction`-based assertions (`IOPMAssertionCreateWithProperties` with `kIOPMAssertionTimeoutKey`) are a crash-safe option for timed sessions: the kernel releases them even if we hang. Consider them for "15 min / 1 hour".
- Assertions are released automatically when our process dies, which is good for crash safety. `disablesleep` is not.

### Revisit when
- Apple ships a public lid-close API.
- We decide to ship a privileged helper (then copy Amphetamine's watchdog lessons).

---

## 6. Frontmost-app detection

### Recommended
- Initial value: `NSWorkspace.sharedWorkspace.frontmostApplication` (10.7+).
- Updates: observe `NSWorkspaceDidActivateApplicationNotification` (10.6+) on **`NSWorkspace.notificationCenter`**, not the default center. Read `userInfo[NSWorkspaceApplicationKey]` → `bundleIdentifier`, `localizedName`, `processIdentifier`, `icon`.
- Keep `last_non_kestrel_app`. When Kestrel's own popover activates, it becomes frontmost, so the clipboard "source app" and the paste target (section 3) must use the previous app. Paste flow: hide popover → `prev.activateWithOptions(0)` → post ⌘V.
- Clipboard source app = the frontmost app when `changeCount` changed. Maccy does exactly this (`sourceApp = NSWorkspace.shared.frontmostApplication`). Ignored apps match on bundle ID. Also honor `org.nspasteboard.ConcealedType`/`TransientType` (password managers) regardless of app.
- GPUI already enables `objc2-app-kit` features `NSWorkspace` and `NSRunningApplication` and uses `NSWorkspace.notificationCenter` for sleep/wake, so this adds about 40 LOC with `block2` observers **[read]**.
- Windows: `GetForegroundWindow` + `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`, which is event-driven. Linux X11: `_NET_ACTIVE_WINDOW` PropertyNotify. Wayland: no general API (compositor-specific).

### Risk
Clipboard change detection itself is polled in every macOS clipboard manager: Maccy uses a `Timer` on `changeCount` **[read]**, because NSPasteboard has no change notification. That belongs to the clipboard report, but plan a 0.5–1 s timer with large leeway.

---

## 7. Platform trait sketch

```rust
pub trait SystemIntegration {
    fn register_hotkey(&self, id: u32, chord: Chord) -> Result<(), HotkeyError>; // AlreadyTaken
    fn unregister_hotkey(&self, id: u32);
    fn set_hold_key(&self, key: HoldKey /*Fn | RightOption | Chord*/, on: Box<dyn Fn(bool)>);
    fn paste_into_frontmost(&self, restore_after: Option<Duration>);
    fn frontmost_app(&self) -> Option<AppInfo>;
    fn on_app_activated(&self, cb: Box<dyn Fn(AppInfo)>);
    fn permissions(&self) -> &dyn Permissions;
    fn keep_awake(&self, opts: AwakeOpts) -> AwakeGuard;      // Drop releases
    fn on_power_change(&self, cb: Box<dyn Fn(PowerState)>);   // %/AC
}
```

---

## 8. Evidence log
- crates.io API, fetched 2026-12-19:
  - `global-hotkey` 0.11.0 (2026-12-03)
  - `keepawake` 0.6.1 (2026-08-20)
  - `enigo` 0.6.1 (2025-08-28)
  - `objc2` 0.6.5 (2026-10-05)
  - `objc2-app-kit`, `objc2-core-graphics`, `objc2-io-kit`, `objc2-av-foundation` 0.3.2 (2025-10-04)
  - `core-graphics` 0.25.0 (2025-05-27)
  - `rdev` 0.5.3 (2023-06-26)
  - `livesplit-hotkey` 0.8.1 (2026-06-15)
  - `gpui` 0.3.0 (2026-12-09)
- GitHub latest commits:
  - tauri-apps/global-hotkey 2026-12-03
  - segevfiner/keepawake-rs 2026-09-01
  - enigo-rs/enigo 2026-12-07
  - zed-industries/gpui 2026-12-19
  - madsmtm/objc2 2026-12-10
  - p0deje/Maccy 2026-12-06
- Size test (`/tmp/kmeas`, since deleted): empty bin 285,920 B; + `global-hotkey` 321,344 B; + `keepawake` 286,432 B. Profile: `opt-level="z"`, `lto=true`, `strip=true`, `codegen-units=1`, `panic="abort"`. The `enigo` build was aborted (disk full).
- FFI probes (`/tmp/kffi/t.rs`, `/tmp/kffi/hk.rs`): IOPM assertion, IOPS battery, CG preflight, and Carbon registration results as quoted above.
- SDK headers: `IOPMLib.h` (L282–315, L1012–1023), `IOPowerSources.h` (L260, L319–362), `CGEvent.h` (L296, L399–408), `CGWindow.h` (L295–308), `CarbonEvents.h` (L15428+), `AXUIElement.h` (L55–66).
