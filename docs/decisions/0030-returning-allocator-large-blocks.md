# 0030. Global allocator: map ≥ 1 MiB blocks with `mmap` so screenshot buffers leave the footprint on free

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
ADR-0014 uses the system allocator and the < 25 MB idle budget (phys_footprint). Screenshots are 22 MB BGRA buffers (2940×1912), and a capture creates several (frozen frame, crop, rendered annotations, export copies). After closing a full-display annotator, `footprint` showed 72–108 MB of dirty "Malloc Large" with only one live 22 MB block (`heap`), i.e. freed blocks held by libmalloc's large cache / deferred reclaim; it stayed for ≥ 60 s and `malloc_zone_pressure_relief` released 0 bytes. With the allocator below the same run settles at 24–28 MB within ~10 s, every time (3/3 runs).

## Decision
`kestrel-app` installs `kestrel_platform::capture::ReturningAllocator` as `#[global_allocator]` when the capture module is compiled in: allocations of 1 MiB or more (align ≤ 4 KiB) are `mmap(MAP_ANON)`ed and `munmap`ped on free; everything smaller goes to `System`. This amends ADR-0014's "system allocator" choice for large blocks only.

## Alternatives considered

### Option A — Keep `System`, call `malloc_zone_pressure_relief` after closing
- **Why not:** Measured: released 0 bytes; footprint stayed 72–108 MB.

### Option B — mimalloc / jemalloc
- **Pros:** Tunable purging.
- **Cons:** +100–300 KB and a C build dependency (ADR-0003); the problem is only multi-MB blocks.
- **Why not:** ~60 lines of `GlobalAlloc` solve it.

### Option C — Custom buffer type for image data only
- **Why not:** GPUI's `RenderImage` requires `image::ImageBuffer<_, Vec<u8>>`, so pixel buffers must be ordinary `Vec`s.

## Consequences
- Good: post-capture footprint returns close to idle deterministically.
- Bad / tradeoffs: one `mmap`/`munmap` syscall per ≥ 1 MiB allocation; growing a large `Vec` copies on every realloc (amortized by `Vec`'s doubling).
- Risks: allocator bugs are global — covered by a unit test (round-trips across the threshold).

## Revisit when
- macOS changes large-block reclaim so freed memory leaves phys_footprint promptly.
- Profiling shows the syscalls on a hot path.

## Sources
- `footprint`, `heap`, `top -stats mem` measurements on 2026-12-19 (release build, `dev-shaders`).
- ADR-0014.
