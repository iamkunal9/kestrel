# 0024. Clipboard history: `chacha20poly1305` dependency, Keychain via raw Security FFI, persisted by default with 7-day retention

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
ADR-0018 chose an encrypted append-only log for clipboard history with `chacha20poly1305` and a Keychain key, but left two things open: the measured size of the dependency inside our build, and whether unpinned history persists across restarts by default (listed under "Known decisions without an ADR yet"). The user delegated the default to the implementer for Phase 2 ("decided default — user delegated").

Measured while building Phase 2 (2026-12-19, aarch64, `opt-level="z"`, fat LTO, `panic="abort"`, stripped; a small program doing serde_json + one encrypt/decrypt vs. serde_json only):
- `__text` +5,564 B, `__const` +696 B (≈ +6.3 KB of code/data). The stripped Mach-O size did not change (319,296 → 319,360 B) because the code fits in existing 16 KB page padding; the worst case is one more page (+16 KB), matching research 03's +16 KB.
- `Cargo.lock` gains 5 packages (`chacha20poly1305` 0.11.0, `aead` 0.6.1, `chacha20` 0.10.2, `poly1305` 0.9.1, `universal-hash` 0.6.1); `cipher`, `crypto-common`, `hybrid-array`, `inout`, `typenum`, `ctutils`, `cmov` were already in GPUI's tree. Built with `default-features = false, features = ["alloc"]`, so no `getrandom`: nonces and the key come from `arc4random_buf` via `kestrel_platform::clipboard::random_bytes`.

Runtime (debug build, M-series, macOS 27): 200 clips (40–1,540 B each) load and decrypt in 52 ms on a background thread; the log is 270 KB; idle footprint 13 MB with 200 clips vs 12 MB with none.

`objc2-security` is in GPUI's tree, but the Keychain needs only three calls (`SecItemCopyMatching`, `SecItemAdd`, `SecItemDelete`) plus constants.

## Decision
Add `chacha20poly1305` 0.11 (`default-features = false, features = ["alloc"]`) as a workspace dependency used only by `kestrel-mod-clipboard`, and talk to the Keychain with ~60 lines of raw Security-framework FFI over `core-foundation` in `kestrel-platform` (generic-password item "Kestrel Clipboard History" / "history-key", created on first use; read off the main thread because the system may prompt). Default: **persist unpinned history across restarts with 7-day retention** (since last use), pinned clips forever, concealed clips and copies from ignored apps never written; a "Keep history across restarts" toggle turns persistence off (then only pinned clips are written). Files live under `data_dir()`: `clipboard.log` (frames `[u32 len][u32 crc32][nonce ‖ ciphertext]` after an 8-byte magic) and `clips/<hash>.<ext>.enc` for images, rich text and text over 16 KB. No key (Keychain error, denied prompt, or `KESTREL_NO_KEYCHAIN=1`) means RAM-only history: images are then not recorded and long text keeps only its 16 KB prefix.

## Alternatives considered

### Option A — `objc2-security` bindings for the Keychain
- **What:** Enable `objc2-security` (already in GPUI's tree) with the `SecItem` feature.
- **Pros:** Generated, typed bindings.
- **Cons:** Another direct dependency and feature set to keep in sync with GPUI's pin for three C calls; the CF dictionaries still need `core-foundation`, which we already use.
- **Why not:** ADR-0003 step 2 (OS framework via FFI) costs less here.

### Option B — Do not persist unpinned history by default (RAM only, opt in)
- **What:** Like macOS Spotlight clipboard history (opt-in, 8 h default).
- **Pros:** Smallest privacy footprint.
- **Cons:** Flycut and Maccy, the apps being replaced, persist by default; users switching lose history on every restart or update.
- **Why not:** Research 03 §4 recommends persisting with 7-day retention; password-manager output is filtered by markers and the ignore list, and everything on disk is encrypted.

### Option C — Plaintext fallback when the Keychain is unavailable
- **Why not:** Already rejected in ADR-0018 (Option E); history falls back to RAM only.

### Option D — `getrandom` feature of `chacha20poly1305`
- **What:** Let `aead` generate nonces.
- **Why not:** Pulls `getrandom` 0.4 features we do not need; `arc4random_buf` is one libc call.

## Consequences
- Good: ≈ +6 KB code; history survives restarts and is unreadable without the Keychain item; torn tails are truncated, a log under a different key is moved aside to `clipboard.log.unreadable`, never deleted.
- Bad / tradeoffs: dev builds are ad-hoc signed with a new code hash each build, so the Keychain asks for access on every rebuild (blocking history load until answered); use `KESTREL_NO_KEYCHAIN=1` in development. With persistence off, unpinned image blobs stay on disk (encrypted) until the next launch's compaction removes them.
- Risks: deleting the Keychain item makes existing history unreadable (by design). Retention is checked once a minute while running and at launch.

## Revisit when
- Stable code signing lands (ADR-0022): consider the data-protection keychain and drop the dev env var.
- History grows past ~5k clips (ADR-0018: system SQLite).
- Users ask for a different default retention.

## Sources
- `docs/research/03-clipboard-storage.md` §4.
- ADR-0003, ADR-0018.
- Measurements in this change (standalone size probe; `top -l 1 -pid <pid> -stats mem`).
