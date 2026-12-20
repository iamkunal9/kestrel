# 0069. Releases built and signed by a tag-triggered GitHub workflow

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
ADR-0064 added a signed updater: the app downloads `latest.json` from the newest GitHub
release, checks its ECDSA signature against a compiled-in key, and only installs a bundle
whose code signature satisfies the running app's designated requirement. Releases were
meant to be built locally with `scripts/release.sh` and uploaded by hand.

The user asked for releases to happen in CI on version tags, and for the push CI to stop
doing bundle, binary-size and idle-memory checks ("we simply need a release CI which runs
on version bumps").

Two signing keys are involved. The update key (`update-signing-key.pem`) is a file. The
local code-signing identity, "Kestrel Dev" (ADR-0063), was imported non-extractable into
the login keychain on purpose, so CI cannot use it. Ad-hoc signatures change their
designated requirement every build, so an ad-hoc-signed release could never update.

## Decision
- `.github/workflows/release.yml` runs on `v*` tags. It fails unless the tag equals
  `v<workspace version>`, builds with Xcode (precompiled shaders), signs the app with a
  dedicated self-signed **"Kestrel Release"** identity, runs `scripts/release.sh` to write
  and sign `latest.json`, and publishes a GitHub release with the zip, `latest.json` and
  `latest.json.sig`. The tag's message (annotated tags) becomes the in-app notes.
- The identity is made once by `scripts/release-cert.sh` (RSA-3072, 20 years) into
  `~/.config/kestrel/release-signing.p12` + `.pass`. `scripts/ci-keychain.sh` imports it
  into a throwaway keychain with a random password for the job and deletes it afterwards.
- The p12, its password and the update key are GitHub Actions secrets in a `release`
  **environment** whose deployments are limited to `v*` tags. Push CI and pull requests
  never see them.
- Push CI (`ci.yml`) is now format, clippy, tests (macOS) and the licence gate (Linux,
  because cargo-deny-action is a container action). Bundle, size and memory checks and
  the artifact upload are removed.

## Alternatives considered

### Option A — Keep the keys on the Mac; CI drafts, a local command signs and publishes
- **Pros:** Keys never leave this Mac.
- **Cons:** Every release needs a manual step on this machine.
- **Why not:** The user chose full automation and accepted the keys in GitHub secrets.

### Option B — Reuse "Kestrel Dev" in CI
- **Why not:** Its key is non-extractable by design (ADR-0063); making it extractable
  would also weaken the local setup.

### Option C — Developer ID + notarization in CI
- **Why not now:** No Apple Developer account yet (deferred by the user). When added,
  installed self-signed copies will refuse a Developer-ID-signed update (different
  designated requirement); that switch needs one manual reinstall.

## Consequences
- Good: `git tag v0.1.1 && git push origin v0.1.1` publishes a release every installed
  copy offers to install. Push CI is fast and only reports real breakage.
- Bad / tradeoffs: Anyone able to run a workflow in the `release` environment (repo
  admins, a compromised GitHub account) could publish a malicious signed update. Local
  dev builds ("Kestrel Dev") will refuse CI releases: they are not the same signer.
  Gatekeeper still blocks the first open of a self-signed app (Open Anyway).
- Risks: Losing `release-signing.p12` or the update key means installed copies can never
  update again; both must be backed up off this Mac.

## Revisit when
- An Apple Developer ID is available (switch the release identity, add notarization).
- More people get write access to the repository (add required reviewers to `release`).

## Sources
- GitHub Docs: environments, deployment protection rules, encrypted secrets.
- ADR-0064 (updater), ADR-0063 (dev certificate), ADR-0036 (signing fallback chain).
