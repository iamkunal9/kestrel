# 0009. GPUI 0.3.0 from crates.io, pinned, minimal features, hand-built components

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
ADR-0001 chose GPUI. This ADR records how we depend on it. GPUI moved out of the Zed monorepo into `zed-industries/gpui` (Zed switched on 2026-12-09) and `gpui` 0.3.0 + `gpui_platform` 0.3.0 were published to crates.io on 2026-12-09, after a 14-month gap since 0.2.2. GPUI is pre-1.0 ("releases can include breaking API changes"), has no MSRV, and already holds 34 unreleased breaking-change fragments for the next release. The next release declares `links = "gpui"`, so Cargo will reject two copies of GPUI in one graph.

Measured on this Mac (report 01/06): hello world 4.57 MB stripped (`opt-level="s"`); probe with status item + popover 3.74 MB (`opt-level="z"` + `font-kit`); GPUI alone is 226 unique crates, 263 for the whole probe. `gpui`'s default features are `font-kit, wayland, x11, windows-manifest`. Without `font-kit`, macOS gets a `NoopTextSystem` and renders no text. `gpui_platform_apple`'s `build.rs` runs `xcrun metal`, which needs full Xcode; Command Line Tools alone fail ("unable to find utility metal"). The `runtime_shaders` feature compiles shaders at first window open instead: 450–880 ms on a cold shader cache, 55–80 ms warm.

## Decision
Depend on `gpui` and `gpui_platform` from crates.io pinned `=0.3.0`, with `default-features = false` and `features = ["font-kit"]`; enable `gpui_platform/runtime_shaders` only through a dev feature (`dev-shaders`) on machines without Xcode's Metal toolchain, and build release binaries with full Xcode (CI) so shaders are precompiled. Build Kestrel's ~10 UI components by hand on GPUI primitives; do not use `gpui-component`.

## Alternatives considered

### Option A — Git dependency on `zed-industries/zed` (`crates/gpui`)
- **What:** Depend on GPUI inside the Zed workspace.
- **Pros:** Unreleased fixes.
- **Cons:** Zed no longer hosts GPUI (moved 2026-12-09); pulls the whole Zed lockfile; `links="gpui"` conflicts with crates.io copies.
- **Why not:** Obsolete.

### Option B — Git dependency on `zed-industries/gpui` at a `rev`
- **What:** Track the standalone repo at a commit.
- **Pros:** Unreleased fixes such as variable-font rendering (PR #477) and `Window::set_bounds`.
- **Cons:** 100+ commits in the 10 days after 0.3.0; breaking changes land daily; every GPUI crate must then come from the same source.
- **Why not:** Kept only as an escape hatch for a specific unreleased fix, applied to all GPUI crates at once.

### Option C — `gpui-component` 1.0.0 (longbridge, released 2026-12-14)
- **What:** 60+ ready widgets (input, list, tabs, popover, theme).
- **Pros:** Saves writing widgets, notably the text input (GPUI's own `examples/input.rs` is 918 lines).
- **Cons:** 86 normal deps including `lsp-types`, `markdown`, `notify`, `ropey 2.0.0-beta.1`, `rust-i18n`, `smol`, `tracing`, `jiff`; pins `gpui =0.3.0`, coupling its release cadence to ours; its default `gpui-pre` feature uses a different render path. Binary size not measured.
- **Why not:** Kestrel needs ~10 simple components (card, keycap, segmented tabs, list row, search field, button, badge), estimated 600–1,000 LOC by hand (search field ~400–600 LOC), versus an estimated several MB and many crates. Conflicts with ADR-0003.

### Option D — Default features / precompiled shaders only
- **What:** Leave `gpui` defaults on; require full Xcode on every machine.
- **Pros:** No feature juggling.
- **Cons:** Defaults pull `wayland`/`x11`/`windows-manifest` flags we don't use; dev machines with only Command Line Tools cannot build at all.
- **Why not:** `default-features=false` + `font-kit` is the minimal working set; `runtime_shaders` unblocks dev machines.

## Consequences
- Good: reproducible builds; GPUI cost is the measured floor (~3.7 MB, 263 crates) with nothing extra from component libraries.
- Bad / tradeoffs: every GPUI minor release needs a migration pass (gpui.rs migration docs); we write and maintain our own text field and widgets.
- Risks: `font-kit` is easy to drop by accident (no text renders) — set it in `[workspace.dependencies]`. Dev builds with `runtime_shaders` show a 0.45–0.9 s first-open stall that release builds must not have. objc2 crates must be upgraded in lockstep with GPUI (it pins `objc2-foundation =0.3.2`).

## Revisit when
- GPUI 0.4 ships (or `gpui_renderer_metal` reaches crates.io): migrate, switch to `GPUI_SHADERS_DIR` precompiled shaders, re-measure first-open time and binary size.
- Binary exceeds ~8 MB or idle footprint exceeds 25 MB with the popover closed.
- `gpui-component` splits into feature-gated widget crates without the LSP/markdown deps.

## Sources
- `docs/research/01-ui-shell.md` §1, §8; `docs/research/06-architecture-build.md` (summary "Important finding", "Second gotcha", §5).
- https://github.com/zed-industries/gpui ; https://github.com/zed-industries/gpui/blob/main/RELEASING.md ; https://github.com/zed-industries/gpui/blob/main/docs/src/platforms/macos.md ; https://github.com/zed-industries/gpui/tree/main/release_notes/breaking ; https://gpui.rs/docs/reference/migrations/
- https://github.com/longbridge/gpui-kit ; https://github.com/zed-industries/gpui/issues/419 ; https://github.com/zed-industries/gpui/pull/477
- https://github.com/zed-industries/gpui/releases (`shaders-metal-d745e2f8fb7d`)
