# 0064. Signed self-updater: P-256 manifest signature via Security.framework, same-signer check, atomic swap

- **Status:** Accepted
- **Date:** 2026-12-20
- **Supersedes:** 0023

## Context
ADR-0023 deferred auto-update and sketched a hand-rolled updater (signed `appcast.json`, ed25519 or minisign, codesign + Team ID check, atomic swap) instead of Sparkle (+3.0 MB). The user asked for auto-update now, with "ask first" behaviour: check daily, show the update, install and relaunch on one click. There is no Apple Developer ID yet: builds are signed with the self-signed "Kestrel Dev" certificate (ADR-0036, ADR-0063), so there is no Team ID to pin. The zipped app is ~4.1 MB.

Measured on this machine (2026-12-20): Security.framework verifies an `openssl dgst -sha256 -sign` P-256 signature with `SecKeyVerifySignature` (`kSecKeyAlgorithmECDSASignatureMessageX962SHA256`); `SecStaticCodeCheckValidityWithErrors` against the running app's designated requirement accepts a bundle signed by the same certificate and rejects an ad-hoc re-signed one with `errSecCSReqFailed` (-67050); `renamex_np(RENAME_SWAP)` swaps two directories atomically on APFS.

## Decision
A built-in updater (`crates/kestrel-app/src/update.rs`, primitives in `kestrel_platform::update`, manifest rules in `kestrel_core::update`) with 0 new crates:
- Feed: `latest.json` (version, url, sha256, size, notes) and `latest.json.sig` (DER ECDSA P-256 over the exact file bytes) on the latest GitHub release. The public key (`crates/kestrel-app/assets/update-public-key.bin`, 65 bytes) is compiled in; the private key stays outside the repo (`scripts/update-key.sh`, default `~/.config/kestrel/update-signing-key.pem`). `scripts/release.sh` builds, zips and signs.
- Check: about once a day (first check 90 s after launch), plus "Check Now" in Settings and "Check for Updates…" in the menu-bar menu; switchable in Settings (`check_for_updates`, default on). Only a strictly newer `MAJOR.MINOR.PATCH` is offered. HTTPS only, except plain HTTP to loopback for local tests.
- Install (only on click): download ≤ the signed size (cap 128 MB) to `~/Library/Caches/Kestrel/update`, match size and SHA-256, unpack with `ditto`, require the bundle's `CFBundleShortVersionString` to equal the manifest's, require a strictly valid signature (nested code, all architectures) that satisfies the **running app's designated requirement** (same identifier and same leaf certificate today; same Team ID once Developer ID-signed), copy next to the installed app, check again, `renamex_np` swap, delete the old copy, relaunch via a detached `/bin/sh` that waits for our pid and runs `open`.

## Alternatives considered

### Option A — ed25519 via `ed25519-dalek` or `minisign-verify` (ADR-0023's plan)
- **What:** Pure-Rust signature check.
- **Pros:** Portable to Windows/Linux unchanged; small, fast keys.
- **Cons:** +1 to 15 crates and ~17 KB; minisign needs a separate tool to sign releases.
- **Why not:** Security.framework already verifies P-256 at 0 bytes, and `openssl` (preinstalled) signs. Windows/Linux need their own install step anyway; a crate can be added there.

### Option B — Pin the Team ID
- **What:** Require `anchor apple generic and certificate leaf[subject.OU] = <TEAM>`.
- **Pros:** Survives certificate renewal.
- **Cons:** No Team ID exists yet (self-signed dev certificate).
- **Why not:** The designated requirement of the running copy covers both cases: a Developer ID build's requirement already names its Team ID.

### Option C — Sparkle 2
- **Why not:** Unchanged from ADR-0023: +3.0 MB framework and an AppKit UI.

### Option D — Silent install on quit
- **What:** Download in the background and replace the app when it quits.
- **Pros:** No click.
- **Cons:** Replaces code without the user knowing; surprises during a dictation or capture.
- **Why not:** The user chose "ask first".

## Consequences
- Good: two independent checks (manifest signature, then Apple code signature tied to the installed copy's signer); a failed step never touches the installed app; TCC grants and the Keychain ACL survive because the signer is unchanged; 0 new crates; release binary +50,832 B (7,653,616 → 7,704,448 B with updater code and UI).
- Bad / tradeoffs: moving from the self-signed certificate to a Developer ID changes the designated requirement, so self-signed installs will refuse that first Developer ID update; users reinstall once by hand. Updating needs a writable parent folder (not translocated, not a read-only DMG); otherwise the row says to move Kestrel to Applications. The feed's owner/name (`iamkunal9/kestrel`) is a compile-time default (`KESTREL_UPDATE_FEED`) and must match the published repo.
- Risks: losing the private key stops auto-update for existing installs (back it up). A leaked key alone cannot push code: the bundle must also carry our code signature. Each check reveals the user's IP to GitHub; the setting turns checks off.

## Revisit when
- A Developer ID is obtained (rotate to Team-ID requirement, notarize releases; note the one-time manual reinstall).
- Windows or Linux builds exist (signature crate and installer per OS).
- Delta updates matter (archive > 20 MB).

## Sources
- `crates/kestrel-platform/src/macos/update.rs` tests (openssl vector, Calculator.app requirement check, directory swap).
- End-to-end run 2026-12-20: 0.1.0 → 0.1.1 installed and relaunched from a local feed; forged manifest, wrong checksum, ad-hoc-signed bundle, version mismatch and oversize download each refused with the installed app unchanged.
- https://developer.apple.com/documentation/security/seckeyverifysignature(_:_:_:_:_:)
- https://developer.apple.com/documentation/security/secstaticcodecheckvaliditywitherrors(_:_:_:_:)
- `man renamex_np`
