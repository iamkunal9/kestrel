# AGENTS.md

**Kestrel** (working name, ADR-0007) is an all-in-one macOS menu-bar utility written in Rust + GPUI with no webview (ADR-0001). It replaces separate keep-awake, screenshot/OCR, hold-to-dictate and clipboard-history apps with one low-resource process (ADR-0002). Targets: idle RSS < 25 MB, ~0% idle CPU, small binary, few dependencies (ADR-0003). macOS first; all OS code sits behind platform traits so Windows/Linux can follow (ADR-0004). Features are modules registered in one place (ADR-0005); the long-term goal is a Raycast-style launcher.

## Layout
- `design/stitch/` — source designs from Google Stitch: `DESIGN.md` (tokens), `screens/**.html`, `renders/*.png` (rendered screens). The UI spec; it was drawn from reference screenshots of Amphetamine, Shottr and Wispr Flow menus (not redistributed). Do not edit; re-export from Stitch instead.
- `docs/decisions/` — Architecture Decision Records (see below).
- `docs/research/` — research reports that back the ADRs.
- `docs/PLAN.md` — phased delivery plan.
- `crates/` — Cargo workspace members (see `docs/PLAN.md` for the module map).

## Commands
- Build: `cargo build` (release: `cargo build --release`)
- Test: `cargo test --workspace`
- Lint: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check`
- Run: `cargo run` (binary `kestrel`; menu-bar icon only, no Dock icon). `KESTREL_LOG=info` for logs; `KESTREL_OPEN=popover`, `KESTREL_OPEN=settings[:awake|general|…]`, `KESTREL_OPEN=onboarding` or `KESTREL_OPEN=launcher` opens a surface at launch (screenshots, manual QA); `KESTREL_LAUNCHER_QUERY=<text>` pre-fills the launcher's search (logs show counts and timings, never names).
- Build without some modules: `cargo build -p kestrel-app --no-default-features --features awake,clipboard,dev-shaders`
- `dev-shaders` (default) compiles Metal shaders at runtime because this machine has only Command Line Tools; release/CI builds with Xcode should drop it (ADR-0009).
- Flavours (ADR-0071): every local build is **Kestrel Dev** (`dist/Kestrel Dev.app`, bundle id `dev.kestrel.Kestrel.dev`, DEV icon, data in `~/Library/Application Support/Kestrel Dev`, own Keychain items, no auto-update) and runs next to the installed official app. Only `KESTREL_FLAVOR=release` (set by `scripts/release.sh`) builds the official `dist/Kestrel.app`.
- Bundle: `scripts/bundle.sh [--skip-build] [--zip] [--dmg]` → `dist/Kestrel Dev.app` (honors `CARGO_TARGET_DIR`; drops `dev-shaders` when `xcrun -f metal` exists; copies `LICENSE` and `THIRD_PARTY_NOTICES` to `Contents/Resources/Licenses/`; ADR-0036, ADR-0062). Run it with `open --env KESTREL_OPEN=… "dist/Kestrel Dev.app"`. App icon: edit `crates/kestrel-app/assets/AppIcon.svg`, then `scripts/make-icon.sh`.
- Release + updates: `scripts/update-key.sh` once creates the update signing key (`~/.config/kestrel/update-signing-key.pem`, never in the repo; back it up) and writes `crates/kestrel-app/assets/update-public-key.bin`. To release: bump `[workspace.package] version` in `Cargo.toml`, commit, push, then `git tag -a v<version> -m "<one-line notes>" && git push origin v<version>`; `.github/workflows/release.yml` builds, signs with "Kestrel Release" (`scripts/release-cert.sh`, secrets in the `release` environment) and publishes the zip, `latest.json` and `latest.json.sig` (ADR-0069). `scripts/release.sh` does the same build locally into `dist/release/`. The app reads `KESTREL_UPDATE_FEED` at compile time only (default: the GitHub latest-release URL). `KESTREL_UPDATE_NOW=1` (dev hooks) checks and installs at launch for end-to-end tests (build with `KESTREL_FLAVOR=release`, since dev builds never update); run those with `open --env HOME=<tmp> --env KESTREL_NO_KEYCHAIN=1` (ADR-0064).
- Dimming (ADR-0078): `KESTREL_DIM_AFTER=<seconds>` (dev hooks) shortens the delay; `kestrel --restore-screen <pid>` is the crash helper that restores brightness, started by the app itself.
- Launcher index helper: `kestrel --launcher-index <index-file> <config-json>` builds the launcher's file index at background priority and prints one JSON line of counts; the app runs it itself (ADR-0073). The index lives in the data folder under `launcher/`.
- Notices: `scripts/notices.sh` regenerates `THIRD_PARTY_NOTICES` from `cargo metadata`; run it after any `Cargo.lock` change (ADR-0062).
- Signing: `scripts/dev-cert.sh` once creates the self-signed "Kestrel Dev" identity; bundle.sh uses it automatically. It only lets codesign use that key and never changes keychain partition lists; if macOS prompts on first signing, click "Always Allow" (ADR-0063). Ad-hoc builds change cdhash each build, so TCC grants silently stop matching.
- TCC: test permission flows only from the bundle launched with `open` (a terminal launch charges the terminal). Reset with `tccutil reset Accessibility dev.kestrel.Kestrel.dev` (dev) or `dev.kestrel.Kestrel` (official) (also `ScreenCapture`, `Microphone`, `ListenEvent`, `SpeechRecognition`). Launch at login (SMAppService) also needs the bundle.
- Measure: Activity Monitor "Memory" / `top -l 1 -pid <pid> -stats mem` = phys_footprint (the budget metric, ADR-0014).

## Adding a module
1. `crates/kestrel-mod-<name>/` implementing `kestrel_module_api::Module` (see `kestrel-mod-awake` for a complete example).
2. Add it to `[workspace.dependencies]`, as an optional dep + feature in `crates/kestrel-app/Cargo.toml`.
3. One line in `crates/kestrel-app/src/modules.rs`. Its panel tiles or group, settings pane, search commands and feed are picked up automatically.

## Engineering rules
- Every view reads colors/sizes/fonts from the theme (ADR-0006). No hard-coded hex values or pixel offsets in views.
- Window placement uses the display service (notch, safe area, scale) at show time (ADR-0008).
- No polling where an OS event source exists; no work while idle; free capture/audio/model memory when done.
- Feature code calls platform traits, never AppKit directly.
- Before adding a crate, follow the order in ADR-0003 and record the size impact in a new ADR.

## Decision records — required
- Before proposing or making a significant choice, read `docs/decisions/README.md` and relevant ADRs. Only `Accepted` ADRs are in force; check their "Alternatives considered" before suggesting an option — it may already be rejected.
- Significant = new/removed dependency, architecture or infra change, model/provider change, data format/schema change, security tradeoff, or reversing an earlier decision.
- Every significant choice gets a new ADR (copy `docs/decisions/0000-template.md`) and a row in the index, in the same change as the code.
- ADRs are immutable history: only Status, links and typos may change. To change a decision, write a new ADR with `Supersedes: NNNN` and set the old one to `Superseded by NNNN`. Never delete ADRs.
- Never invent rationale; write `Not recorded` and ask.
- Reference the ADR in commit messages, e.g. `feat: add clipboard store (ADR-0012)`.
