# 0067. Turn the display off while the lid is closed in closed-lid mode

- **Status:** Superseded by 0078
- **Date:** 2026-12-20

## Context
Closed-lid mode (ADR-0066) sets `pmset -a disablesleep 1`. A Keep Awake session also
holds `PreventUserIdleDisplaySleep` unless "allow display sleep" is on. With the lid shut
and no external monitor, that display hold kept the built-in panel and keyboard backlight
lit: power and heat for a screen nobody can see. The user asked for the display and
keyboard lights to go off while the work keeps running.

## Decision
While closed-lid mode holds a session, watch the lid through IOKit's power-management
interest notification on `IOPMrootDomain` (`kIOPMMessageClamshellStateChange`, delivered
on the main run loop; no polling). On close, if no external display is active, release the
session's display assertion and run `pmset displaysleepnow` (no admin rights); the
keyboard backlight follows the display. On open, take the display assertion again. The
session's system and display holds are now two separate assertions so one can be dropped.
If the session starts with the lid already closed, it acts once at start
(`AppleClamshellState`).

## Alternatives considered

### Option A — Keep only the display assertion release
- **What:** Drop the display hold on close and let the normal display-sleep timer act.
- **Pros:** No process spawn.
- **Cons:** The panel stays lit for the full display-sleep delay (minutes).
- **Why not:** The point is to go dark at once.

### Option B — Control the keyboard backlight directly
- **What:** Private CoreBrightness `KeyboardBrightnessClient`.
- **Pros:** Explicit control.
- **Cons:** Private API; breaks across macOS versions.
- **Why not:** Display sleep already turns the backlight off.

### Option C — Poll the lid state
- **What:** Read `AppleClamshellState` on a timer.
- **Why not:** Engineering rule: no polling where an OS event source exists.

## Consequences
- Good: The screen and keyboard light go dark when the lid shuts; work keeps running. No
  new crate (IOKit/CoreGraphics FFI, ~150 lines including the watcher).
- Bad / tradeoffs: With an external monitor attached the display hold stays (by design:
  that is real clamshell use).
- Risks: If macOS stops sending the clamshell message under `disablesleep`, the display
  falls back to the previous behaviour (lit); nothing breaks.

## Revisit when
- macOS offers a public "lid closed, stay awake" API, or the message stops arriving.

## Sources
- IOKit `IOPMLib.h` / `IOPM.h` (`kIOPMMessageClamshellStateChange`, `kClamshellStateBit`).
- `man pmset` (`displaysleepnow`).
