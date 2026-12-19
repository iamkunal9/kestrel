# 0036. Bundle id `dev.kestrel.Kestrel`, signing-identity fallback chain, committed app icon

- **Status:** Accepted (signing step superseded by 0063)
- **Date:** 2026-12-19

## Context
ADR-0022 chose a `scripts/bundle.sh` + stable signing + notarization but left the final bundle identifier `Not recorded` (research used `dev.kestrel.app` and `dev.kestrel.Kestrel.dev`). TCC grants, `SMAppService` login items (ADR-0037) and the settings path all key off the bundle id and designated requirement (DR), so changing the id later silently drops every user's grants. This machine has Command Line Tools only (no Xcode `metal`, no Apple Development certificate; `security find-identity -v -p codesigning` lists 0 identities). Disk is tight (~12 GB free), so the script must reuse the shared `CARGO_TARGET_DIR` instead of a `--target aarch64-apple-darwin` second target dir.

Measured (2026-12-19, this machine): release binary 4,892,768 B (default features incl. dev-shaders); bundle zip 3.0 MB; `AppIcon.icns` 435 KB (10 PNG reps, 16–1024 px). Signing with a self-signed "Kestrel Dev" certificate gives `designated => identifier "dev.kestrel.Kestrel" and certificate leaf = H"…"`, which does not change across rebuilds. Release build in the shared target dir: 53 s incremental.

## Decision
Use `CFBundleIdentifier = dev.kestrel.Kestrel` for every build (dev and release) and pass the same `--identifier` to `codesign`. `scripts/bundle.sh` signs with, in order: `$KESTREL_SIGN_IDENTITY`; else a self-signed "Kestrel Dev" identity if one is in the keychain (created by `scripts/dev-cert.sh` with openssl + `security import`); else ad-hoc with a loud warning that TCC grants won't persist. Hardened runtime, secure timestamp and `scripts/Kestrel.entitlements` (`audio-input` only) apply when the identity is a Developer ID; notarization runs when `KESTREL_NOTARY_PROFILE` is set. The script drops `dev-shaders` automatically when `xcrun -f metal` succeeds. The app icon is an SVG squircle (graphite background, cobalt mark from `BrandNameLogoConcepts.html`) rendered once by `scripts/make-icon.sh` (NSImage via `swift`, `sips`, `iconutil`); the generated `crates/kestrel-app/assets/AppIcon.icns` is committed so builds need neither the script nor Xcode. `NSAppleEventsUsageDescription` is omitted because no module sends Apple Events (paste uses CGEventPost, ADR-0016).

## Alternatives considered

### Option A — Separate dev id (`dev.kestrel.Kestrel.dev`)
- **What:** Different identifier for development bundles.
- **Pros:** Dev and release grants and settings never collide.
- **Cons:** Two TCC entries and two login items on a developer's Mac; settings path is the same anyway (`~/Library/Application Support/Kestrel`).
- **Why not:** Only one person builds today; revisit with a team.

### Option B — Require a stable identity (fail instead of ad-hoc)
- **What:** ADR-0022's "never ad-hoc".
- **Pros:** No silently lost grants.
- **Cons:** CI and first-time contributors cannot build a bundle at all.
- **Why not:** Ad-hoc stays possible but warns; CI artifacts don't need TCC.

### Option C — Render the icon at build time with `qlmanage`
- **What:** Generate the .icns in bundle.sh.
- **Pros:** No binary file in git.
- **Cons:** `qlmanage -t` thumbnails add a white background (breaks the squircle's transparent corners); adds seconds and a tool dependency to every bundle.
- **Why not:** A 435 KB committed asset is simpler and deterministic.

### Option D — Build `--target aarch64-apple-darwin` as in the research sketch
- **What:** Explicit target triple.
- **Pros:** Explicit arch.
- **Cons:** A second full target directory (~1 GB) next to the host one.
- **Why not:** The host is arm64; the script warns when it isn't.

## Consequences
- Good: one id everywhere; grants persist across rebuilds once "Kestrel Dev" exists; Xcode machines and CI get precompiled shaders automatically.
- Bad / tradeoffs: a self-signed identity is not trusted for Gatekeeper (`find-identity -v` omits it) — fine for development only. `dev-cert.sh` needs the keychain password for `set-key-partition-list`, otherwise codesign shows one "Always Allow" dialog.
- Risks: the product name is still Proposed (ADR-0007); renaming would mean a new bundle id and re-granting permissions.

## Revisit when
- A second developer or a team signing identity appears (Option A).
- The product name changes (ADR-0007).

## Sources
- `docs/research/06-architecture-build.md` §7; `docs/research/02-system-integration.md` §4.
- https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements
