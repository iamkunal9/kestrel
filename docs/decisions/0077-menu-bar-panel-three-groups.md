# 0077. Menu-bar panel: Keep Awake group, a strip of quick actions, recent items

- **Status:** Accepted
- **Date:** 2026-12-23
- **Amends:** 0076 (menu-bar panel layout), 0025 (the panel no longer shows the primary-action button)

## Context
ADR-0076 gave each tool an equal row in the menu-bar panel, with recent items below. The user: "its like no separation b/w stuffs … keeping at least info for user which user needs most only those stuffs". A design review agreed: eight rows with the same height, icon column and weight read as one list, and buttons, states and filters all looked like the same grey pill.

How the panel is used: capture, dictation and clipboard history all have global shortcuts. Keep Awake has none, so the panel is its main control and the only place that shows its state. The panel is also the only quick way back to older dictations and screenshots.

## Decision
Three parts, top to bottom, set apart by fill and space, with no lines between them:
1. **Keep Awake group:** name, one status line, and one track: Off, 15m, 1h, the custom length, ∞. "Turn screen off when idle" shows only while a session runs.
2. **Quick actions:** four equal tiles: Area, Screen, Text, Dictate (it takes its colour and becomes Stop while listening).
3. **Recent:** up to four one-line rows. Filter icons appear only when there is more than one kind. ↵ marks the clip that Return pastes.

Groups use a white fill in both modes (8% dark, 42% light), covered by the contrast test. The footer keeps Settings and "Type to search". The panel's height always fits whole rows.

Modules now offer `card` (optional; only Keep Awake has one), `tiles`, and `panel_opened`.

Removed from the panel, and where it still is:
- Shortcut labels: Settings and the launcher.
- Clipboard "History" button: its shortcut, the launcher, search.
- Quit button: right-click on the menu-bar icon, ⌘Q, search.
- "Paste Latest" button: Return.
- ⌘1–⌘9 hints: the keys still work.

## Alternatives considered

### Option A — Control Center tiles
- **What:** Every tool is a tile.
- **Pros:** Familiar.
- **Cons:** Without glass per element the tiles are flat boxes; durations and status do not fit a tile.
- **Why not:** Brings back the boxed dashboard.

### Option B — Keep Awake and recents only
- **What:** Drop the quick actions.
- **Pros:** Least to read.
- **Cons:** No mouse route to capture or dictation, and dictation has no visible state.
- **Why not:** Too little for people who do not know the shortcuts yet.

### Option C — Keep equal rows and add dividers
- **What:** Separate the ADR-0076 rows with hairlines.
- **Pros:** Smallest change.
- **Cons:** Adds ink without adding hierarchy or removing anything.
- **Why not:** The problem was equal weight, not missing lines.

## Consequences
- Good: state, actions and history are each found at a glance; fewer words and controls.
- Bad / tradeoffs: Quit is no longer a visible button in the panel.
- Risks: people may miss the clipboard history window, which now has no button here.

## Revisit when
- A fifth quick action is wanted, or another tool needs its own group.

## Sources
- User feedback and design review, 2026-12-23.
