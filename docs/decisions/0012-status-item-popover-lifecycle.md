# 0012. Hand-rolled NSStatusItem, create/destroy popover, borderless patch for notch HUD

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
GPUI 0.3.0 has no tray/status-item API (grep for `NSStatusBar`/`StatusItem` finds nothing), no `set_position` for open windows, and creates every window — even with `titlebar: None` — with `NSWindowStyleMask::Titled`. `objc2-app-kit` 0.3.2 is already in GPUI's dependency tree.

Measurements (reports 01 and 06, `phys_footprint`):
- Status item, no window ever opened: 10.7–11.1 MB (report 01: 11.5 MB). Status item visible 66–98 ms after `main` (warm).
- Popover open: 26–28.5 MB. First open 55–80 ms warm; 450–880 ms with `runtime_shaders` on a cold shader cache.
- Popover closed (window destroyed): 18.0–19.3 MB. Reopen after close: 11–28 ms.
- Popover hidden (`orderOut:`, kept alive): 26.3–27.0 MB; reopen 0.4–1.5 ms.
- Idle CPU after close ~0.04% (~1 wakeup/s).

A GPUI `PopUp` requested at y=0 was placed at y=33 (below the menu bar) because AppKit clamps titled windows; `setFrame:display:` was still clamped. Switching the style mask to borderless + non-activating placed it flush at the top, hugging the notch (measured on a notched MacBook Air: notch 179 pt wide, 32 pt tall).

## Decision
Install the menu-bar icon with a hand-rolled `NSStatusItem` via `objc2-app-kit` (~70 LOC) that sends click anchors into GPUI through a channel; use `tray-icon` only for future Windows/Linux backends. Create the popover (`WindowKind::PopUp`, no titlebar, transparent) on click and destroy it with `remove_window()` on dismiss (resign-key, Esc, outside click); the settings window, voice HUD and annotator are likewise created per use and destroyed after. For the notch-hugging HUD, patch the window's style mask to borderless + non-activating via `HasWindowHandle` (~10 LOC) behind `Shell::make_overlay`, falling back to a plain `PopUp` pill under the menu bar on non-notched displays.

## Alternatives considered

### Option A — `tray-icon` 0.28.0 (released 2026-12-03)
- **What:** Cross-platform tray crate.
- **Pros:** Win32 and Linux (`libappindicator`/`ksni`) support; menus via `muda`.
- **Cons:** Pulls `muda` 0.22 (we use a GPUI popover, not a menu), `crossbeam-channel`, `png`; its own event channel must be bridged into GPUI; coarse rect reporting.
- **Why not:** The macOS version is ~70 LOC by hand, +33 KB, zero new crates. Use it for Windows/Linux only.

### Option B — Native `NSMenu` instead of a popover
- **What:** Classic status-bar menu.
- **Pros:** Zero UI code.
- **Cons:** Doesn't match the rich popover design.
- **Why not:** Design mismatch (ADR-0006).

### Option C — Keep the popover hidden instead of destroying it
- **What:** `orderOut:` on dismiss, `orderFrontRegardless` on open.
- **Pros:** Reopen in 0.4–1.5 ms vs 11–28 ms.
- **Cons:** Stays at 26.3–27.0 MB vs 18.0–19.3 MB — over the 25 MB budget (ADR-0014).
- **Why not:** ~9 MB for a saving that is below one 120 Hz frame pair. Optional refinement: keep hidden for <10 s after a close, then destroy on a timer.

### Option D — Separate tiny `NSPanel` hosting GPUI's view for the HUD
- **What:** Own the HUD window natively.
- **Pros:** Stays inside AppKit's contract.
- **Cons:** More FFI than the 10-line style-mask patch.
- **Why not:** Not needed while the patch works; kept as the fallback.

## Consequences
- Good: idle stays at ~11 MB before first open and ~19 MB after; zero new crates on macOS.
- Bad / tradeoffs: 11–28 ms reopen; clicking the status item while open needs a debounce ("closed < 250 ms ago → don't reopen").
- Risks: changing the style mask under GPUI is unsupported and must be re-tested on every GPUI upgrade; AppKit clamping behaviour could change. Pre-warming the popover would leave the 19 MB baseline instead of 11 MB, so if added it is a setting, default off.

## Revisit when
- GPUI adds a tray API, a borderless/overlay window option, or `Window::set_bounds` with unclamped semantics.
- A right-click native `NSMenu` becomes necessary (~30 LOC more).
- Idle footprint with the popover closed exceeds 20 MB (report 06 trigger) or 25 MB (budget).

## Sources
- `docs/research/01-ui-shell.md` §2, §3, §4, "Open risks".
- `docs/research/06-architecture-build.md` §4 (measurements and window lifecycle policy).
- https://github.com/tauri-apps/tray-icon ; https://developer.apple.com/documentation/appkit/nsscreen/safeareainsets
