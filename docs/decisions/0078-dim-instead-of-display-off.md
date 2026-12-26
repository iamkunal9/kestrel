# 0078. Dim the screen while nobody is at the Mac, instead of turning the display off

- **Status:** Accepted
- **Date:** 2026-12-26
- **Supersedes:** 0067

## Context
During a Keep Awake session the display could turn off after the Mac's own delay, and
closed-lid mode turned it off when the lid shut (ADR-0067). The user runs agents on the
Mac: with the display asleep the Mac may lock, and agents that click, take screenshots or
drive a browser get stuck. The user asked for a dimmed screen with the keyboard light off
instead, with the lid open and closed.

## Decision
One setting, "Screen while you're away": **Dim** (default), **Off** (the earlier
behaviour) or **On**. People who had "turn the screen off when idle" on keep Off.

Dim keeps the display assertion and, after the Mac's own display-off delay (5 minutes if
that is "never"), sets the built-in screen to 5 % and the keyboard light to 0. With the lid
closed and no external display it goes to 0 % at once. It waits while another app keeps the
screen on (a video, a call).

- **Brightness** goes through the private DisplayServices and CoreBrightness frameworks,
  looked up at run time. If a symbol is missing, the screen stays on; it never falls back
  to turning the display off under an agent.
- **Automatic brightness** is switched off while dimmed and back on afterwards. Left on,
  the light sensor raised a dimmed screen from 5 % to 21 % by itself, and macOS learned
  5 % as the user's preference for that light. The old level is always put back, whatever
  the screen shows by then. Brightness turned up by hand while dimmed counts as a person.
- **Waking:** NSEvent monitors report real input only. Events posted by another program
  carry its process id (`kCGEventSourceUnixProcessID`); hardware events carry 0. The
  monitors run only while waiting to dim (removed for 30 s after each real event) and
  while dimmed. `HIDIdleTime` alone is not enough: a trial on this Mac showed that
  simulated input posted at the HID tap resets it.
- **Without Accessibility** key presses are invisible to the monitors, so the idle clock
  decides and agents' clicks wake the screen. The same clock covers password fields and
  the lock screen, checked once a second while dimmed.
- **Recovery:** the old levels are written to `screen-dim` in the data folder before
  dimming. `kestrel --restore-screen <pid>` waits in the kernel (kqueue) for Kestrel to
  exit and restores them after a crash; the next launch does it too.

## Alternatives considered

### Option A — Keep turning the display off (ADR-0067)
- **What:** No change.
- **Pros:** Public tools only; saves the most power.
- **Cons:** May lock the Mac; agents that use the screen stop.
- **Why not:** It is the problem reported. It stays available as "Off".

### Option B — Cover the screen with a black window
- **What:** A full-screen overlay instead of the backlight.
- **Pros:** Public API.
- **Cons:** The backlight stays on, and agents' screenshots and clicks would hit the
  overlay.
- **Why not:** Saves little and breaks the use case.

### Option C — Wake on any input
- **What:** Use the system idle clock only.
- **Pros:** No event monitors, no permission.
- **Cons:** Every click made by an agent lights the screen up.
- **Why not:** Kept only as the fallback without Accessibility.

## Consequences
- Good: agents keep a normal, awake screen. Measured on an M2: brightness 63 % → 5 % → 63 %
  and the keyboard light with its automatic setting restored exactly, also after
  `kill -9`; 0.03 s CPU per minute while dimmed; the helper uses 2.1 MB while dimmed.
- Bad / tradeoffs: the Mac stays unlocked while dimmed; the setting says so. Dimming saves
  less power than display sleep (not measured). External displays are left alone.
- Not yet verified live: telling agents' clicks apart with Accessibility granted, and the
  lid-closed path. Both need the user at the Mac.
- Risks: private frameworks can change in a macOS update; then Dim acts like On.

## Revisit when
- macOS offers public brightness control, or a macOS update breaks either framework.
- Users ask for external displays (DDC).

## Sources
- `CGEventField.eventSourceUnixProcessID`, `NSEvent.addGlobalMonitorForEvents`,
  `IsSecureEventInputEnabled`, `man pmset` (`-g assertions`), `man kqueue` (`NOTE_EXIT`).
