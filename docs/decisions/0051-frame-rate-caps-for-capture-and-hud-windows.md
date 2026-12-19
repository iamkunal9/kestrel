# 0051. No 30 fps caps on the capture overlay, annotator, pins and voice HUD

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
GPUI 0.3.0 `WindowOptions` caps a window's frame rate in three cases (`gpui-0.3.0/src/platform.rs:3034-3036`, applied in `window.rs` `minimum_frame_interval`):
- `inactive_frame_interval` 33.3 ms: the window is not key and input arrives at fewer than 60 events/s.
- `low_power_frame_interval` 33.3 ms: macOS Low Power Mode is on.
- `thermal_frame_interval` 16.7 ms: thermal state is serious or critical.

The longest applicable interval wins. Every Kestrel window used the defaults (performance review A, S3). As a result:
- The selection overlays on the displays without focus ran at 30 fps.
- Annotator and pin drags ran at 30 fps in Low Power Mode.
- The HUD is never key, so its entry animation always ran at 30 fps.

All of these windows draw only on input or animation, so the caps saved nothing while idle.

## Decision
The capture overlay, annotator, pinned shot and voice HUD set `inactive_frame_interval: None` and `low_power_frame_interval: None`. They keep the thermal default. The HUD paces its live redraws itself (≤ 30 fps, only on visible change; ADR-0050). The toast keeps the defaults, because it is static. The app-shell windows (popover, settings, quick paste, onboarding) belong to the shell and are out of scope here.

## Alternatives considered

### Option A — Keep the defaults
- **Pros:** Saves energy in Low Power Mode during drags.
- **Cons:** Selection and drawing visibly lag at 30 fps.
- **Why not:** These are short, user-driven interactions; energy while idle is unchanged.

### Option B — Also drop the thermal cap
- **Why not:** Under serious thermal pressure 60 fps is still allowed; it is a safety limit worth keeping.

## Consequences
- Good: Drags and the HUD's entry animation run at the display rate on every display and in Low Power Mode.
- Bad / tradeoffs: Slightly more energy per drag in Low Power Mode.
- Risks: None known. The settings only take effect while a window has frame demand.

## Revisit when
- GPUI changes the semantics of these fields, or a surface gains a continuous animation.

## Sources
- `docs/reviews/2026-12-19-perf-review-a.md` S3; `gpui-0.3.0/src/platform.rs` `WindowOptions`; `gpui-0.3.0/src/window.rs` `minimum_frame_interval`.
