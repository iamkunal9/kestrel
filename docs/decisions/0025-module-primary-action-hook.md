# 0025. `Module::primary_action` for the popover footer button

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
The popover design (`QuipBarMenuPopover`) has a "Paste Latest" button in the footer. Phase 1 rendered it disabled because no module could provide it, and the shell must not name a specific module (ADR-0005: adding a module never edits the popover). ADR-0010 caps `Module` at ~10 required methods; optional methods have defaults.

## Decision
Add an optional `fn primary_action(&self, cx: &App) -> Option<Command>` (default `None`) to `Module`. The popover footer shows the first enabled module (registry order) whose action is `Some`, closing the popover before running it; with none it shows the disabled placeholder. The clipboard module returns "Paste Latest" while history is not empty.

## Alternatives considered

### Option A — Hard-code the clipboard in the popover
- **Why not:** Breaks ADR-0005; the build without the `clipboard` feature would need `#[cfg]` in the shell.

### Option B — A user setting choosing which command the footer runs
- **Pros:** Flexible.
- **Cons:** UI and settings schema for a single button nobody asked to configure.
- **Why not:** Not needed until two modules offer a primary action.

## Consequences
- Good: one optional method; modules without it are unaffected.
- Bad / tradeoffs: registry order decides when several modules offer an action.

## Revisit when
- A second module implements `primary_action`.

## Sources
- ADR-0005, ADR-0010; design `design/stitch/renders/QuipBarMenuPopover.png`.
