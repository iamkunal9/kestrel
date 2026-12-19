# 0007. Product name: Kestrel (working name)

- **Status:** Accepted (2026-12-19: user asked to proceed with the recommended defaults)
- **Date:** 2026-12-19

## Context
The Stitch brand-concepts screen (`design/stitch/html/BrandNameLogoConcepts.html`) offers Kestrel, Latch, Pinion and Spool and marks **Kestrel** as "Top Pick"; newer screens (Voice HUD, Annotator, Clipboard quick-paste, popover) use Kestrel, while `DESIGN.md` and the settings screens still say "QuipBar". The bundle id, Application Support folder and menu-bar template icon depend on the name.

## Decision
Use **Kestrel** as the working product name (bundle id placeholder `dev.kestrel.app`, data dir `~/Library/Application Support/Kestrel/`). Final confirmation is pending from the user. Crate names use a neutral `kestrel-*` prefix so a rename is a find-and-replace.

## Alternatives considered

### Option A — QuipBar
- **What:** Name used in `DESIGN.md` and settings screens.
- **Pros:** Descriptive (bar + quick).
- **Cons:** Older label; brand concepts screen did not pick it.
- **Why not:** Not recorded. Awaiting the user's choice.

### Option B — Latch / Pinion / Spool
- **What:** Other concepts from the brand screen.
- **Pros/Cons:** See concept screen descriptions.
- **Why not:** Not marked as the top pick.

## Consequences
- Good: unblocks bundle id, paths and icon.
- Risks: renaming after users have data requires migrating the Application Support folder.

## Revisit when
- The user confirms or picks another name (before first public release).

## Sources
- `design/stitch/html/BrandNameLogoConcepts.html`, `design/stitch/DESIGN.md`.
