# 0047. Neutral graphite by default; system accent colour is opt-in

- **Status:** Accepted
- **Date:** 2026-12-19
- **Amends:** 0046

## Context
After ADR-0046 tinted selection, buttons, links and checkboxes with the macOS accent colour (blue by default), the user said: "i didnt like that blue stuff in the app cant we have something subtle". Impeccable's guidance for tools people operate says colour should do jobs (state, selection) and that rarity gives an accent its force; it allows neutral grey when that serves the product.

## Decision
The default palette is monochrome graphite:
- Selection pills and primary buttons are a soft lighter grey (`#454545` dark / `#48484A` light) with near-white labels.
- Links and live indicators use primary text.
- The strongest mark (checked boxes, caret) is near-white in dark and near-black in light.
- Focus rings and selected option cards use a grey outline and a raised fill instead of a coloured border.

A General → Appearance switch, "Use system accent colour" (default off), brings back ADR-0046's accent tinting. All contrast pairs are unit-tested for graphite and for eight accent colours.

## Alternatives considered

### Option A — Keep the system accent (ADR-0046)
- **What:** Blue (or the user's accent) on interactive elements.
- **Pros:** Native-looking; strong affordances.
- **Cons:** The user finds it loud.
- **Why not:** Rejected by the user.

### Option B — A muted brand tint (desaturated cobalt)
- **What:** A low-chroma blue-grey accent.
- **Pros:** Some identity.
- **Cons:** Still "blue stuff".
- **Why not:** The user asked for subtle; graphite plus an opt-in gives both.

## Consequences
- Good: calm UI that sits quietly beside any wallpaper or app; the user can opt back into colour.
- Bad / tradeoffs: primary actions are less emphatic; hierarchy relies on lightness and weight.
- Risks: none beyond discoverability of the switch.

## Revisit when
- Users miss where the primary action is (usability feedback).

## Sources
- User feedback, 2026-12-19; https://github.com/pbakaus/impeccable (`reference/colorize.md`, `quieter.md`).
