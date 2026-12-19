# 0053. Notch HUD: band drops below the notch; balanced wings

- **Status:** Accepted
- **Date:** 2026-12-20
- **Amends:** 0040

## Context
User feedback on the ADR-0040 HUD (2026-12-20):
- The HUD sat exactly at notch height, which "looks a bit odd"; they asked that it extend "a bit extra out of the notch".
- The left and right sides should look equal. The 14 pt mark on the left read lighter than the 23 pt group of 5 bars on the right, so the grow animation looked lopsided.

## Decision
- **Band height:** the black band is the notch height plus `round(0.22·h)`, i.e. +7 pt on a 32 pt notch and +8 pt on a 38 pt notch. The bottom radius is `0.36·band`.
- **Balanced content:** the mark and the bar group are the same square size, `round(0.5·h)` (16 pt on a 32 pt notch). The bars become 4, sized to fill exactly that width. Both sit centred in identical wings of 1.25·h, so the growth reads symmetric.
- **Unchanged:** the island and no-notch capsule variants.

## Alternatives considered

### Option A — Shrink the bars to match the 14 pt mark
- **What:** Keep the mark size and make the bars smaller.
- **Pros:** Smaller footprint.
- **Cons:** Thin bars are hard to read as a level meter at a glance.
- **Why not:** Enlarging the mark to 16 pt balances it with no loss.

### Option B — Keep exact notch height
- **What:** ADR-0040 as is.
- **Pros:** Strictly "hardware" look.
- **Cons:** The user found it odd; the content had no breathing room.
- **Why not:** Rejected by the user.

## Consequences
- Good: reads as the notch growing into an island; symmetric.
- Bad / tradeoffs: the band covers ~7–8 pt more of the menu-bar area while dictating.
- Risks: on very small notches (scaled resolutions) the 4 bars get thin; there is a 2 pt minimum width.

## Revisit when
- The user asks for a different drop or wing size after living with it.

## Sources
- User feedback 2026-12-20; `crates/kestrel-mod-voice/src/hud.rs` tests.
