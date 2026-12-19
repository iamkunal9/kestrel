# 0014. Release profile, system allocator, phys_footprint budget, proc_pid_rusage metrics, `log`

- **Status:** Accepted (allocator choice amended by 0030)
- **Date:** 2026-12-19

## Context
ADR-0003 sets targets of idle RSS < 25 MB, ~0% idle CPU and a small binary, but "RSS" is ambiguous on macOS: `ps -o rss` reported 37–82 MB for the same processes whose physical footprint was 11–28 MB, because RSS includes shared system-framework pages (AppKit, Metal, CoreText). The design's "11 MB" / "11.4 MB RAM" figures match `phys_footprint`, which is what Activity Monitor shows. The popover header shows live "CPU% · MB".

Binary size by profile for the GPUI probe (report 06, stripped): default `--release` 10.99 MB; thin LTO 6.80 MB; opt 3 + fat LTO 5.45 MB; opt `s` 4.53 MB; opt `z` 3.68 MB (3.74 MB with `font-kit`). Start time, open/reopen latency and idle CPU were indistinguishable across opt levels. mimalloc 0.1.52: +105 KB binary and +0.5–1 MB footprint in every state, plus a C build dependency. `log` is already in GPUI's tree (+48 B); `tracing` + `tracing-subscriber` +83 KB, 15 crates; `sysinfo` 0.40.5 +34 KB, 7 crates.

## Decision
Release profile: `opt-level="z"`, `lto="fat"`, `codegen-units=1`, `panic="abort"`, `strip=true`, `debug=0`, with per-package `opt-level=3` overrides only where profiling shows need; keep the system allocator. Define the memory budget as `phys_footprint` (Activity Monitor) with the popover closed, < 25 MB; read self-metrics via a ~30-LOC `proc_pid_rusage` FFI sampled only while the popover or settings window is visible; log through the `log` facade with a ~20-line stderr/file logger (release: `~/Library/Logs/Kestrel/kestrel.log`, rotate at 1 MB); no telemetry.

## Alternatives considered

### Option A — `opt-level=3` everywhere (or `"s"`, as report 01 used)
- **What:** Optimise for speed (or the middle ground).
- **Pros:** Possibly faster layout/image paths.
- **Cons:** opt 3: +1.7 MB (+48%); `s`: +0.85 MB vs `z`; no measured runtime benefit for this workload.
- **Why not:** Use per-crate overrides (`kestrel-mod-capture`, the audio resampler/VAD) when measured.

### Option B — Thin LTO, cgu 16
- **What:** Faster release builds.
- **Pros:** 59 s clean build vs 69–122 s.
- **Cons:** +3.1 MB.
- **Why not:** Acceptable for CI dev-release channels only.

### Option C — mimalloc
- **What:** Replace the system allocator.
- **Pros:** Possible throughput gains under contention.
- **Cons:** +105 KB, +0.5–1 MB footprint, C build dependency.
- **Why not:** macOS libmalloc nano zones are good for small objects and return memory well.

### Option D — `sysinfo` / `task_info` for metrics
- **What:** Crate or mach call.
- **Pros:** `sysinfo` is portable; `task_info` is zero-dep.
- **Cons:** `sysinfo` +34 KB, 7 crates, enumerates more than needed; `MACH_TASK_BASIC_INFO` gives RSS not footprint.
- **Why not:** `proc_pid_rusage` gives footprint, RSS, CPU time and wakeups in one call.

### Option E — `tracing`
- **What:** Structured spans.
- **Pros:** Spans.
- **Cons:** +83 KB, 15 crates.
- **Why not:** GPUI already logs via `log`.

### Option F — `build-std` + `panic_immediate_abort`, or UPX
- **What:** Further size tricks.
- **Cons:** Nightly-only, saves maybe a few hundred KB [estimate]; UPX breaks code signing and notarization.
- **Why not:** Toolchain risk / incompatible with ADR-0022.

## Consequences
- Good: ~3.7 MB binary; budget is measurable and matches what users see.
- Bad / tradeoffs: fat LTO over 263 crates is slow (69–85 s clean) and needs CI caching.
- Risks: opt `z` may cost in layout- or image-heavy paths — measure with a `profiling` profile and Instruments. After the first window, the baseline stays ~19 MB (vs ~11 MB never-opened), leaving limited headroom.

## Revisit when
- Binary > 6 MB or idle footprint > 20 MB: run `cargo bloat`/`llvm-lines` and Instruments Allocations.
- Profiling shows malloc contention in the background pool (OCR, whisper).
- CI perf job: binary size grows > 5% between PRs, footprint ≥ 25 MB closed, or status item > 150 ms.

## Sources
- `docs/research/06-architecture-build.md` §4, §5, §6, §9.
- `docs/research/01-ui-shell.md` (measured baseline table, RSS vs footprint note).
