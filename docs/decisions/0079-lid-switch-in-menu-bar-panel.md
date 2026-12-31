# 0079. The closed-lid switch is also in the menu-bar panel

- **Status:** Accepted
- **Date:** 2026-12-31
- **Amends:** 0077 (Keep Awake group), 0066 (where the toggle lives)

## Context
Closed-lid mode (ADR-0066) could only be changed in Settings, and nothing in the panel
showed it was on. A user who closes the lid to leave wants the Mac to sleep; one who leaves
agents running does not. Forgetting it means a warm Mac in a bag and an empty battery.

## Decision
While a session runs, the Keep Awake group shows "Stay awake with lid closed" with a switch
under "Screen when away". It acts on the running session at once and keeps its end time.
It appears only after the one-time admin setup, which stays in Settings.

## Alternatives considered

### Option A — Only Stop and Start
- **What:** No change; ending the session already lets the Mac sleep with the lid closed.
- **Pros:** Nothing to add.
- **Cons:** The panel never shows that the mode is on.
- **Why not:** The risk is forgetting, and a visible switch is the reminder.

### Option B — Detect whether agents are working
- **What:** Turn the mode off when no agent is busy.
- **Pros:** Automatic.
- **Cons:** An agent app can be open but idle, or quiet while it waits.
- **Why not:** A wrong guess puts the Mac to sleep in the middle of a job.

## Consequences
- Good: one click from the menu bar; the state is visible.
- Bad / tradeoffs: the panel is one line taller for people who set the mode up; one
  `sudo -n -l` check at launch.

## Revisit when
- Agents offer a reliable "busy" signal.

## Sources
- `crates/kestrel-mod-awake/src/lid.rs` (`in_panel`), `view.rs` (`card_view`).
