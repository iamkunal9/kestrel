# 0045. Runtime hygiene: `MallocSpaceEfficient`, one instance per user, file log + crash record

- **Status:** Accepted
- **Date:** 2026-12-19
- **Amends:** 0014 (memory budget), 0030 (allocator)

## Context
The 2026-12-19 systems review (`docs/reviews/2026-12-19-systems-review.md`, findings H4, H8, M11) measured on the release build:
- After the first window closes, footprint stays at 18.5 MB (never-opened: 10.7 MB); after a full-screen annotator closes, 24–25 MB. `vmmap` shows the residue is small-zone **fragmentation** (53–60 % of the malloc zone), not leaks; `malloc_zone_pressure_relief` released 0 bytes.
- Launching with `MallocSpaceEfficient=1` gave: idle 8.4 MB, after the annotator 16 MB, after the popover 16 MB.
- Two Kestrel instances started side by side without complaint (login item + manual launch), both appending to `clipboard.log` and racing `settings.json`.
- Logs went only to stderr, which is discarded for a bundle launched by `open` or as a login item; `panic = "abort"` left no trace.

## Decision
1. Run with `MallocSpaceEfficient=1`: the bundle's Info.plist sets it via `LSEnvironment`; bare-binary launches re-exec themselves once with it (skippable with `KESTREL_NO_REEXEC=1`).
2. Hold an exclusive `flock` on `~/Library/Application Support/Kestrel/kestrel.lock`. A second launch posts the distributed notification `dev.kestrel.Kestrel.activate` (the running instance opens its popover) and exits.
3. Log to `~/Library/Logs/Kestrel/kestrel.log` as well as stderr (rotated at 1 MB), and record panics in `last-panic.txt`, logged once on the next launch.

## Alternatives considered

### Option A — Keep the default malloc and accept ~18–25 MB after windows close
- **What:** Status quo.
- **Pros:** No env/re-exec.
- **Cons:** Breaks the 25 MB budget after a capture; fragmentation grows with use.
- **Why not:** One env var recovers ~9 MB, measured.

### Option B — A custom global allocator (mimalloc, or extend ADR-0030's returning allocator to small blocks)
- **What:** Replace malloc for Rust allocations.
- **Pros:** Full control.
- **Cons:** mimalloc measured +0.5–1 MB RSS (ADR-0014); AppKit/Metal/CoreText allocate through system malloc anyway, so a Rust allocator would not touch most of the fragmentation.
- **Why not:** Bigger and less effective.

### Option C — `LSMultipleInstancesProhibited`
- **What:** Info.plist key that makes LaunchServices refuse a second launch.
- **Pros:** No code.
- **Cons:** Only applies to launches through LaunchServices from the same bundle path; `cargo run`, a second copy of the app, or the bare binary still start.
- **Why not:** Doesn't cover the cases the review hit.

### Option D — `os_log` instead of a log file
- **What:** Unified logging via FFI.
- **Pros:** Console.app integration, no file management.
- **Cons:** Harder for users to attach to a bug report; private-data redaction rules.
- **Why not:** Not recorded as rejected — a reasonable later addition; the file is the minimal fix.

## Consequences
- Good: idle ≈ 8 MB and ≈ 16 MB after heavy windows (review measurements); no double instances; crashes leave a record.
- Bad / tradeoffs: one extra `exec` (a few ms) for bare-binary launches; `MallocSpaceEfficient` may cost some allocation speed (not measured on typing/scroll latency).
- Risks: Apple could change the env var's behavior; if latency regresses, drop it.

## Revisit when
- Popover open or search latency rises measurably with the setting on.
- macOS stops honoring `MallocSpaceEfficient` (footprint after the annotator > 20 MB again).

## Sources
- Review report findings H4, H8, M11 (measurements reproduced in `docs/PLAN.md`).
- `man malloc` (environment variables), Apple `LSEnvironment` Info.plist key.
