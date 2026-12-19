# 0044. Capture robustness: capture timeout, atomic saves with Desktop fallback, one shared base buffer, OCR helper process group

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
The systems review of `phase-1-shell` (H2, H6, H8, M5, M6) found in `kestrel-mod-capture`:
- A ScreenCaptureKit completion handler that never fires left `Selecting.active` set, disabling ⇧⌘1 / ⇧⌘2 / ⌃⌥⌘O until restart.
- `recent()` read `shots.json` and `stat`ed up to 50 files on every popover render and search keystroke; a save folder on an unmounted volume could hang the UI.
- The annotator held three CPU copies of a 22.5 MB frame (64 MB measured): `doc.base`, the `RenderImage` built from a clone of it, and the redaction render. `trim_memory` (`malloc_zone_pressure_relief`) was measured to release 0 bytes (review and ADR-0030).
- Saves wrote in place (a failed re-save truncated the previous good file), file names had one-second resolution (two captures in a second overwrote each other), and a failed write skipped the clipboard copy, losing a Silent Copy capture entirely.
- The OCR helper could be left a zombie (`?` before `wait()`), every request left a thread sleeping 30 s, and the app's kill missed the fast-mode helper the worker had started.

## Decision
- **Capture timeout:** each display capture races a 3 s GPUI timer; the loser is dropped. The overlay also ends the selection if no overlay window could be opened.
- **Shot list:** loaded once, off the main thread, when the module activates; feed/search read memory only. Entries whose file is gone are pruned off the main thread the first time the card is drawn in a new popover window.
- **Saving:** encode → write to `.<name>.<pid>.tmp` + fsync + rename. New files reserve their name with `create_new` and get `-2`, `-3`, … suffixes on collision. On failure the shot is written to `~/Desktop` with a toast naming the folder; the PNG is put on the clipboard whether or not the save worked.
- **Annotator memory:** the base pixels live in one `Arc<RenderImage>` that GPUI draws directly when no redaction is shown; a `CapturedImage` is materialised only for export, OCR and redaction renders. `trim_memory` is removed (no measured benefit).
- **OCR helper:** the app's helper runs in its own process group (`process_group(0)`); a waiter thread feeds stdin, drains stdout and always `wait()`s; the caller uses `recv_timeout(30 s)` and on timeout SIGKILLs the whole group, then joins the waiter so the child is reaped. A worker's own fast-mode helper stays in that group.

## Alternatives considered

### Option A — Keep `trim_memory` "just in case"
- **Why not:** Measured to return 0 bytes twice (post-annotator in the app log, and via lldb on an 18.5 MB process); the residue is small-zone fragmentation it cannot return. Large blocks already leave via ADR-0030.

### Option B — Keep base + render as two buffers but drop the third
- **Pros:** Smaller change.
- **Cons:** Still 2× the frame resident for the common no-redaction case.
- **Why not:** `RenderImage::as_bytes` gives read access to the shared buffer, so the base needs no copy of its own.

### Option C — Fail the save without a fallback folder
- **Why not:** In Silent Copy mode the user never sees the capture otherwise; the Desktop is the macOS default screenshot location and almost always writable.

### Option D — Pass raw BGRA to the OCR helper through a temp file
- **Pros:** Skips a full-frame PNG encode/decode per OCR.
- **Cons:** Changes the helper protocol (ADR-0020/0029) and adds temp-file cleanup paths.
- **Why not:** Not needed to fix the lifecycle bugs; left for a later measurement-driven change.

## Consequences
- Good: capture hotkeys cannot wedge; no file I/O in render or search; one frame copy instead of three while annotating without redactions; no lost or truncated screenshots; no zombie or orphaned OCR helpers.
- Bad / tradeoffs: a slow-but-working capture taking over 3 s now fails with a toast; a deleted screenshot can stay in the feed until the popover is next opened.
- Risks: a recycled pid could in theory receive the timeout SIGKILL if the helper exits exactly at the timeout; the window is the time between `wait()` returning and the timeout firing.

## Revisit when
- Captures on some hardware legitimately take longer than 3 s.
- OCR latency matters enough to justify the raw-BGRA handoff (Option D).

## Sources
- Systems review of `phase-1-shell` at `7f3ad31` (H2, H6, H8, M5, M6).
- ADR-0019, ADR-0020, ADR-0028, ADR-0029, ADR-0030.
