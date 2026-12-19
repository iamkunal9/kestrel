# 0006. Stitch "Crisp Neutral Minimalism" design system as the single source of UI tokens

- **Status:** Accepted (colour tokens superseded by 0046)
- **Date:** 2026-12-19

## Context
The user designed 13 screens in Google Stitch (project 12517479192924921778), exported to `design/stitch/` with `DESIGN.md` and `tailwind.config.js` defining colors (light + dark), typography (DM Sans / Geist / DM Mono), spacing (4px base), radii (4/6/8/12/16), and motion (100 ms state, 180 ms enter, 120 ms exit). Screens are dark-first. Requirement: "Design it properly. Think like a senior designer engineer."

## Decision
Translate `DESIGN.md` tokens 1:1 into a Rust theme (`Theme` with light and dark palettes, type scale, spacing, radii, motion) consumed by all GPUI views; no hard-coded colors or sizes in views. Follow the system appearance (light/dark) by default. Font bundling vs system fonts is decided separately after research (`docs/research/01-ui-shell.md`).

## Alternatives considered

### Option A — Native AppKit look (system colors / SF Pro only)
- **What:** Mimic stock NSMenu/vibrancy.
- **Pros:** Zero font bytes; automatically matches OS.
- **Cons:** Discards the user's designs.
- **Why not:** The user's designs are the spec.

### Option B — Adopt a component library theme (e.g. gpui-component defaults)
- **What:** Use a third-party theme.
- **Pros:** Faster.
- **Cons:** Different look; extra dependency.
- **Why not:** Tokens already exist; library choice is a separate ADR if any.

## Consequences
- Good: consistent UI; re-theming is a token change.
- Bad / tradeoffs: HTML-specific effects (Tailwind shadows/blur) need GPUI equivalents.
- Risks: dark/light parity — both palettes are specified, so test both.

## Revisit when
- The user revises the Stitch design system (re-export and update tokens).

## Sources
- `design/stitch/DESIGN.md`, `design/stitch/tailwind.config.js`, `design/stitch/renders/`.
