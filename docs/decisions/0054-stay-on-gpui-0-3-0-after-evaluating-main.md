# 0054. Stay on GPUI 0.3.0 after evaluating `main`; compare frame cost in instructions, not CPU %

- **Status:** Proposed
- **Date:** 2026-12-20
- **Amends:** 0009 (GPUI pinning)

## Context
`KESTREL_SCROLL_BENCH` reported 16–20 % of one core while the 900×600 settings window redraws at 60 fps, on GPUI 0.3.0. GPUI `main` is 316 commits past v0.3.0 and includes PR #648 (merged 2026-12-18), which replaces the cached-view implementation with frame records. We tested whether `main` at `b3503fcd` (2026-12-19) lowers that cost.

All figures: M2 (Mac14,2), macOS 27.0.1, `--profile profiling` (release settings, unstripped), `dev-shaders`, both builds run alternately in one session, two rounds.

**The CPU % figure is mostly clock speed.** During the bench 95–100 % of the process's CPU time is on E-cores (`ri_user_ptime`), at about 1 GHz (630 M cycles in 630 ms). With two busy loops running elsewhere, the same bench reads 2.8 % on both versions. Measured energy is 42–55 mJ per 3.5 s (about 14 mW). `ri_instructions` from `proc_pid_rusage` repeats within 1 % and is the figure used below.

Instructions per 3.5 s (210 frames), 0.3.0 → `main`:

| Pane | Scrolling | Re-render, no movement (`static`) | Root only, pane replayed (`reuse`) |
|---|---|---|---|
| General | 784 M → 772 M (−1.5 %) | 772 M → 754 M (−2.4 %) | 395 M → 327 M (−17 %) |
| Keep Awake | 688 M → 651 M (−5.4 %) | 670 M → 645 M (−3.7 %) | 404 M → 340 M (−16 %) |
| Voice | 700 M → 677 M (−3.3 %) | 687 M → 666 M (−3.1 %) | 406 M → 335 M (−18 %) |

Both versions hold 60 fps in every case. CPU % ranged 9–19 % on both and tracked the P-core share of the run, not the version.

| | 0.3.0 | `main` b3503fcd |
|---|---|---|
| Stripped binary | 8,117,256 B | 7,021,464 B (−1.10 MB) |
| Idle footprint, no window | 8.5 MB | 8.5–8.6 MB |
| Footprint, settings open | 42 MB | 42–51 MB (varies between launches) |
| Voice HUD, instructions per 3 s | 80 M | 82 M |
| Unique crates (`cargo tree -e normal`, lines) | 398 | 374 |

Migration cost: one breaking change hit. `RenderImage::new(Vec<image::Frame>)` needs the `image` feature on `main`; `RenderImage::from_frames([ImageFrame::from_bgra(..)])` replaces it at three call sites and lets us drop our direct `image` dependency. `gpui_renderer_metal` is a new crate and needs the `opt-level = 3` override from ADR-0052. With those changes `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass (142 tests). The surfaces were not checked by eye on `main`.

Where a scroll frame goes on `main` (General, instructions per frame, phase timers added locally to `Window::draw` and the Metal renderer): prepaint 1.20 M (includes the pane's `render` and `request_layout`), paint 1.22 M, root `request_layout` 0.15 M, rest of draw 0.22 M, present 0.26 M, outside the frame callback 0.79 M. The pane is 156 layout nodes and about 800 primitives. A sampled profile is flat: no function above 4 % self time, Taffy about 1 %. When the pane is replayed from its frame record the callback costs 1.17 M instead of 3.20 M, but GPUI keys that reuse on the view's window-space bounds, so scrolling always misses it, on both versions.

## Decision
Keep `gpui` and `gpui_platform` at `=0.3.0` from crates.io. Compare builds by instructions per frame, with CPU % only as a secondary figure. The migration to `main` is kept as a patch and applied when GPUI 0.4 is released or a trigger below fires.

## Alternatives considered

### Option A — Pin `main` at `b3503fcd` through `[patch.crates-io]` with a git `rev`
- **What:** Both GPUI crates from the git repository at one commit.
- **Pros:** 1.10 MB smaller binary (back under the 8 MB guide of ADR-0052); 16–18 % fewer instructions on frames that replay a cached view; 2–5 % fewer on frames that rebuild it; `nextDrawable` runs off the main thread; a dirty cached parent can reuse clean cached children, which 0.3.0 cannot.
- **Cons:** Unreleased code. The frame-record rewrite of view caching was two days old at the tested commit. ADR-0009 kept a git `rev` only as an escape hatch for a specific unreleased fix. No visual check of the popover, HUD, capture overlay or annotator has been done on `main`.
- **Why not:** It does not address the cost that prompted the evaluation (−1.5 % to −5.4 % on scroll frames). The binary saving is real but is not worth unreleased rendering code without a visual pass.

### Option B — A patched fork
- **What:** Carry our own GPUI changes.
- **Pros:** Could ship a fix before upstream does.
- **Cons:** There is no fix to carry. Profiling found no bug or single hot spot.
- **Why not:** The change that would help, replaying a clean view at a new origin while scrolling, is an architecture feature. GPUI's CONTRIBUTING.md requires a discussion first; a draft is in `/tmp/gpui-discussion-draft.md`.

### Option C — Resolve each div's style once per frame instead of three times, in a fork or upstream PR
- **What:** `Interactivity::compute_style_internal` runs in `request_layout`, `prepaint` and `paint`: 465 calls per frame for 155 divs.
- **Pros:** About 7 % of main-thread samples are in it; caching could save up to two thirds of that.
- **Cons:** Hover and active styles depend on the hitbox, which exists only after prepaint, so the cache is valid only for elements without state styles; touches the core element path.
- **Why not:** Under 5 % for an invasive change. Not pursued.

## Consequences
- Good: no dependency change; the bench gained a `reuse` mode and `KESTREL_SCROLL_BENCH_SECS`, and its doc comment says what the CPU figure means.
- Bad / tradeoffs: the binary stays at 8.1 MB; scroll frames keep costing about 3.3 M instructions in the settings window.
- Risks: Activity Monitor shows 15–20 % for Kestrel during a continuous scroll or animation. That is E-core time at low clock, about 14 mW, but it reads as high.

## Revisit when
- GPUI 0.4 is released: apply the migration patch, run the visual pass, re-measure.
- GPUI can reuse a clean view whose origin moved (the discussion above).
- The stripped binary passes 9 MB (ADR-0052's trigger): `main` saves 1.10 MB.
- We split a window into nested cached views, which only `main` reuses under a dirty parent.

## Sources
- GPUI `main` `b3503fcd910f715554969a4750b737d0d81e1654`; PR #648; `crates/gpui/src/window/replay.rs` (`ViewCacheKey`), `release_notes/breaking/image-decoder.md`; https://github.com/zed-industries/gpui/blob/main/CONTRIBUTING.md
- Bench output of 2026-12-20 (`KESTREL_SCROLL_BENCH=1|static|reuse`, `proc_pid_rusage` `RUSAGE_INFO_V6`); migration patch `/tmp/kgp/gpui-main-migration.patch`; phase timers on branch `kestrel/instrument` of the local clone `/tmp/gpui-src`.
- Upstream discussion: https://github.com/zed-industries/gpui/discussions/864
