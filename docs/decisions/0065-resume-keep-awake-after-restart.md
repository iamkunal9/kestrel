# 0065. Resume a manual Keep Awake session after Kestrel restarts

- **Status:** Accepted (quitting on purpose no longer resumes: 0066)
- **Date:** 2026-12-20

## Context
A keep-awake session lived only in memory (an IOPMAssertion held by the process). The user ran "Indefinite", restarted Kestrel and found it off. Restarts now also happen without the user asking: crash, launch at login, and the self-updater's relaunch (ADR-0064). The assertion itself cannot outlive the process; macOS releases it on exit.

## Decision
Save the running **manual** session (preset and wall-clock end, Unix seconds) as `modules.awake.active` in settings.json when it starts, clear it whenever it ends (Stop, timer, battery guard, module disabled), and restore it when the module activates at launch if `resume_after_restart` (default on, toggle in the Keep Awake pane) is set and the end time has not passed. A timed session keeps its original end time. App- and download-triggered sessions are not saved: the app trigger re-arms from its own setting, and a download watch is short-lived.

## Alternatives considered

### Option A — Never persist (previous behaviour)
- **Pros:** Quitting is an unambiguous "stop".
- **Cons:** Updates, crashes and login launches silently drop an indefinite session; the user reported it as a bug.
- **Why not:** Surprising; the user expects the setting to stick.

### Option B — "Start a session at launch" preference (Amphetamine style)
- **What:** Always start the default preset at launch, regardless of the last state.
- **Pros:** Predictable.
- **Cons:** Starts sessions the user had stopped; does not restore a timed session's remaining time.
- **Why not:** Restoring the actual last state matches what the user asked for.

### Option C — Skip restore after a Mac reboot
- **What:** Compare boot time with the save time and resume only within the same boot.
- **Pros:** A reboot would start fresh.
- **Cons:** Extra state; the user framed it as "each restart".
- **Why not:** Not recorded as a requirement; the toggle covers users who do not want it. Revisit if requested.

## Consequences
- Good: an indefinite or timed session survives quit, crash, update and login; no work while idle (one settings write per start/stop).
- Bad / tradeoffs: quitting Kestrel no longer ends a session for good; "Stop" does. A crash within the settings-save debounce after starting a session may lose it.
- Risks: an indefinite session resumes after a reboot too; the battery guard still applies.

## Revisit when
- Users ask for "resume only within the same boot" or "don't resume after quit".

## Sources
- `crates/kestrel-mod-awake/src/lib.rs` (`SavedSession`, `resume_saved`, test `saved_session_remaining`).
- Isolated-HOME run 2026-12-20: indefinite and 1-hour-left sessions resumed with the assertion held; an expired session was not resumed and its record was cleared.
