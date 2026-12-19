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
