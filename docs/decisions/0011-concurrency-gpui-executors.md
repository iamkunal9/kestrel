# 0011. Concurrency: GPUI executors only, Obj-C callbacks bridged through the main run loop

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
Targets (ADR-0003): ~0% idle CPU, idle footprint < 25 MB, few dependencies. GPUI 0.3.0 already runs `async-task` executors on GCD (`AppleDispatcher`) and exposes `App::spawn` (main thread, `app.rs:2712`), `AppContext::background_spawn` (worker pool, `gpui.rs:238`), `background_executor().timer()` (`executor.rs:200`), `ForegroundExecutor::spawn_when_idle`, and `ForegroundExecutor::to_send()` for cross-thread hops. A `Task` is cancelled on drop. GPUI's main thread runs the NSApplication run loop, and GPUI itself bridges NSNotificationCenter thermal/power observers into its executor with a channel (`gpui_platform_apple/src/process_info.rs`).

The OS event sources Kestrel needs (NSNotificationCenter/NSWorkspace notifications, CGEventTap, Carbon hotkeys, IOPS power sources) can all attach to the main CFRunLoop; ScreenCaptureKit and SpeechAnalyzer deliver completion handlers on system queues; audio arrives on Apple's realtime thread.

## Decision
Use only GPUI's executors (`cx.spawn`, `cx.background_spawn`, GPUI timers); no tokio, async-std or smol runtime. Bridge Obj-C callbacks by attaching sources to the main run loop (or using completion blocks) that only enqueue into `futures::channel::mpsc`, drained by one `cx.spawn` loop per source (or `SendForegroundExecutor::spawn`); no thread per module.

## Alternatives considered

### Option A — tokio (`rt-multi-thread`)
- **What:** Add a tokio runtime for async I/O and timers.
- **Pros:** Large ecosystem (reqwest etc.).
- **Cons:** A second thread pool (≈ ncpu idle threads, each with its own stack), ~30+ crates and ~300–600 KB [estimate], cross-runtime wakeups.
- **Why not:** Nothing in scope needs it; HTTP can use NSURLSession via objc2 (ADR-0021) or `gpui_http_client` on `background_spawn`.

### Option B — `smol` / `async-std`
- **What:** A lighter second runtime.
- **Pros:** Smaller than tokio; `smol` is already an optional GPUI dep (hot-reload only).
- **Cons:** Still a second reactor.
- **Why not:** Duplicates what GPUI already provides.

### Option C — A thread per module with blocking loops
- **What:** Each module owns a thread that sleeps/polls.
- **Pros:** Simple mental model.
- **Cons:** ~0.5 MB stack reservation per thread plus periodic wakeups.
- **Why not:** Violates the ~0% idle CPU goal (ADR-0003).

## Consequences
- Good: zero extra runtime crates; timers cancel by dropping the `Task`; Apple timer coalescing still applies because GPUI's dispatcher sits on GCD; timers are testable with `background_executor().advance_clock()` in `TestAppContext`.
- Bad / tradeoffs: main-thread callbacks (event tap, hotkeys) must be fast and only enqueue; blocking work (OCR, whisper inference) must go to `background_spawn` or a dedicated worker thread.
- Risks: a slow event-tap callback gets the tap disabled by timeout (`kCGEventTapDisabledByTimeout`), so re-enable it. ~1 idle wakeup/s already observed from GPUI/AppKit housekeeping; every timer we add (e.g. pasteboard poll, 1–4 wakeups/s) must be adaptive.

## Revisit when
- A required dependency cannot work without tokio (none identified in reports 01–06).
- Profiling shows GPUI's background pool is saturated by OCR/whisper work.

## Sources
- `docs/research/06-architecture-build.md` §3 (and §4 for wakeup measurements, §9 for testing).
- `docs/research/02-system-integration.md` §0 ("Everything here can idle at about 0% CPU").
- GPUI source: `gpui/src/{app.rs,executor.rs,gpui.rs}`, `gpui_platform_apple/src/process_info.rs` — https://github.com/zed-industries/gpui
