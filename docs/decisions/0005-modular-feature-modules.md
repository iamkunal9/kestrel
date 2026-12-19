# 0005. Feature modules with a static registry (path to a Raycast-style launcher)

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
User: "Think of it like making modular code so that, in the future, if I have to add one more type of stuff in that, I can easily do it", and the future goal is "similar to the Raycast" with a ⌘/⌥-Space command palette. The designs already show modules plugged into shared surfaces: module cards on the popover, a unified search ("Search clips, voice, shots, or run command…"), a mixed recent-items feed, and one settings pane per module.

## Decision
Each feature is a self-contained module implementing a common `Module` contract (identity, popover card, settings pane, search provider, commands/actions, hotkeys, lifecycle). Modules are compiled in and registered statically in one place (and can be excluded by Cargo feature); no runtime plugin loading for now. Shared surfaces (popover, search, history feed, settings window, launcher later) iterate the registry rather than knowing modules by name. Exact trait shapes and crate layout come from `docs/research/06-architecture-build.md` and a follow-up ADR.

## Alternatives considered

### Option A — Hard-wired screens
- **What:** Popover/settings directly reference Clipboard/Voice/etc.
- **Pros:** Simplest for 4 modules.
- **Cons:** Every new module edits every surface.
- **Why not:** Contradicts the extensibility requirement.

### Option B — Dynamic plugins now (WASM / dylib)
- **What:** Load extensions at runtime like Raycast.
- **Pros:** Third-party extensions.
- **Cons:** WASM runtimes add several MB; Rust has no stable dylib ABI; large security surface.
- **Why not:** Not needed yet; the static trait can later be adapted by an "extension host" module.

## Consequences
- Good: adding a module = new folder/crate + one registry line; disabled modules cost nothing.
- Bad / tradeoffs: trait must stay general enough for the launcher; some boilerplate per module.
- Risks: over-abstraction — keep the trait minimal and grow it only when a second module needs a hook.

## Revisit when
- Third-party extensions are wanted (launcher phase).
- The trait grows past ~10 required methods.

## Sources
- User request (2026-12-19); `design/stitch/renders/QuipBarMenuPopover.png`.
