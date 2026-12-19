# 0049. No 30 fps cap on interactive windows

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
GPUI 0.3.0 `WindowOptions` defaults `inactive_frame_interval` and `low_power_frame_interval` to 33.3 ms (`gpui-0.3.0/src/platform.rs:3034-3035`). `None` disables a limit; the longest applicable interval wins (`window.rs:1666-1678`). So in Low Power Mode, and whenever a window is not key and input arrives slower than about 60 events/s (hover-scrolling settings while another app is frontmost, discrete mouse wheels), Kestrel windows drew at 30 fps. Review A observed one Screenshots-pane run drop to 51 fps with 103 frames at 33.3 ms while draw + present took 0.5 ms. Kestrel windows draw only on demand, so the cap saves nothing while they are idle.

## Decision
The popover, quick paste, settings and onboarding windows set `inactive_frame_interval: None` and `low_power_frame_interval: None`. `thermal_frame_interval` keeps its default (60 fps cap under serious thermal pressure). Windows owned by other modules (capture overlay, annotator, HUD, toast, pinned shots) are outside this change.

## Alternatives considered

### Option A — Keep the defaults
- **What:** 30 fps while inactive or in Low Power Mode.
- **Pros:** Fewer frames during sustained animation on battery.
- **Cons:** Visible stutter when scrolling these windows; they have no idle animation to save.
- **Why not:** The cap costs smoothness and saves no energy here.

### Option B — Lower caps (e.g. 16.7 ms) instead of none
- **What:** Cap at 60 fps.
- **Pros:** Bounds frame rate on 120 Hz displays.
- **Cons:** Halves ProMotion smoothness.
- **Why not:** Frames are demand-driven; the display link already bounds the rate.

## Consequences
- Good: scrolling stays at display rate in Low Power Mode and while the window is not key.
- Bad / tradeoffs: in Low Power Mode, continuous scrolling uses up to twice the frames it did.
- Risks: a future animation in these windows would run uncapped on battery; give it its own cap.

## Revisit when
- A continuously animating element is added to one of these windows.
- Energy measurements on battery show these windows as a top consumer.

## Sources
- `docs/reviews/2026-12-19-perf-review-a.md` (S3), 2026-12-19.
- `gpui-0.3.0/src/platform.rs:2865-2881, 3034-3036`; `gpui-0.3.0/src/window.rs:1666-1717`.
