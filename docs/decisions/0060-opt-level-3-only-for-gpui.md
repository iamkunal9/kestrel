# 0060. opt-level 3 only for GPUI's hot crates; Kestrel's own crates back to "z"

- **Status:** Accepted
- **Date:** 2026-12-20
- **Amends:** 0052 (hybrid opt-level)

## Context
ADR-0052 built `gpui`, `taffy`, `gpui_platform_apple`, `gpui_platform_macos`, `kestrel-ui`, `kestrel-mod-capture` and `kestrel-mod-voice` at `opt-level = 3`. The release binary grew to 8,090,736 B, 298 KB under CI's 8 MiB (8,388,608 B) gate. The pre-release review (2026-12-20) found that most of the code in the three Kestrel crates is cold UI: `voice::pane_view` was 31.7 KB at 3, against 6.0 KB for the similar `clipboard::pane_view` at "z". The hot code they were raised for, `annotate::pixelate` and the voice `Resampler`, runs once per capture or dictation, not per frame. Rust has no stable per-function opt-level, so a crate's hot loop cannot be raised alone without moving it to its own crate.

## Decision
Keep `opt-level = 3` only for `gpui`, `taffy`, `gpui_platform_apple` and `gpui_platform_macos` (the draw/layout path ADR-0052 measured). Build `kestrel-ui`, `kestrel-mod-capture` and `kestrel-mod-voice` at the global `"z"` again. `chacha20poly1305` stays at "z": it runs on the clipboard writer thread once per copy, not on a frame path.

Measured on the same machine (M-series, macOS 27), release profile, default features, `HOME` isolated, `KESTREL_SCROLL_BENCH`, instructions from `proc_pid_rusage` `ri_instructions` over 4 s at 60 fps, two runs each:

| | Before (ADR-0052) | After |
|---|---:|---:|
| Release binary | 8,090,736 B | **7,671,104 B** (−419,632 B; 717,504 B under the gate) |
| Settings › Screenshots, scrolling | 2.95–2.96 M instr/frame | 3.12–3.18 M (+6–7 %) |
| Settings › Voice, scrolling | 3.24–3.29 M | 3.33–3.49 M (+3–7 %) |
| Settings › Keep Awake, scrolling | 3.17–3.21 M | 3.19 M (±0) |
| Settings › General, scrolling | 3.63–3.66 M | 3.64–3.70 M (+1 %) |
| Settings › General, `reuse` floor | 1.85–2.05 M | 1.79 M |

All runs held 60 fps. The lower `reuse` floor comes from the telemetry fix in the same change (the General pane no longer rebuilds every 2 s), not from opt-level.

## Alternatives considered

### Option A — Keep ADR-0052 as is
- **What:** The three Kestrel crates stay at 3.
- **Pros:** 3–7 % fewer instructions per scrolled settings frame; pixelate and resampling 4× faster (ADR-0052).
- **Cons:** 0.42 MB more binary, leaving 298 KB before the CI gate fails.
- **Why not:** The gain is small and lands on code that is not per-frame hot.

### Option B — Move `pixelate` and `Resampler` into a small `opt-level = 3` crate
- **What:** A `kestrel-kernels` crate holding only the hot loops.
- **Pros:** Keeps the 4× loop speed-up at a few KB.
- **Cons:** A new crate and cross-module refactor (voice is owned separately); not measured.
- **Why not:** Not needed for the size budget now. Revisit if capture or dictation latency is reported.

### Option C — Subset the embedded fonts
- **What:** Cut the four TTFs (332,936 B) to Latin plus shortcut glyphs.
- **Pros:** ~230 KB more headroom (review estimate).
- **Cons:** Needs `fonttools`, which is not installed here; risks missing glyphs in user text.
- **Why not:** Deferred; without it the headroom is already 717 KB.

## Consequences
- Good: 0.42 MB smaller binary; the size gate has 717 KB headroom.
- Bad / tradeoffs: settings panes cost up to ~7 % more instructions per scrolled frame; pixelate and resampling are slower again (ADR-0052 measured 4×).
- Risks: the bundle measured by CI drops the `dev-hooks` and `dev-shaders` features, so its size differs slightly from the figure above.

## Revisit when
- Binary within 300 KB of the CI gate again.
- A frame profile shows `kestrel-ui` components dominating draw time, or users report slow capture blur or dictation start.

## Sources
- Pre-release review 2026-12-20 (performance report, finding H3).
- Measurements above: `KESTREL_SCROLL_BENCH=1|reuse KESTREL_OPEN=settings:<pane>`, `proc_pid_rusage(RUSAGE_INFO_V4).ri_instructions` sampled at t = 2.5 s and 6.5 s.
