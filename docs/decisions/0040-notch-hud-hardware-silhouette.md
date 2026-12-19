# 0040. Notch HUD drawn as the camera housing "growing", no Esc keycap

- **Status:** Accepted (height and balance amended by 0053)
- **Date:** 2026-12-19

## Context
The first dictation HUD (`KestrelVoiceHUD` design, ADR-0021/0034) put grey theme-coloured wings beside the notch with a logo tile, level bars, an elapsed timer and an `Esc` keycap. The user reviewed it on hardware: "remove the esc… it doesn't make sense", and "it's not looking proper and good wrt the notch". Facts that constrain the design:
- Notch size is fixed in panel pixels, so its size in points depends on the chosen resolution: ≈185×32 pt on the 14" MacBook Pro and ≈220×38 pt on the 16" at default scaling. MacBook Airs from M2 on are notched too, and some designs use a narrower camera "pill" ([NotchBay](https://notchbay.com/blog/macbook-notch-size/), [DEV: notch rings](https://dev.to/varish_ali/drawing-progress-rings-around-the-macbook-notch-in-swiftui-1ge3), [CrestNotch](https://crestnotch.app/macbook-notch-dimensions)).
- `NSScreen.safeAreaInsets.top` and the gap between `auxiliaryTopLeftArea`/`auxiliaryTopRightArea` give the exact geometry at runtime (ADR-0008).
- Any non-black fill next to the housing shows a seam; the menu bar may be light or dark.
- In hold-fn mode, releasing fn already ends dictation and fn+Esc cancels via the event tap. A clickable keycap duplicated that and was unreachable in toggle mode without the mouse.

## Decision
Draw the HUD as one pure-black path that continues the housing: the HUD is exactly as tall as the notch, with concave top "shoulders" (r ≈ 0.19·h) and rounded bottom corners (r ≈ 0.32·h). It grows a wing of 1.25·h on each side over the 180 ms surface-enter motion; the Kestrel mark sits on the left and 5 live level bars on the right, in the dark palette's tertiary. The window ignores mouse events. Cancel is a global `Esc` grabbed only while the live HUD is up (released on close). A camera pill (gap < 3·h) gets a full capsule around it. With no notch (external displays, older Macs, full-screen spaces) the same content sits in a black 30 pt capsule under the menu bar. The elapsed timer is dropped.

## Alternatives considered

### Option A — Keep the themed wings with timer and Esc keycap
- **What:** The original implementation.
- **Pros:** Matches the Stitch mock-up literally; shows elapsed time.
- **Cons:** Grey wings and hairline borders make a visible seam against the black housing; the keycap invites clicks on a status-level window; too wide (≈104 pt per wing).
- **Why not:** Rejected by the user on hardware.

### Option B — Hard-coded per-model notch table
- **What:** Look up the model and use fixed sizes.
- **Pros:** Predictable.
- **Cons:** Wrong under scaled resolutions and for future models; the runtime APIs already give exact values.
- **Why not:** ADR-0008 forbids hard-coded geometry.

### Option C — Floating HUD below the menu bar on every display
- **What:** Same capsule everywhere.
- **Pros:** One code path.
- **Cons:** Covers content on notched Macs where the notch band is free space.
- **Why not:** Kept only as the fallback when there is no cutout.

## Consequences
- Good: reads as native hardware on dark and light menu bars, 40–48 pt wings, nothing to mis-click, scales to any notch size.
- Bad / tradeoffs: no elapsed timer; Esc is briefly unavailable to other apps while dictating (released immediately after).
- Risks: shoulder/bottom radii are proportional estimates, not Apple-published values — tune on each panel if a seam is visible.

## Revisit when
- Apple publishes notch/island APIs (e.g. a system "live activity" surface on macOS).
- A visible seam is reported on any panel, or users ask for the timer back.

## Sources
- https://notchbay.com/blog/macbook-notch-size/
- https://dev.to/varish_ali/drawing-progress-rings-around-the-macbook-notch-in-swiftui-1ge3
- https://crestnotch.app/macbook-notch-dimensions
- `crates/kestrel-mod-voice/src/hud.rs`
