# 0008. Display-aware placement: notch, safe area and per-screen geometry queried at runtime

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
User: "each binary will run on different macOS, having different notches and all the stuff." The Voice HUD design (`design/stitch/renders/KestrelVoiceHUD.png`) places a pill flush around the camera housing at top-centre; the popover anchors under the status item (~416 px wide); the clipboard quick-paste is centred. Real hardware varies: notched MacBooks (menu bar ~37 pt, notch width differs by model), non-notched Macs and external displays (~24 pt menu bar), mixed scale factors (1×/2×), multiple displays, menu bar auto-hide, and status items that macOS hides behind the notch when crowded.

## Decision
All window placement goes through a `DisplayInfo` service that, per screen and at the moment of showing, reports frame, visible frame, scale factor, menu-bar height and notch geometry (from `safeAreaInsets` and the auxiliary top-left/right areas on macOS 12+). The HUD hugs the notch when one exists and otherwise falls back to a top-centre pill under the menu bar; the popover anchors to the status-item button's frame on whichever screen holds it, clamped to the visible frame. Re-layout on screen-parameter-change notifications. Nothing uses hard-coded pixel offsets.

## Alternatives considered

### Option A — Hard-coded positions for "a MacBook with notch"
- **What:** Fixed offsets like the mock-up.
- **Pros:** Trivial.
- **Cons:** Wrong on every other display.
- **Why not:** Explicitly rejected by the user's requirement.

### Option B — HUD as a normal floating window at screen centre
- **What:** Avoid the notch entirely.
- **Pros:** Simpler, portable.
- **Cons:** Obstructs the workspace; design says "Workspace stays 100% unobstructed".
- **Why not:** Contradicts the design; kept only as the fallback on unusual displays.

## Consequences
- Good: correct on all Macs; same service later maps to Windows taskbar/DPI.
- Bad / tradeoffs: needs testing on notched + external + mixed-DPI setups.
- Risks: Apple can change notch APIs; status item may be hidden behind the notch — fall back to centring the popover under the menu bar.

## Revisit when
- Apple changes notch/safe-area APIs, or Dynamic-Island-like UI APIs appear on macOS.

## Sources
- Apple: NSScreen `safeAreaInsets`, `auxiliaryTopLeftArea`, `auxiliaryTopRightArea` (macOS 12+).
- `design/stitch/renders/KestrelVoiceHUD.png`, `QuipBarMenuPopover.png`.
