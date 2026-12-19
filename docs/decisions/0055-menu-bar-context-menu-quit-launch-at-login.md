# 0055. Menu-bar context menu, visible Quit, launch at login chosen during onboarding

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
The user, 2026-12-20: there was "nothing to turn it off" once Kestrel was running, and they asked whether it auto-starts at boot. Launch at login existed only as one row in Settings › General (ADR-0037). Quitting needed ⌘Q inside the popover or typing "Quit" in search, both undiscoverable. macOS menu-bar apps conventionally show a native menu on right-click / Control-click of their icon with Settings, Launch at Login and Quit.

## Decision
- **Right-click / Control-click menu:** a native NSMenu on the status item with the version, Open Kestrel, Settings… (⌘,), a Launch at Login checkmark, and Quit Kestrel (⌘Q). It opens with the standard "attach menu, performClick, detach" pattern, so it appears exactly where system menu-bar menus appear. Left-click still toggles the popover.
- **Power button:** a power icon button in the popover header next to Settings, with tooltips "Settings ⌘," and "Quit Kestrel ⌘Q".
- **Onboarding:** the welcome window has a "Launch Kestrel at login" checkbox, **on by default**, applied when the user clicks Get Started or Open Settings. It is disabled outside the signed bundle, because SMAppService needs the bundle.

## Alternatives considered

### Option A — Quit only via ⌘Q / search
- **What:** Status quo.
- **Pros:** No UI.
- **Cons:** Users can't find it.
- **Why not:** Reported by the user as missing.

### Option B — Launch at login silently on first run
- **What:** Register without asking.
- **Pros:** Zero friction.
- **Cons:** macOS shows a "Login Item Added" notification anyway; surprising without consent.
- **Why not:** A visible default-on checkbox is clearer and equally fast.

### Option C — Custom GPUI context menu
- **What:** Draw our own menu window.
- **Pros:** Themed.
- **Cons:** Re-implements keyboard navigation, accessibility and positioning that NSMenu gives for free; looks non-native.
- **Why not:** The native menu is the platform convention.

## Consequences
- Good: discoverable Quit and Launch at Login in the places Mac users look.
- Bad / tradeoffs: a power button in the popover can be clicked by accident (it quits immediately).
- Risks: on Windows/Linux the context menu needs the tray-icon equivalent (ADR-0004).

## Revisit when
- Accidental quits are reported → add confirmation or move Quit into an overflow menu.

## Sources
- User feedback 2026-12-20; Apple HIG "The menu bar" (menu bar extras).
