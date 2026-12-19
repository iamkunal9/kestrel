# 0046. macOS-native neutral palette that follows the system accent colour

- **Status:** Accepted (accent made opt-in by 0047)
- **Date:** 2026-12-19
- **Supersedes:** 0006 (colour tokens only; type, spacing, radii and motion from DESIGN.md stay)

## Context
The user, on hardware: the dark colours "are not looking good… not what global dark mode colours are". ADR-0006 copied the Stitch `DESIGN.md` palette 1:1: a near-black `#131315` canvas, cool-tinted containers and a dark navy accent (`#002367` fill with `#DBE1FF` labels, `#B4C5FF` links). The impeccable design guidance (github.com/pbakaus/impeccable, `reference/colorize.md`, `craft-floor.md`, `ios.md`) calls near-black-plus-one-accent an AI default. For tools people operate, it says: colour should encode action, selection and status; design dark-mode elevation explicitly; prefer the platform's semantic colours and one tint; and verify contrast numerically (text ≥ 4.5:1, controls ≥ 3:1).

macOS system colours, read with `NSAppearance.performAsCurrentDrawingAppearance` on macOS 27.0.1:
- **Dark:** `windowBackground #1E1E1E`, `underPageBackground #282828`, label/secondary/tertiary = white at 85 / 55 / 25 %, separator = white 10 %, `controlAccent #007AFF`, `selectedContentBackground #0059D1`.
- **Light:** window `#FFFFFF`, underPage `#F6F6F6`, label = black 85 %, secondary = black 50 %.

## Decision
Replace the colour tokens with neutral, macOS-matched swatches, keeping the same `Palette` roles so views don't change:
- **Dark:** canvas `#1E1E1E`; elevation steps `#262626` / `#2E2E2E` / `#383838`; hairlines `#363636`; text `#E3E3E3` / `#9C9C9C`.
- **Light:** canvas `#F5F5F7`, white cards, text `#1D1D1F` / `#636368`.
- **Accent:** the user's `NSColor.controlAccentColor`, read at launch and on every popover open. The fill colour is darkened, and the link/indicator colour lightened (dark) or darkened (light), only until WCAG AA 4.5:1 holds. A unit test asserts every pair for all eight macOS accent colours in both appearances.

Checkboxes use the accent fill, as in macOS. The notch HUD stays hardware black (ADR-0040).

## Alternatives considered

### Option A — Keep the Stitch palette (ADR-0006)
- **What:** Navy accent on near-black.
- **Pros:** Matches the mock-ups.
- **Cons:** Doesn't match the rest of the user's Mac; the navy fill with lavender text measured low contrast; it's the generic look the guidance flags.
- **Why not:** Rejected by the user.

### Option B — Live NSColor semantic colours via vibrancy/materials
- **What:** Draw with the actual system dynamic colours and NSVisualEffect materials.
- **Pros:** Pixel-identical to native, adapts to Increase Contrast.
- **Cons:** GPUI 0.3 can't consume dynamic NSColors or materials per element (report 01: no material choice); translucent overlays make contrast depend on what's behind the window.
- **Why not:** Not available in GPUI; explicit opaque values approximate it and stay testable.

### Option C — A tinted brand-neutral ramp (OKLCH, cobalt hue)
- **What:** Neutrals tinted slightly toward the brand hue.
- **Pros:** Distinctive.
- **Cons:** The guidance says to tint neutrals only when the brand hue creates real cohesion; the user asked for the system's look.
- **Why not:** Not what was asked.

## Consequences
- Good: looks like part of macOS; respects the user's accent; contrast guaranteed by test.
- Bad / tradeoffs: departs from the Stitch export's colours; Increase Contrast isn't followed yet.
- Risks: Apple adjusts system colours between releases; re-measure with `/tmp/syscolors.swift`-style dumps when they do.

## Revisit when
- GPUI exposes materials or dynamic system colours.
- Accessibility "Increase Contrast" support is requested.

## Sources
- https://github.com/pbakaus/impeccable (skill `reference/colorize.md`, `craft-floor.md`, `ios.md`)
- Measured NSColor values (this ADR's Context); `crates/kestrel-ui/src/theme.rs` contrast tests.
