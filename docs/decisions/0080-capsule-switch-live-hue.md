# 0080. Capsule switch, amber when it keeps the Mac awake with the lid closed

- **Status:** Accepted
- **Date:** 2026-12-31
- **Amends:** 0076 (hues in panels), 0079 (look of the switch)

## Context
The user found the switch in the menu-bar panel old-fashioned. It was 30×18 pt with a round
knob; off, a grey knob on a grey track looked disabled; on, it was a white pill like the
selected segments above it, so a state that can drain a Mac in a bag did not stand out.

## Decision
- One shape for every switch: 36×20 pt track, 20×14 pt capsule knob, 3 pt inset (a larger one hid the
  white track in dark mode).
- Off: a white knob on a grey track in light and dark (new `switch_off` ink: 24 % dark,
  42 % light), at least 3:1, unit-tested. On in Settings: the theme's strongest mark, as before.
- In the panel, the closed-lid switch is amber (Keep Awake's hue) while on, and its label
  goes from secondary to primary text.
- The knob slides with a GPUI spring, critically damped. A spring starts at rest, so nothing
  moves when a window opens and nothing runs while idle. Reduce Motion is read from macOS and
  passed to GPUI, which does not read it itself.

## Alternatives considered

### Option A — Two segments, "Lid closed: Sleep / Awake"
- **What:** The control used by the row above.
- **Pros:** Both outcomes are spelled out.
- **Cons:** A third bright pill in one group; the safe and the risky state look equally strong.
- **Why not:** A switch is quiet when off and loud when on.

### Option B — An icon button
- **What:** A laptop glyph that lights up.
- **Pros:** Smallest.
- **Cons:** No known glyph means "awake with the lid closed".
- **Why not:** Too unclear for a battery risk.

### Option C — A fourth choice in "Screen when away"
- **What:** Merge both rows.
- **Pros:** One row fewer.
- **Cons:** Screen and lid behaviour are independent.
- **Why not:** It would hide valid combinations.

## Consequences
- Good: the risky state is visible at a glance; one switch everywhere.
- Bad / tradeoffs: a second place where a panel uses colour.

## Revisit when
- GPUI offers native controls or per-element glass.

## Sources
- `crates/kestrel-ui/src/components.rs` (`switch`, `switch_live`), `theme.rs` (`chrome`, `motion`).
- `gpui` 0.3.0 `src/spring.rs`, `src/elements/animation.rs`.
