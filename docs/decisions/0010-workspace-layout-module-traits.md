# 0010. Cargo workspace layout and the Module trait

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
ADR-0005 chose self-contained feature modules with a static registry and deferred the exact trait shapes and crate layout to `docs/research/06-architecture-build.md`. This ADR refines ADR-0005; it does not supersede it.

Measured on the M2 (report 06): a clean dev build of a GPUI 0.3 app takes 43 s; clean release builds 59–122 s depending on LTO; touching the binary crate costs 3.49 s, mostly linking a 52 MB debug binary. GPUI dominates clean builds, so splitting our own code is cheap. GPUI keybindings fire only while a GPUI window has focus, so global hotkeys must come from the platform layer and be dispatched as GPUI actions. The designs show shared surfaces fed by every module: popover cards, unified search ("Search clips, voice, shots, or run command…"), a mixed recent-items feed, and one settings pane per module.

## Decision
Use a Cargo workspace under `crates/`: `kestrel-core` (pure Rust, no GPUI/objc2), `kestrel-ui` (theme + components), `kestrel-platform` (OS services with `#[cfg(target_os)]` impls), `kestrel-module-api` (`Module` trait, `Command`, `ModuleRegistry: gpui::Global`, shared settings access), one `kestrel-mod-*` crate per module, and the `kestrel-app` binary, where each module is an optional dependency behind a Cargo feature and registered by one `#[cfg(feature)]` line in `kestrel-app/src/modules.rs`. `Module` requires identity, a popover card and a settings pane; everything else is a default method: `init`/`activate`/`suspend`, `status` (header badge), `commands` (unified search, later the launcher), `recent` + `open_item` (mixed feed). Search runs synchronously over in-memory data with a ~2 ms budget. Separate `SearchProvider`/`FeedSource` traits (as sketched in report 06) are deferred until a module needs an indexed or asynchronous source; folding them into `Module` keeps one trait to implement.

## Alternatives considered

### Option A — Single crate with `mod clipboard;` etc.
- **What:** One package; modules are Rust modules.
- **Pros:** Simplest; one `Cargo.toml`.
- **Cons:** Every edit recompiles the whole app crate; boundaries are convention only; feature gating needs `#[cfg(feature)]` on every `mod` and `use`; core can't be tested without GPUI.
- **Why not:** Fails the "modular" and "pure-testable core" goals of ADR-0005.

### Option B — Crate per component (`kestrel-ui-button`, …)
- **What:** Very fine-grained crates.
- **Pros:** Maximum build parallelism.
- **Cons:** `Cargo.toml` churn; generic code still monomorphises in the leaf.
- **Why not:** Over-split; ~10 crates is the sweet spot.

### Option C — Dynamic libraries (`cdylib` modules)
- **What:** Load modules at runtime.
- **Pros:** Runtime loading.
- **Cons:** No stable Rust ABI; each dylib duplicates `std` and GPUI; code signing gets harder.
- **Why not:** Defeats the size and RAM goals (already rejected in ADR-0005).

### Option D — `inventory`-style auto-registration
- **What:** Linker-section registration (`inventory` 0.3 is already in GPUI's tree, 0 extra crates).
- **Pros:** No central list.
- **Cons:** Hidden linker magic that interacts with feature flags and LTO in surprising ways.
- **Why not:** An explicit list is clearer for ~5–10 modules.

### Option E — In-process WASM extensions now
- **What:** `wasmtime` 51 or `wasmi` 2.0.6.
- **Pros:** Sandboxed third-party extensions.
- **Cons:** Measured: `wasmtime` +3.0 MB, 73 crates, +71 s clean build, needs `allow-jit` under hardened runtime; `wasmi` +0.80 MB, 16 crates, interpreted.
- **Why not:** Not needed yet. For the future launcher, the first dynamic source should be out-of-process manifest extensions (JSON-RPC over stdio, 0 bytes in core); `wasmi` only if in-process sandboxing is required; never `wasmtime` in core.

## Consequences
- Good: adding a module = one crate + one registration line; `cargo build -p kestrel-app --no-default-features --features clipboard,awake` drops voice/capture code and their deps; the compiler enforces that modules only see `kestrel-module-api` and that core has no GPUI/AppKit.
- Bad / tradeoffs: more `Cargo.toml` files; trait boilerplate per module.
- Risks: the `Module` trait grows too large (ADR-0005 limit: ~10 required methods). No `#[cfg(target_os)]` outside `kestrel-platform` (and `kestrel-app/src/main.rs` if needed).

## Revisit when
- More than 10 modules, or module crates with heavy deps (whisper.cpp, ONNX): split `kestrel-platform` per OS and make heavy modules default-off.
- Windows/Linux work starts: split per-OS platform crates and add a CI matrix.
- Third-party extensions become a priority: prototype out-of-process extensions first.

## Sources
- `docs/research/06-architecture-build.md` §1, §2, §9, §10.
- ADR-0005.
