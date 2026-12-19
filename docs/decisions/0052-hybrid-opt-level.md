# 0052. Hybrid optimisation: opt-level 3 for hot crates, "z" for the rest

- **Status:** Accepted (crate list narrowed by 0060)
- **Date:** 2026-12-19
- **Amends:** 0014 (release profile)

## Context
ADR-0014 built everything at `opt-level = "z"` (smallest). Two independent reviews measured what that costs (`docs/reviews/2026-12-19-perf-review-a.md`, `docs/reviews/2026-12-19-perf-review-b.md`, 2026-12-19, M2, macOS 27.0.1):
- **Review A:** with `gpui`, `taffy`, `gpui_platform_apple`, `gpui_platform_macos` and `kestrel-ui` at 3, GPUI draw+present was 20–25 % lower on Settings › General and Voice and 15–20 % lower on the popover. Stripped binary went from 6,471,056 to 7,622,576 B.
- **Review B:** at "z", `pixelate` ran 4.25× and the audio `Resampler` 4.17× slower than at 3.
The user asked for the app to be "faster and smoother with the least system usage".

## Decision
Keep `opt-level = "z"` globally; override to 3 for `gpui`, `taffy`, `gpui_platform_apple`, `gpui_platform_macos`, `kestrel-ui`, `kestrel-mod-capture` (pixel loops) and `kestrel-mod-voice` (DSP). Measured after merge: release binary 6.47 → **8.10 MB** (+1.63 MB); idle footprint 8.5 → **10 MB**, ~0 % CPU; renders 0.01–0.27 ms and frames 0.6–3.8 ms on popover/settings.

## Alternatives considered

### Option A — Stay at "z" everywhere
- **What:** ADR-0014 as is.
- **Pros:** Smallest binary (6.47 MB) and footprint (8.5 MB).
- **Cons:** 15–25 % slower frames; 4× slower image redaction and resampling.
- **Why not:** The user prioritised speed and smoothness; the cost is ~1.6 MB on disk and ~1.5 MB RAM.

### Option B — `opt-level = 3` everywhere
- **What:** Optimise all crates for speed.
- **Pros:** Fastest everything.
- **Cons:** Not measured (review A declined: ~1.6 GB of build artefacts with < 4 GB free); expected binary well above 10 MB for code that is not hot.
- **Why not:** Most crates are not on a hot path.

## Consequences
- Good: smoother frames and faster capture/voice processing.
- Bad / tradeoffs: binary 8.1 MB exceeds the PLAN's ≤ 8 MB guide by ~0.1 MB; idle +1.5 MB.
- Risks: GPUI upgrades may change which crates are hot — re-measure.

## Revisit when
- Binary > 9 MB, or idle footprint > 15 MB.
- Profiling shows another crate dominating frame time.

## Sources
- `docs/reviews/2026-12-19-perf-review-a.md` §"Hybrid opt-level", `docs/reviews/2026-12-19-perf-review-b.md` B1; measurements in this ADR's Decision.
