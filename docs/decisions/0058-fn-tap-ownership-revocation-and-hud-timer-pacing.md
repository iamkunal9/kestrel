# 0058. Voice: fn tap owns its port, stops on a revoked grant; HUD redraws from a timer

- **Status:** Accepted
- **Date:** 2026-12-20
- **Amends:** 0041 (fn tap), 0050 (item 4, HUD pacing)

## Context
Pre-release reviews (pre-release reviews A–D) found three problems in hold-to-dictate.

- **Use-after-free in `FnTap`.** `run()` released the tap's `CFMachPort` when its thread exited. `FnTap::drop` then called `CFMachPortInvalidate` on the same pointer, from another thread. The thread exits on its own when the port is invalidated (a revoked permission, a WindowServer restart), so `Drop` could run long after the release. Normal shutdown raced the two calls. `CFMachPortCreateRunLoopSource` was not null-checked. Found by inspection and confirmed by the lead; not reproduced as a crash.
- **Active tap re-enabled after revocation.** On `kCGEventTapDisabledByTimeout` or `…ByUserInput` the callback always re-enabled the tap. With only Accessibility granted the tap is active (in the event path, sees every keyDown). Revoking Accessibility from an app that keeps an active session tap is a known cause of system-wide keyboard stalls. `ensure_fn_monitor` returned early while a monitor existed, so a permission change never stopped or upgraded a running tap. When the tap thread ended, the dictation task left the dead monitor in place.
- **HUD cost while dictating.** ADR-0050 paced the HUD with a chain of `on_next_frame` callbacks. A pending callback counts as frame demand in GPUI 0.3.0, so the display link never pauses while the HUD is up. Reviewer C measured 32.5 M instructions/s, ~4 % CPU and 123 wakeups/s listening, and 29 M/s and 122.5 wakeups/s transcribing (release, `KESTREL_OPEN=voice-hud`). The same 120 Hz ticks run when the bars do not move: a debug build measured 130 wakeups/s with flat levels. Each frame also rebuilt `Palette::dark()` and re-tessellated the unchanged silhouette path.

## Decision
1. **The owner holds its own references.** `run()` `CFRetain`s the port (as it already did the run loop) before handing it to `FnTap`. `Drop` invalidates, stops and wakes, joins the thread, then releases both. A null run-loop source fails the start cleanly.
2. **Re-enable only with the grant the tap runs on.** Listen-only needs Input Monitoring; the active fallback needs Accessibility (live TCC check, only on a disable event). Otherwise the callback invalidates the port. The run loop finishes, the thread tears down and drops the event sender. The dictation task sees the channel close, drops the monitor and sets the failed-start latch. The next permission refresh with different grants starts a new tap. `ensure_fn_monitor` also replaces a running tap whose grant is gone, and an active fallback once Input Monitoring is granted.
3. **HUD redraws from a timer after the entry animation.** The 180 ms entry animation still uses `request_animation_frame`. After that, a GPUI timer ticks every 50 ms while listening (the level meter's own 20 Hz) and every 80 ms while transcribing. It calls `notify` only if the frame would look different. It stops when dictation goes idle or the window closes. `Palette::dark()` is built once (`OnceLock`); the silhouette `Path` is cached by origin and edges.

## Alternatives considered

### Option A — Keep display-link pacing (ADR-0050)
- **What:** The `on_next_frame` chain.
- **Pros:** About 123 wakeups/s during speech, fewer than the timer.
- **Cons:** Wakes 120 times a second even when nothing moves. It used more instructions and CPU in every measured case.
- **Why not:** The lead asked for a timer. Instructions and CPU matter more than the wakeup count during speech.

### Option B — 33 ms timer
- **What:** The interval the lead suggested.
- **Why not:** Levels only change at 20 Hz, so a third of the ticks find nothing new and only add wakeups.

### Option C — 66 ms / 100 ms ticks (15 / 10 fps)
- **What:** Fewer drawn frames.
- **Pros:** Debug build: 30.5 M instr/s and 140 wakeups/s listening; 21 M/s and 126/s transcribing.
- **Why not:** Drops level updates. Kept as the next step if HUD CPU still matters.

### Option D — Hybrid: display link while the bars move, timer while they stand still
- **Why not:** More state for a few percent of wakeups during speech. Instructions would rise again.

## Consequences
- Good: Release build, same metric and hook as Reviewer C: listening 32.5 → 25.6 M instructions/s and ~4 → ~1.8 % CPU. Transcribing 29 → 19.7 M/s. Flat levels (`voice-hud:quiet`, new dev hook): 130 → 22 wakeups/s (debug before, release after: 3.4 M instr/s). The tap port can no longer be used after free. A revoked grant takes the active tap out of the event path, and hold-fn recovers after the grant returns.
- Bad / tradeoffs: Wakeups while the bars move are not lower: 145–157/s listening and 131–135/s transcribing, against 123/s before. Each drawn frame resumes and re-pauses the display link (ADR-0050 Option A measured the same). Revoking a grant mid-dictation drops the tap; the watchdog's `fn_key_held` poll still ends a fn-triggered dictation.
- Risks: The repeated start/drop test exercises the tap path only when the test runner has Input Monitoring or Accessibility. Without a grant (CI, this machine's terminal), it exercises only the refusal path. The lifetime argument is in the code comments.

## Revisit when
- GPUI exposes a per-window display-link rate or an idle-pause hysteresis: re-measure speech wakeups.
- HUD CPU while dictating still matters: Option C.

## Sources
- pre-release review C C1, C4; pre-release review A H3; pre-release review D #8, #22.
- `gpui-0.3.0/src/window.rs` (`on_request_frame`: `has_next_frame_callbacks` is frame demand); `gpui_platform_apple-0.3.0/src/display_link.rs`.
- Measurement: `proc_pid_rusage(RUSAGE_INFO_V4)`, `ri_instructions` and `ri_pkg_idle_wkups + ri_interrupt_wkups` over 5 s, 4 s after launch, isolated `HOME`, `KESTREL_OPEN=voice-hud[:transcribing|:quiet]`.
