# 0016. Carbon hotkeys, flagsChanged event tap for hold-fn, CGEventPost paste, one permissions module

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
Kestrel needs rebindable global hotkeys (⌥Space, ⌘⇧V, ⇧⌘1/2, ⌃⌥⌘O), hold-fn (Globe) to dictate, and paste into the frontmost app. GPUI has no global hotkey, global key monitoring, event posting or power-assertion API, and its keybindings fire only while a GPUI window has focus. GPUI already brings `objc2` 0.6, `objc2-app-kit` 0.3.2, `objc2-core-graphics`, `block2`, `core-graphics` 0.24.

Measured (report 02, macOS 27.0.1): Carbon `RegisterEventHotKey` registered ⌥Space, ⌥⇧K, ⌘⇧V, ⌘⇧1 and ⌃⌥⌘O from an unsigned binary with no TCC grant (`OSStatus 0`); firing inside a running NSApp was not tested. `global-hotkey` 0.11.0 (2026-12-03) added +35,424 B and 23 crates and uses the same Carbon API on macOS. `CGEventPost` to another app needs Accessibility (`post=false ax=false` for the unsigned CLI). Every `cargo build` is ad-hoc signed with a new cdhash, so TCC grants silently stop matching after each rebuild (TN3127). Running from a terminal charges the terminal for TCC (`screen=true` came from the terminal host).

## Decision
Register global hotkeys with hand-rolled Carbon `RegisterEventHotKey` (~135 LOC, `kEventHotKeyExclusive` to detect conflicts); use `global-hotkey` only for future Windows/Linux backends. Detect hold-fn with a `CGEventTap` at the session tap on the main run loop masked to `flagsChanged` (~100 LOC; active tap → Accessibility, so never request Input Monitoring), and paste by posting ⌘V with `CGEventCreateKeyboardEvent` + `CGEventPost(kCGSessionEventTap)` after reactivating the previous frontmost app, with optional clipboard restore on a one-shot timer. All TCC checks, requests and System Settings deep links go through one `permissions` module (~120 LOC), and dev builds are signed with a stable self-signed identity in a real `.app` bundle with a fixed bundle ID.

## Alternatives considered

### Option A — `global-hotkey` 0.11.0 on macOS
- **What:** tauri-apps cross-platform hotkey crate.
- **Pros:** Maintained; parser and key mapping; Windows/X11 support.
- **Cons:** +35.4 KB, 23 crates (`crossbeam-channel`, `keyboard-types`, `once_cell`, `thiserror`); Windows backend polls with a 50 ms sleep while held; Linux X11 only.
- **Why not:** On macOS it is the same Carbon API we can write in ~135 LOC.

### Option B — CGEventTap or `NSEvent addGlobalMonitor` on keyDown for all hotkeys
- **What:** Watch every key.
- **Pros:** Any chord, including fn chords.
- **Cons:** Wakes the process on every keystroke system-wide; needs Accessibility/Input Monitoring; the global monitor cannot swallow events.
- **Why not:** Works against ~0% idle CPU. Event tap is used only for `flagsChanged`.

### Option C — Listen-only tap for fn
- **What:** `kCGEventTapOptionListenOnly`.
- **Pros:** Cannot disturb input.
- **Cons:** Needs a second prompt (Input Monitoring); still cannot suppress anything.
- **Why not:** Accessibility is needed for paste anyway.

### Option D — `enigo` 0.6.1 for paste
- **What:** Cross-platform input synthesis.
- **Pros:** Windows/X11/libei.
- **Cons:** Pulls `core-graphics` 0.25, duplicating GPUI's 0.24. Size not measured (disk full).
- **Why not:** Overkill for one shortcut. Reconsider for Linux Wayland.

### Option E — AppleScript `keystroke` or AX `kAXSelectedTextAttribute`
- **What:** No CGEvent.
- **Cons:** AppleScript needs Automation permission too and spawns osascript (~100 ms+); AX insertion fails in Electron and terminals.
- **Why not:** AX insertion kept as a possible dictation enhancement only.

## Consequences
- Good: 0 new crates; all sources are run-loop driven, idle cost ~0.
- Bad / tradeoffs: Kestrel cannot be sandboxed. ⌘⇧V steals "Paste and Match Style"; ⌥Space collides with common launchers — defaults must be rebindable and conflicts shown.
- Risks: short fn taps may still open the emoji picker (WindowServer handles Globe below the tap; reports disagree). The reported fix is setting `com.apple.HIToolbox AppleFnUsageType` to 0, with the original saved on disk; live apply needs the private `TISUpdateFnUsageType` (behind a flag via `dlsym`). The UX for that change is open (see README). Secure Event Input blocks taps. macOS 27.3 reportedly renames Accessibility to "System & App Protection Override". Paste restore can race lazy readers — default restore delay ~250 ms, configurable; whether restore is on by default is `Not recorded`.

## Revisit when
- macOS 27.3 ships: re-test the tap and update onboarding copy and deep links.
- Apple adds a public Globe-key API, or deprecates Carbon `RegisterEventHotKey`.
- Linux ships (`global-hotkey` + portal, `enigo` with libei).

## Sources
- `docs/research/02-system-integration.md` §1–§4, §6, §7.
- https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements
- https://developer.apple.com/documentation/appkit/nsevent/addglobalmonitorforevents(matching:handler:)
- https://blog.eternalstorms.at/2024/09/23/keyboard-shortcuts-using-option-and-or-shift-modifiers-only-no-longer-allowed-on-macos-sequoia/ ; https://github.com/feedback-assistant/reports/issues/552 ; https://developer.apple.com/forums/thread/763878
- https://github.com/AmirK-S/TTP/pull/5 ; https://github.com/10xChengTu/input0/blob/master/docs/feature-single-key-hotkey.md ; https://github.com/NirjharBhattacharjee/mockingbird/pull/15 ; https://github.com/jparker2006/lexicon/issues/6 ; https://github.com/sebi75/inputalk/pull/10
- https://docs.wisprflow.ai/articles/5675575363-set-up-wispr-flow-on-macos-27-3 ; https://docs.wisprflow.ai/articles/3152211871-setup-guide
- https://github.com/p0deje/Maccy/blob/master/Maccy/Clipboard.swift
- https://github.com/bvanpeski/SystemPreferences/blob/main/macos_preferencepanes-Ventura.md ; https://github.com/runseal-labs/sealdesk/pull/67
