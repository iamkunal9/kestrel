# Kestrel

An all-in-one macOS menu-bar utility — clipboard history, screenshots with OCR and annotation, hold-fn voice dictation and keep-awake — built in Rust with GPUI. No webview, low RAM, ~0% idle CPU.

- Design spec: [`design/stitch/`](design/stitch/) (tokens in `DESIGN.md`, rendered screens in `renders/`)
- Plan: [`docs/PLAN.md`](docs/PLAN.md)
- Architecture decisions: [`docs/decisions/`](docs/decisions/)
- Research behind the decisions: [`docs/research/`](docs/research/)

## Run

```sh
cargo run                      # menu-bar icon appears; click it for the command deck
KESTREL_OPEN=settings cargo run
cargo test --workspace
```

Requires macOS 14+ and Rust 1.100. Builds with Command Line Tools only (runtime shaders); release builds for distribution need Xcode.

## Install (app bundle)

```sh
scripts/dev-cert.sh            # once: self-signed "Kestrel Dev" signing identity (keeps permissions across rebuilds)
scripts/bundle.sh              # release build → dist/Kestrel.app (signed); add --zip / --dmg for archives
open dist/Kestrel.app          # or drag it to /Applications
```

`bundle.sh` signs with `$KESTREL_SIGN_IDENTITY`, else "Kestrel Dev", else ad-hoc (permission grants then reset on every rebuild). With a Developer ID identity it enables the hardened runtime, and with `KESTREL_NOTARY_PROFILE` (an `xcrun notarytool store-credentials` profile) it notarizes and staples. On machines with Xcode it precompiles shaders automatically. Launch at login and stable privacy permissions only work from the bundle, launched with `open` (not from a terminal). The first launch opens a short welcome window; Kestrel then lives only in the menu bar.
