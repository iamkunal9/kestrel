# 0050. Voice and Keep Awake: no OS or file-system work in `render`, async fn-tap start, HUD paced by the display link, ephemeral model downloads

- **Status:** Accepted (HUD pacing changed by 0058)
- **Date:** 2026-12-19
- **Amends:** 0041 (fn tap), 0042 (streaming downloads)

## Context
Two performance reviews of `3e846d0` (`docs/reviews/2026-12-19-perf-review-a.md`, `docs/reviews/2026-12-19-perf-review-b.md`) found the following in the voice and keep-awake modules. GPUI re-runs a window's `render` on every scroll event, so anything slow in `render` slows scrolling.
- `dictation::ensure_fn_monitor` ran from the voice card's and the voice pane's `render`. When the tap failed to start, every frame retried it: a thread spawn plus a blocking main-thread handshake while that thread made two TCC calls of about 10 ms each. Review A measured a popover `render` p50 of 8.8 ms and a Voice pane max of 290 ms, with one warning logged per frame.
- `FnKeyMonitor::start` blocked the main thread for that handshake at activation, right after launch.
- The voice HUD redrew from a 50 ms GPUI timer: 140.8 interrupt wakeups/s and 2.5 % CPU (release build, `KESTREL_OPEN=voice-hud`, 10 s, `proc_pid_rusage`).
- The Voice pane ran 6 `stat` calls per frame, rebuilt the models-folder label from `$HOME` per frame, and re-read CFPreferences and the backup file when its 2 s cache expired. "Take over" and "Restore" left the old value showing for up to 2 s.
- The Keep Awake pane called `IOPSCopyPowerSourcesInfo` per frame. `display_name` called Launch Services (up to 2.9 ms cold) per frame in the pane and in the card's status text.
- `watch_download`'s directory walk (up to 5,000 entries, every 5 s) and the CLI trigger's `proc_listallpids` scan (every 10 s) ran on the main thread.
- Model downloads used `defaultSessionConfiguration`, so NSURLCache could keep a second copy of a model of up to 466 MB. They also used an unbounded channel between the delegate queue and the reader, and one unbuffered `write(2)` per received piece.

## Decision
1. **No fn-tap work in `render`.** The tap starts from `activate`, after a permission refresh and after a voice settings toggle. `FnKeyMonitor::start` runs on GPUI's background executor and its result is awaited in `cx.spawn`. A failed start sets a latch holding the (Input Monitoring, Accessibility) grants seen at the time. Only a refresh with different grants or a settings toggle clears it.
2. **Cached OS state for rendering.** The `Voice` global holds each model's installed and partial state, re-read on a background thread at activation, when the pane opens, and after a download ends or a delete. Deletes also run on a background thread. `globe::cached()` does no I/O; `globe::refresh()` runs after Set and Restore and with the model refresh. Keep Awake keeps the last battery reading, updated at activation, when the pane opens and on each power-source event. App display names are cached per process and resolved on a background thread when the trigger is armed or the pane opens. "Pane opens" means the pane renders in a new settings window or after more than 3 s without rendering, which is longer than the shell's 2 s telemetry tick.
3. **Keep Awake polls off the main thread**, at `Priority::Low`.
4. **HUD redraws from the display link.** There is no timer. While the HUD is listening or transcribing it registers `on_next_frame` and redraws only when ≥ 30 ms have passed and the HUD would look different: a different phase, mic state, or bar height in whole points. Levels arrive at 20 Hz. The dev hook's synthetic levels and the transcribing wave are stepped at the same 20 Hz. This also fixes a frozen transcribing wave: epoch seconds as `f32` have a 128 s resolution.
5. **Downloads:** `ephemeralSessionConfiguration`, `sync_channel(16)` between the delegate queue and the reader (backpressure), and a 256 KB `BufWriter` on the `.part` file, flushed after every chunk so resume still reads the true length.

## Alternatives considered

### Option A — Keep the 50 ms timer, add change detection
- **What:** The timer keeps firing; `notify` only when the bars change.
- **Pros:** In silence it costs only the timer: ~40 wakeups/s.
- **Cons:** Each drawn frame costs ~7 wakeups: the timer thread, the hop to main, the display link resuming, the draw, then one idle tick to pause it again. A debug build measured 139.9/s at 20 fps.
- **Why not:** Worse during speech, which is when the HUD is up. The lead asked for display-link pacing.

### Option B — `request_animation_frame` on every frame (≤ 60 fps)
- **What:** Plain continuous animation.
- **Pros:** Simplest.
- **Cons:** It draws 60 frames/s of content that changes 20 times a second.
- **Why not:** Draws are what cost CPU: 20 fps cost ~1.9 % of a core versus 0.6 % for ticks alone (debug, measured).

### Option C — Lower the display link rate (`preferredFrameRateRange`)
- **What:** Make the HUD's CADisplayLink tick at 20–30 Hz.
- **Why not:** GPUI 0.3.0 creates the link inside `gpui_platform_macos` and does not expose it.

### Option D — Keep the 2 s TTL for the Globe key
- **Why not:** It shows a stale value after the user's own click and still does I/O in `render` every 2 s while scrolling.

## Consequences
- Good: Voice pane `render` mean 0.34 → 0.21 ms; Keep Awake pane 0.78 → 0.24 ms (release, `KESTREL_RENDER_TIMING=1`, same session). A refused tap is tried once per grant change, not once per frame. Downloads no longer duplicate the model in the URL cache.
- Bad / tradeoffs: The display link ticks at 60 Hz while the HUD animates, and each tick costs ~2 wakeups, so HUD wakeups have a floor of ~120/s. Measured 140.8 → 121–124 wakeups/s at ~21 drawn frames/s. CPU did not fall: an interim release build of this design at 30 fps measured 2.8 % against 2.5 % for the old one. Drawn frames cost the CPU (~0.09 % per frame/s), and the ticks add ~0.6 %. CPU falls only while the bars stay still. The Battery row shows "Reading battery…" until the first background read lands, which happens at activation.
- Risks: A model file changed outside Kestrel while the pane stays open shows the old state until the pane is reopened.

## Revisit when
- GPUI exposes a per-window display-link rate: cap the HUD link at 20–30 Hz.
- HUD CPU while dictating matters more than smooth bars: drop to 10–15 fps.

## Sources
- `docs/reviews/2026-12-19-perf-review-a.md` S2, #2, #5, #6; `docs/reviews/2026-12-19-perf-review-b.md` S1, S4, E2, A2.
- `gpui-0.3.0/src/window.rs` (`on_next_frame`, `request_animation_frame`, frame pacing); `gpui_platform_apple-0.3.0/src/display_link.rs` (demand-driven `CADisplayLink`).
