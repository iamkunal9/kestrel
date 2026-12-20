# 0023. Auto-update deferred; later a hand-rolled signed updater instead of Sparkle

- **Status:** Superseded by 0064
- **Date:** 2026-12-19

## Context
Kestrel ships outside the App Store as a notarized zip/DMG from GitHub Releases (ADR-0022), so it needs its own update path. The release binary is ~3.7 MB (ADR-0014). Measured (report 06): Sparkle 2.11.0 (2026-12-13) is a 3.0 MB framework on disk, universal (Sparkle binary 956 KB, Autoupdate 708 KB, Updater.app 344 KB, XPC services 408 KB), loaded at launch if linked, with an AppKit UI. `ed25519-dalek` 3.0.0 adds +17 KB and 15 crates; `minisign-verify` 0.3.2 is about the same size with 1 crate. `semver` is already in GPUI's tree.

## Decision
Ship v1 without auto-update: a "Check for updates" menu item plus an optional weekly check of the GitHub releases API (~60 LOC, 0 new crates), showing a banner linking to the release page. Later, implement a hand-rolled updater (~250 LOC, estimate): signed `appcast.json`, download to `~/Library/Caches/Kestrel/`, verify an ed25519/minisign signature, then verify `codesign --verify --deep --strict` and the same Team ID, and swap the bundle atomically — not Sparkle.

## Alternatives considered

### Option A — Sparkle 2.11.0
- **What:** The standard macOS updater framework.
- **Pros:** Battle-tested; delta updates; EdDSA; standard UI.
- **Cons:** +3.0 MB (nearly doubles the bundle relative to the ~3.7 MB binary); Obj-C framework to embed, sign and bridge; costs startup and RAM unless `dlopen`ed lazily; AppKit UI, not GPUI.
- **Why not:** Size and integration cost against ADR-0003.

### Option B — `self_update` 1.4.0
- **What:** Generic GitHub-release binary swapper.
- **Pros:** Ready-made.
- **Cons:** Built for CLIs; doesn't understand `.app` bundles or codesign; pulls reqwest/tokio-ish HTTP stacks (estimate).
- **Why not:** Wrong shape and conflicts with ADR-0011.

### Option C — `cargo-packager` updater
- **What:** Tauri-style updater plugin.
- **Pros:** Ready.
- **Cons:** Ties us to packager's formats; large dependency tree.
- **Why not:** Packaging already chose a shell script (ADR-0022).

### Option D — Full auto-update in v1
- **Pros:** Users stay current automatically.
- **Cons:** ~250 LOC of security-sensitive code before there are users to update.
- **Why not:** Deferred until the trigger below.

## Consequences
- Good: 0 bytes and 0 crates in v1; later design gives two independent signature checks (ed25519 + Apple codesign).
- Bad / tradeoffs: v1 users update manually.
- Risks: in-place swap fails when the app is not in a user-writable location — fall back to "Move to Applications" instructions. Which signature crate (`ed25519-dalek` vs `minisign-verify`) is `Not recorded`.

## Revisit when
- More than ~2% of users stay on old versions for 30+ days.

## Sources
- `docs/research/06-architecture-build.md` §8 (and versions table).
- https://github.com/sparkle-project/Sparkle/releases/tag/2.11.0
