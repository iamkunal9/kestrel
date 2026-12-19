# 0018. Clipboard engine: hand-rolled pasteboard watcher, append-only encrypted log, hand-rolled fuzzy search

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
The clipboard design specifies a 200-clip ring, 10 pinned slots, a 4.0 MB RAM ceiling, filter chips, "Paste as plain text by default", "Strip tracking parameters", "Auto-expire concealed items after 60 s" and ignored apps (1Password, Keychain Access, Bitwarden). NSPasteboard has no change notification; every manager polls `changeCount` (Maccy 0.5 s, Flycut 1.0 s, Raycast ~0.5 s, clipboard-rs 500 ms). Measured (report 03): one `changeCount` read 4.8 µs; ~41 µs CPU per timer tick; marginal ≈0.008% CPU at 500 ms, ≈0.016% at 250 ms. Heap for 200 clips: 98 KB at 200 B mean, 388 KB at 1 KB, 6.5 MB at 16 KB (busts the budget). `arboard` and `clipboard-rs` lack change detection that pauses, concealed-marker reading, source app or multi-item support; GPUI's own pasteboard code exposes no `changeCount` or custom types.

Persistence deltas (measured): hand-rolled log 0 KB (serde_json) / +16 KB (postcard); rusqlite with system SQLite +34 KB; bundled SQLite +1,737 KB; redb +582 KB; heed +82 KB; fjall +745 KB; sled +406 KB (stale since 2021); bincode 3.0.0 is a `compile_error!` stub. `chacha20poly1305` 0.11.0 +16 KB, 17 RustCrypto crates; `objc2-security` (`SecItem`) is already in GPUI's tree. Fuzzy search at 10k items, `cargo rel`: hand-rolled 1.4 ms, frizbee 3.9 ms (+1,516 KB), nucleo-matcher 15.8 ms (+129 KB).

Since macOS 15.4, `NSPasteboard.accessBehavior` can make the system alert on programmatic reads, and the 27.2 release notes removed the `EnablePasteboardPrivacyDeveloperPreview` default; Apple does not say whether the alert is now on for all apps.

## Decision
Watch the pasteboard with a hand-rolled objc2 `MacPasteboard` behind a `ClipboardBackend` trait (~250 LOC), using one adaptive main-thread timer reading only `changeCount` (250 ms while hot, 500 ms normal, 1.5 s after 60 s without input; paused on sleep, screen lock and session switch; disabled when `accessBehavior == alwaysDeny`), honouring nspasteboard.org transient/auto-generated/concealed markers (concealed clips are RAM-only and expire after 60 s) and a bundle-ID ignore list, with a byte budget (inline text capped at 16 KB, blobs on disk, evict oldest unpinned while over the 4 MB ceiling). Persist with a hand-rolled append-only log (`[u32 len][u32 crc32][payload]`, atomic-rename compaction) under `~/Library/Application Support/Kestrel/clipboard/`, encrypted with `chacha20poly1305` under a 256-bit key stored in the Keychain (no key → in-memory only, never plaintext); search clips with a hand-rolled ~80-LOC subsequence scorer behind a `Matcher` trait, adding `nucleo-matcher` (+129 KB) when the launcher ships.

## Alternatives considered

### Option A — `arboard` 3.7.0 / `clipboard-rs` 0.3.6
- **What:** Existing clipboard crates.
- **Pros:** Cross-platform; maintained.
- **Cons:** arboard: no change detection, only writes the concealed marker, no source app or multi-item. clipboard-rs: fixed 500 ms thread+sleep loop with no sleep/lock pause.
- **Why not:** Add nothing we need on macOS; arboard is the choice for Windows/Linux backends later.

### Option B — Fixed 1 s or 250 ms polling, or ⌘C event tap only
- **What:** Simpler detection.
- **Cons:** 1 s loses the first of two quick copies; 250 ms doubles wake-ups; a ⌘C tap misses menu Copy, drag-copy, programmatic and Universal Clipboard changes and needs Input Monitoring.
- **Why not:** Adaptive polling balances latency and wake-ups.

### Option C — rusqlite on system libsqlite3 (+34 KB)
- **What:** SQLite 3.54.0 with FTS5, WAL.
- **Pros:** Excellent crash safety; FTS for large histories.
- **Cons:** 9 crates; Windows/Linux would need bundled (+1,737 KB) or a system lib.
- **Why not:** Runner-up; switch when history exceeds ~5k items or transcript search is needed.

### Option D — redb / heed / fjall / sled
- **What:** Embedded KV stores.
- **Cons:** +582 KB / +82 KB (C dep, API churn) / +745 KB (spawns threads) / +406 KB (stale, recovery issues).
- **Why not:** Size or maintenance cost for ≤ 4 MB of data.

### Option E — Plaintext on disk / `keyring` 4.2.0
- **What:** No encryption, or a cross-platform secret store crate.
- **Why not:** Plaintext exposes history to backups and other tools; `keyring` duplicates what `objc2-security` already gives us (revisit for Windows/Linux).

### Option F — nucleo-matcher or frizbee now
- **Why not:** +129 KB / +1,516 KB; the hand-rolled scorer is fastest at ≤ 1k clips.

## Consequences
- Good: ~0 new crates except `chacha20poly1305` (+16 KB); 200 clips at 1 KB mean ≈ 388 KB heap.
- Bad / tradeoffs: one polling timer (the only macOS option); `frontmostApplication` can misattribute background copies.
- Risks: **pasteboard privacy alert on macOS 27.x is the top risk** — a fresh install may alert on its first background read, or on each read while `ask`; test on a clean account/VM with a fresh, signed bundle ID before shipping, and explain it in onboarding. Whether reading `types` counts as a read is undocumented. Keychain ACLs prompt on every ad-hoc rebuild (use `KESTREL_NO_KEYCHAIN=1` in dev). Whether unpinned history persists across restarts by default is not settled here: report 03 recommends persisting it with 7-day retention (pinned always; concealed/ignored never), but this needs the user's confirmation.

## Revisit when
- Apple documents the 27.x alert behaviour or adds a change notification.
- History > 5k items or ~20 MB text, or transcript full-text search is wanted (system SQLite + FTS5).
- The command palette ships (`nucleo-matcher`).
- Windows/Linux port (arboard, `keyring`).

## Sources
- `docs/research/03-clipboard-storage.md` §1–§5, cross-cutting risks.
- `docs/research/02-system-integration.md` §3, §6.
- https://github.com/p0deje/Maccy ; https://github.com/TermiT/Flycut ; https://github.com/jackchuka/skills/pull/19 ; https://github.com/ChurchTao/clipboard-rs ; https://github.com/1Password/arboard
- https://developer.apple.com/documentation/appkit/nspasteboard ; https://developer.apple.com/documentation/appkit/nspasteboard/accessbehavior-86972 ; https://developer.apple.com/documentation/macos-release-notes/macos-27_2-release-notes
- https://mjtsai.com/blog/2025/05/12/pasteboard-privacy-preview-in-macos-15-4/ ; https://github.com/tillackt/clipsody/pull/15 ; http://nspasteboard.org/
- https://www.macrumors.com/how-to/do-more-with-spotlight-in-macos-tahoe/ ; https://www.cultofmac.com/how-to/mac-clipboard-history ; https://github.com/bincode-org/bincode
