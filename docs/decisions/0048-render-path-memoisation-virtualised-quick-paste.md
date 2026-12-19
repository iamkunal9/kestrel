# 0048. Render paths read caches: virtualised quick paste, shared clips, cached settings, isolated telemetry

- **Status:** Accepted
- **Date:** 2026-12-19
- **Amends:** 0012, 0018

## Context
GPUI re-runs a window root's `render` on every scroll event, every `refresh_windows` and every telemetry tick. Two performance reviews (A and B, 2026-12-19) found work in those renders that does not belong there:
- Quick paste cloned up to 100 `Clip`s (each up to 16 KB of text) per render, built all 100 rows, re-collected 4,000 preview characters per frame, and called `permissions::check` (a TCC round-trip) per render.
- The popover rebuilt and fuzzy-scored 200 feed items per module twice per key press; `fuzzy::score` re-lowercased the query for every candidate.
- `ModuleRegistry::enabled` and the module settings accessors cloned the whole `Settings` and re-parsed JSON several times per frame.
- The settings General pane called `SMAppService.status` (XPC, ~60 ms cold, ~1 ms warm) per render; the clipboard pane read `NSPasteboard.accessBehavior` per render.
- The 2 s telemetry tick re-rendered the entire popover or settings window to update one line.
- Clipboard startup rewrote and fsynced the whole encrypted log on every launch, cloning every clip into one buffer.
- The status item decoded the same SVG twice.

Measured with `KESTREL_RENDER_TIMING=1` and `GPUI_MEASUREMENTS=1`, release build, 100 injected clips (median of the second half of each run):

| Surface | `render` before → after | draw + present before → after |
|---|---|---|
| Quick paste, 50–100 clips | 0.72 → 0.05 ms (first render 20 → 0.03 ms) | 10.3 → 1.3 ms |
| Popover root (telemetry tick) | 0.53 → 0.08 ms | 5.2 → 4.5 ms |
| Settings › Clipboard (telemetry tick) | 0.43 → 0.12 ms | 4.8 → 3.2 ms |
| Settings › General | 0.45 → 0.11 ms root + 0.26 ms pane | 4.5 → 4.6 ms |

## Decision
Renders read state that is computed when it changes, never per frame:
- **Clips are `Arc<Clip>`** in `History`, which carries a process-unique generation bumped on every mutation. Quick paste memoises its rows per (generation, query, filter) and the preview text and meta per clip id, and draws the list with `gpui::uniform_list` so only visible rows are built.
- **Popover search hits** are computed once per query change with a `PreparedQuery` (`kestrel-core::fuzzy`), and stored in the view.
- **Settings:** `ModuleRegistry::enabled` and shell renders borrow (`settings_ref`); `module_settings::<T>(id, cx)` returns an `Rc<T>` parsed once and cleared by `update_settings`. The clipboard module uses it.
- **OS state is cached:** quick paste reads the permission cache (refreshed when it opens); the login-item status is cached, refreshed off the main thread when the settings window opens or regains focus and after a toggle; the pasteboard access setting is re-read when permissions are refreshed.
- **Telemetry is a child view.** Popover and settings roots draw only the header or sidebar; the body or pane is a separate entity drawn with `Entity::cached`, so a tick re-renders the root and the telemetry text but reuses the body. The General pane's footprint line is its own view, so that pane still redraws on a tick.
- **Clipboard startup compacts only when worthwhile:** RAM clips to merge, clips pruned or evicted, or more than `clips + 32` records in the log. Compaction streams borrowed records through a `BufWriter`.
- **Status item:** each SVG is decoded once.

## Alternatives considered

### Option A — Virtualise the popover feed and search results too
- **What:** `uniform_list` for the 20-row feed and 8-row results.
- **Pros:** Uniform approach.
- **Cons:** More code for lists that never exceed 20 rows; Review A measured 0.3–0.45 ms renders with 20 rows.
- **Why not:** No measurable gain at that size.

### Option B — Cache typed settings in each module's own global
- **What:** `ClipState.prefs` etc., refreshed in each `set_*_settings`.
- **Pros:** No `Any` downcast.
- **Cons:** Every module re-implements invalidation and misses edits made through `update_settings` directly.
- **Why not:** One cache cleared in `update_settings` is correct by construction.

### Option C — Split every window into many cached child views (review B S3, full form)
- **What:** Separate cached entities for the sidebar, deck, list and preview.
- **Pros:** Smallest possible redraw per event.
- **Cons:** GPUI dirties every ancestor of a notified view, so the root always redraws; cached children need definite sizes; much more plumbing.
- **Why not:** Splitting at the one place a timer fires captures the measurable win.

## Consequences
- Good: quick-paste frame cost no longer grows with history size; no OS IPC left in shell or clipboard renders; launches no longer rewrite the clipboard log.
- Bad / tradeoffs: a cached body only redraws when it is notified or windows are refreshed. Module state changes must keep calling `cx.refresh_windows()` (they already do). `module_settings` returns `Rc<T>`, so callers that mutate must clone.
- Risks: popover search hits are computed per query; clips that arrive while a query is typed show up on the next keystroke.

## Revisit when
- A module updates popover or settings content without `refresh_windows` and shows stale UI.
- History limits grow past ~1,000 clips (search itself becomes the cost).

## Sources
- `docs/reviews/2026-12-19-perf-review-a.md` (S4, findings 7–9, 11), `docs/reviews/2026-12-19-perf-review-b.md` (S1–S4, A1), 2026-12-19.
- `gpui-0.3.0/src/view.rs` (`Entity::cached`, `prepaint_view`), `src/window.rs` (`mark_view_dirty`), `src/elements/uniform_list.rs`.
