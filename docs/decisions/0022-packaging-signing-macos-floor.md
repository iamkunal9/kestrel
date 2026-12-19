# 0022. Packaging with `scripts/bundle.sh`, stable signing, notarization; arm64-only, macOS 14 floor

- **Status:** Accepted (bundle id and signing fallback recorded in 0036)
- **Date:** 2026-12-19

## Context
Kestrel must ship as a signed `.app`: launch-at-login (`SMAppService`) only works from a signed bundle; TCC grants (Accessibility, Screen Recording, Microphone) are keyed to the designated requirement, and ad-hoc signatures change cdhash on every build so grants silently stop matching; the mic requires `NSMicrophoneUsageDescription` or the process is killed; `LSUIElement=true` avoids a Dock flash that the GPUI `Accessory` policy alone can cause. Notarization needs a paid Developer ID ($99/yr), hardened runtime and a secure timestamp.

API floors (Apple docs, read 2026-12-19): `SCScreenshotManager` filter API 14.0; `captureImage(in:)` 15.2; `captureScreenshot(rect:)` 26.0; `SMAppService` 13.0; `SpeechAnalyzer` 26.0; `VNRecognizeTextRequest` 10.15; `NSPasteboard.AccessBehavior` 15.4. GPUI 0.3 builds shaders for macOS 12+ and does not constrain the floor. Universal binaries roughly double size (~3.7 → ~7.5 MB, estimate) and release CI time; Apple said macOS 26 is the last release for Intel Macs.

## Decision
Package with a ~60-line `scripts/bundle.sh` that builds `aarch64-apple-darwin`, writes `Info.plist` (`LSUIElement`, `LSMinimumSystemVersion` 14.0, `NSMicrophoneUsageDescription`, `NSSpeechRecognitionUsageDescription`, `NSAppleEventsUsageDescription`), signs with hardened runtime and `com.apple.security.device.audio-input`, and optionally notarizes and staples. Dev builds are always signed with a stable identity (Apple Development or self-signed "Code Signing" certificate, never ad-hoc) and launched as the bundled `.app`; v1 is arm64-only with minimum macOS 14.0 and runtime checks (`isOperatingSystemAtLeastVersion`, runtime class lookup) for newer APIs such as SpeechAnalyzer (26).

## Alternatives considered

### Option A — `cargo-bundle` 0.12.0 (2026-09-20)
- **What:** `[package.metadata.bundle]` driven bundling.
- **Pros:** One command; maintained.
- **Cons:** Limited Info.plist control (custom keys via a plist merge file); no notarization; another tool to install.
- **Why not:** The script gives full control in ~60 lines.

### Option B — `cargo-packager` 0.11.8 (last release 2025-11-27)
- **What:** Tauri-style packager.
- **Pros:** DMG and updater integration.
- **Cons:** Release a year old; heavy and opinionated; updater plugin pulls a large tree.
- **Why not:** Too much for our needs.

### Option C — Universal (arm64 + x86_64) binary
- **Pros:** Intel support.
- **Cons:** ~2× binary and release CI time.
- **Why not:** Intel is a shrinking slice; add on demand (two `cargo build --target` calls + `lipo`).

### Option D — Floor macOS 13 / 15.2 / 26
- **What:** Lower or higher minimum.
- **Pros:** 13 widens reach; 15.2 or 26 simplify capture and speech code.
- **Cons:** Below 14 loses the modern SCK screenshot API; 15.2/26 exclude users for convenience APIs.
- **Why not:** 14.0 is the lowest floor with `SCScreenshotManager`; newer APIs are runtime-gated.

### Option E — Ad-hoc signing in dev
- **Why not:** Every rebuild gets a new cdhash; TCC grants and Keychain ACLs stop matching.

## Consequences
- Good: transparent, reproducible packaging; stable TCC grants during development.
- Bad / tradeoffs: one-time certificate setup per developer; on macOS 14–25 the default speech engine (ADR-0021) is unavailable.
- Risks: binding a 26-only class statically makes dyld fail on 14 — use runtime lookup or weak linking. Set `MACOSX_DEPLOYMENT_TARGET=14.0` in `.cargo/config.toml`. The data-protection keychain needs a keychain-access-group entitlement (verify during packaging). Final bundle identifier is `Not recorded` (reports use `dev.kestrel.app` and `dev.kestrel.Kestrel.dev`; product name is still Proposed, ADR-0007). Distribution channel beyond "zip or DMG from GitHub Releases" is `Not recorded`.

## Revisit when
- Users request Intel support.
- Minimum macOS is raised to ≥ 15.2 or ≥ 26 (see ADR-0019, ADR-0021).
- Sandboxing or App Store distribution is considered (conflicts with event tap and CGEventPost, ADR-0016).

## Sources
- `docs/research/06-architecture-build.md` §7 (and summary table row 7).
- `docs/research/02-system-integration.md` §4 ("Ad-hoc signing and the TCC dev workflow").
- `docs/research/01-ui-shell.md` §3, §5.
- https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements ; https://developer.apple.com/documentation/servicemanagement/smappservice/mainapp
- https://github.com/burtonageo/cargo-bundle ; https://github.com/crabnebula-dev/cargo-packager
