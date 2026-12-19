# 0043. Clipboard hardening: 8 MB text cap, log resync with backups, Keychain retry, event-driven watcher

- **Status:** Accepted (key-mismatch handling superseded by 0056)
- **Date:** 2026-12-19

## Context
A systems review of `phase-1-shell` (findings C1, H3, H7, M2, M3, M4) found:
- RTF with a multi-byte character after `\uN` panicked the RTF parser; with `panic = "abort"` any web page could quit the app.
- Pasteboard text had no size limit and was classified, hashed and cloned on the main thread (a 200 MB copy means ~3 transient copies and a UI stall).
- One corrupt frame mid-log truncated every later record; an unreadable log (other key) was renamed over any earlier one and the following compaction deleted every blob, so the set-aside log could never be restored.
- Any Keychain error (including `errSecInteractionNotAllowed` −25308 at login before the keychain unlocks, and a dismissed prompt −128) made history RAM-only for the whole session.
- The watcher ran at 4 Hz whenever any Kestrel window existed (pins, settings) and kept ticking while paused or locked.
- Quick-paste image previews went through GPUI's asset cache, which is never evicted (~22 MB per Retina screenshot previewed).

ADR-0018 and ADR-0024 define the log, blobs and key; this ADR amends their failure handling and limits. It does not change the on-disk format.

## Decision
- **Parsers:** `rtf_to_plain` parses bytes and copies only whole UTF-8 sequences; property tests feed 20,000 random inputs (and every prefix) to the RTF/HTML/classify/URL code.
- **Text cap:** plain text over **8 MB** is not recorded (its length is checked via `dataForType(...).length()` before any string conversion; RTF/HTML read as its fallback use the same cap). A notice names the size. Conversion, classification, tracking-strip, hashing and the blob split run on the background executor; only the 16 KB inline prefix is copied.
- **Log recovery:** a torn final frame is still truncated. A complete frame failing CRC / AEAD / JSON is corruption: the file is copied to `clipboard.log.corrupt-<unix-ts>` first, replay resyncs at the next offset whose frame authenticates under our key, and the log is rewritten from what survived. An unreadable log moves to `clipboard.log.unreadable-<unix-ts>` and blob GC is disabled for that session.
- **Keychain:** the platform reports whether an error is retryable (−25308, −128). Retries run after 5 s and 30 s, once more on the next popover open, and on demand from a "Retry" button next to the storage status. Clips recorded in RAM meanwhile are merged (new ids, duplicates by hash skipped) when the key arrives.
- **Watcher:** 250 ms only while the popover or quick paste is open (or for 3 s after a copy); the loop stops while paused or while the screen is locked and restarts from `com.apple.screenIsUnlocked`, `NSWorkspaceScreensDidWake`, `NSWorkspaceDidWake` and `NSWorkspaceSessionDidBecomeActive` (plus popover / quick-paste open as a safety net). It keeps a 5 s tick only while a concealed clip must still expire.
- **Preview images:** quick paste decodes a ≤ 1024 px thumbnail off the main thread (ImageIO `CGImageSourceCreateThumbnailAtIndex`, blob read + decrypt included) into a `RenderImage`, which bypasses the asset cache; the texture is dropped with `window.drop_image` when the selection changes or the panel closes. `kestrel-mod-clipboard` now names `image` 0.25 (`default-features = false`) to build the `RenderImage`; it is already in GPUI's tree and used by `kestrel-mod-capture`, so the binary size impact is zero (ADR-0003).
- **Restore after dictation paste (`shell::paste_text`):** restores only when the previous content was plain text alone (no rich text, images, files or concealed marker; ≤ 1 MB, read without fetching other types) and the change count still equals our write.

## Alternatives considered

### Option A — Truncate oversized text to 8 MB instead of skipping it
- **Pros:** Something is recorded.
- **Cons:** Pasting the clip back would silently paste a cut-off version of what the user copied.
- **Why not:** A visible "not recorded" notice is less surprising than a lossy paste.

### Option B — Keep truncating the log at the first bad frame
- **Pros:** Simplest; never misreads junk as a record.
- **Cons:** One flipped bit deletes all later history.
- **Why not:** Resync requires the candidate frame to pass CRC *and* ChaCha20-Poly1305 authentication under our key, so a false match is cryptographically negligible, and the original is backed up before repair.

### Option C — Retry the Keychain on a fixed timer indefinitely
- **Pros:** Recovers without user action.
- **Cons:** −128 means the user dismissed a prompt; re-prompting every few seconds is hostile, and a locked keychain may stay locked for hours.
- **Why not:** Two timed retries plus "on return" and a button cover login-before-unlock without nagging.

### Option D — `remove_asset` on the `gpui::Image` previews
- **Pros:** Smaller change.
- **Cons:** Still decodes the full PNG on the main thread per selection.
- **Why not:** A thumbnail `RenderImage` both avoids the cache and the full-size decode.

## Consequences
- Good: no panic on hostile RTF; bounded memory per copy; recoverable logs; history survives a locked keychain at login; ~0 wakeups while locked or paused.
- Bad / tradeoffs: copies over 8 MB are not in history; `clipboard.log.corrupt-*` / `.unreadable-*` files accumulate until removed by hand; a copy that completes while the loop is stopped (locked) is picked up on resume.
- Risks: if no unlock/wake notification arrives, recording resumes only when the popover or quick paste opens.

## Revisit when
- Users report needing clips larger than 8 MB.
- Backup files are found to grow without bound in practice (add pruning).

## Sources
- Systems review of `phase-1-shell` at `7f3ad31` (C1, H3, H7, M2, M3, M4, M9).
- ADR-0018, ADR-0024, ADR-0003.
