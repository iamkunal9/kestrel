# 0056. Clipboard storage: keyed blob names, no writes to an unreadable log, serialised clears, quit flush

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
The pre-release reviews (review A H5, M2; review B P4; review C C6; review D 6, 7) found that the encrypted history (ADR-0018, ADR-0024, ADR-0043) could lose or leak data:
- Blob files were named `clips/<FNV-64 of the plaintext>.<ext>.enc`. FNV is unkeyed, so a directory listing (backups, Time Machine, support bundles) let anyone confirm or brute-force short clips that carried an RTF/HTML flavour, such as a password copied from a web page.
- Any `fs::read` error on the log was treated as an empty history: the writer started, compaction rewrote an empty log and blob GC deleted every image, long text and pinned item. An undecryptable log (other key) was moved aside and a fresh log started, after which "Clear All" deleted the old key's blobs.
- "Clear All" cleared the view at once but was dropped when no writer existed (loading, Keychain unavailable); the load then brought the old clips back. Background conversions started before the clear could insert pre-clear data afterwards. Deletion errors were ignored, and `clipboard.log.corrupt-*` / `.unreadable-*` copies were never deleted.
- A failed append left a half frame whose length covered later records; the next launch treated everything after it as a torn tail and truncated it, so later deletes and clears were undone.
- `History` deduplicates on (hash, kind, text), so identical content classified differently is two clips sharing one blob; evicting one deleted the other's data.
- Quit (`on_app_quit`) did not wait for the writer queue, so the last clips, pins or a clear could be lost.

## Decision
- **Blob names:** `hex(HMAC-SHA-256(K_names, ext ‖ 0 ‖ hash_le)[..16]).enc`, with `K_names = HMAC-SHA-256(history_key, "kestrel clipboard blob names v1")`. HMAC comes from CommonCrypto `CCHmac` (libSystem) through `kestrel_platform::clipboard::hmac_sha256`, so no crate is added (ADR-0003). Names are derived, not stored, so the record format is unchanged. At load, blobs of live clips under the legacy name are renamed; other legacy files are removed by the normal blob GC.
- **Unreadable log:** `Store::load` returns a typed error. Only `NotFound` is an empty history. On any other read error, or a log that does not authenticate under the key, nothing on disk is touched: no writer is started, so there is no append, compaction, blob GC or blob deletion. History is RAM-only with the reason shown; I/O errors offer Retry. "Clear All + Pins" is the explicit way out: it deletes the files without needing the key and reopens storage empty.
- **Clears:** every clear bumps an epoch; clips prepared in the background before it are discarded. A clear made without a writer is kept as pending and applied to the loaded clips before they are shown (and to disk: wipe, or a keep-pinned clear plus compaction). "Clear All" without a key deletes the files directly. Clears go through the writer queue in order and acknowledge success or the I/O error, which is shown as a notice; other write errors are also shown ("History is not being saved: …"). Both clears delete `clipboard.log.corrupt-*`, `clipboard.log.unreadable-*` and `clipboard.log.tmp`.
- **Appends:** a failed `write_all` is truncated back to the previous length. Replay that meets a torn frame tries to resync at the next authenticating frame; if one exists the log counts as corrupt (backup, then rewrite) instead of being truncated.
- **Shared blobs:** blob deletion on evict, delete or clear skips names still owned by a clip in history.
- **Quit:** `kestrel_module_api::shell::on_quit_flush` lets modules register a flush; `shell::flush_for_quit` returns a future the shell awaits in `on_app_quit` (bounded by GPUI's 200 ms shutdown timeout). The clipboard module registers one that waits for an `Op::Flush` barrier behind all queued writes.

## Alternatives considered

### Option A — Random 128-bit blob ids stored in each record
- **What:** Name blobs randomly and add the name to `Clip`.
- **Pros:** No key derivation; nothing derivable from content at all.
- **Cons:** A record format change; identical content no longer maps to one file, so dedupe needs its own index; migration must rewrite every record.
- **Why not:** A keyed PRF gives the same unlinkability without changing the log format.

### Option B — Keep moving an undecryptable log aside and start fresh
- **What:** The ADR-0043 behaviour.
- **Pros:** Recording to disk continues without user action after a Keychain reset.
- **Cons:** A new log next to a set-aside one, blob deletion by name and "Clear All" could destroy the only recoverable copy; a transient read error was not even distinguished.
- **Why not:** The reviews asked for no writes while the log can't be read; an explicit "Clear All + Pins" is a clear user decision to start over.

### Option C — Add a SHA-2/HMAC crate
- **What:** `hmac` + `sha2` from RustCrypto.
- **Pros:** Portable to other OSes.
- **Cons:** Two crates and their size for ~20 lines of FFI to a system library (ADR-0003 order: OS API first).
- **Why not:** CommonCrypto is always present on macOS; other platforms have no keychain yet, so history is never persisted there.

## Consequences
- Good: file names reveal nothing about content; read errors and wrong keys can no longer delete payloads; Clear All is durable, ordered and reports failures; failed appends no longer undo later records; shared blobs survive; quitting waits for queued writes.
- Bad / tradeoffs: after a Keychain reset, history stays RAM-only until the user chooses "Clear All + Pins". Clears now also delete recovery backups.
- Risks: if the shell does not call `flush_for_quit`, the quit barrier does nothing (previous behaviour). The 200 ms GPUI shutdown bound may cut a very large queued compaction short.

## Revisit when
- Another platform gains persistence (needs an HMAC implementation there).
- Users ask to keep history recording after a Keychain reset without clearing.

## Sources
- Pre-release reviews of `68fa753`: review A H5, M2; review B P4; review C C6; review D 6, 7.
- ADR-0003, ADR-0018, ADR-0024, ADR-0043.
- RFC 2104 (HMAC), RFC 4231 test vectors (used in the platform test).
