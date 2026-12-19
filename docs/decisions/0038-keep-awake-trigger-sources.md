# 0038. Keep Awake triggers: crossing-only battery guard, NSWorkspace + armed-only process scan, stat-poll download watch

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
ADR-0017 (Proposed) set the Keep Awake mechanisms: IOPMAssertion FFI, `IOPSNotificationCreateRunLoopSource` for battery, NSWorkspace notifications for apps, kqueue `EVFILT_PROC` for CLI exits and kqueue `EVFILT_VNODE` plus a stall timer for downloads. Implementing them raised details ADR-0017 did not settle: when a session started below the battery threshold should end; how CLI names are configured without a text field; and whether per-file kqueue is worth it for a 30 s stability rule. The budget rule is zero work while all triggers are off (ADR-0003, PLAN budgets).

Measured (this machine, release bundle): with the app trigger armed on `com.apple.finder` a session started at launch and `pmset -g assertions` listed `PreventUserIdleSystemSleep` and `PreventUserIdleDisplaySleep` named "Kestrel Keep Awake"; `IOPSCopyPowerSourcesInfo` reported 24–25 % on AC; the battery run-loop source armed with the session and was removed with it.

## Decision
- **Battery guard** (default on, 15 %, 5–50 % in 5 % steps): armed only while a session runs, via `IOPSNotificationCreateRunLoopSource` on the main run loop. It ends the session when on battery and the charge *crosses* below the threshold; a session started while already below waits until the charge recovers or AC is connected (`BatteryGuard`, unit-tested).
- **While a watched app is running** (persistent trigger, default off): entries with a dot are bundle ids (picked with "Add App…" via `NSOpenPanel`), entries without a dot are CLI process names (`cargo`), editable in `settings.json`. GUI apps use NSWorkspace didLaunch/didTerminate block observers (no polling). CLI names use one `proc_listallpids` + `proc_name` scan every 10 s, only while the trigger is armed *and* a CLI name is configured. The trigger never replaces a session the user started by hand, and only ends sessions it started.
- **While a file is downloading** (one-shot session like Amphetamine's): pick a file or folder; `stat` its size (folders: bounded walk, depth 3, ≤ 5000 entries) every 5 s while that session runs; end after 30 s without change or when the file disappears (browsers rename temp files on completion).
- **Custom duration**: 30 m / 2 h / 4 h / 8 h or "until HH:MM" (15-minute stepper), stored as a human string (`"2h"`, `"until 18:00"`) parsed by `Preset::parse`; invalid hand edits fall back to 2 h.
- While a session is active the menu-bar icon is tinted with `controlAccentColor` (`contentTintColor`, one message send).

## Alternatives considered

### Option A — kqueue `EVFILT_VNODE` for downloads (ADR-0017)
- **Pros:** No timer while the file grows.
- **Cons:** Needs a per-file fd, parent-dir watch for renames, Safari `.download` bundle special-casing, plus a stall timer anyway; ~80 LOC vs ~40.
- **Why not:** A 5 s stat only runs during a download session the user started and costs microseconds; revisit if it shows up in wakeup measurements.

### Option B — kqueue `EVFILT_PROC NOTE_EXIT` for CLI exits
- **Pros:** Exact exit time without polling.
- **Cons:** Still needs the scan to discover new pids; two code paths.
- **Why not:** The 10 s scan already runs while armed; exit detection within 10 s is fine for keep-awake.

### Option C — End immediately when starting below the threshold
- **Pros:** Strict.
- **Cons:** A user who explicitly starts a session at 10 % sees it die instantly.
- **Why not:** Crossing semantics match the label "drops below".

## Consequences
- Good: zero observers/timers while every trigger is off; all trigger logic is pure and unit-tested (`triggers.rs`).
- Bad / tradeoffs: CLI names are only editable in `settings.json` (no text input component yet); download end can lag up to 35 s.
- Risks: `proc_name` truncates to 32 bytes (long CLI names won't match); NSWorkspace sees only LaunchServices apps.

## Revisit when
- A text-input component lands (edit CLI names in the pane).
- Wakeup measurements show the download or CLI poll above budget.

## Sources
- `docs/research/02-system-integration.md` §5; ADR-0017.
- SDK headers `IOPowerSources.h`, `IOPSKeys.h`; `libproc.h`.
