# 0017. Keep Awake via IOPMAssertion FFI, IOPS battery events, NSWorkspace app triggers; no closed-lid mode in v1

- **Status:** Accepted (trigger details refined by 0038; closed-lid deferral superseded by 0066)
- **Date:** 2026-12-19

## Context
The Keep Awake module (replacing Amphetamine) needs: keep display/system awake, timed sessions, "allow display sleep", "end when battery below 15%", "while app is running", "while file is downloading", and the design shows "allow system sleep when display is closed".

Measured (report 02): `IOPMAssertionCreateWithName("PreventUserIdleDisplaySleep")` returned `rc=0` and appeared in `pmset -g assertions`; `IOPSCopyPowerSourcesInfo` returned capacity 35; no permission needed ("No special privileges are necessary"). Amphetamine 5.3.2 holds exactly `PreventUserIdleSystemSleep` + `PreventUserIdleDisplaySleep`. `keepawake` 0.6.1 added only +512 B but brings `derive_builder`, `thiserror`, `cfg-if`, `objc2-io-kit` and has no battery, notifications or user-activity support. The `IOPMLib.h` header says `PreventUserIdleSystemSleep` still lets the system sleep on lid close, and `kIOPMAssertionTypePreventSystemSleep` is "Deprecated in 10.9. This assertion is not supported". Keeping a laptop awake with the lid closed and no external display requires `pmset -a disablesleep 1` (root); Amphetamine installs a sudoers rule for it, and its issue #19 shows `disablesleep` being reset after ~70 s; if left at 1 after a crash, the Mac never sleeps. GPUI already enables `NSWorkspace` and `NSRunningApplication` features.

## Decision
Implement Keep Awake with raw IOKit FFI (~40 LOC): `PreventUserIdleDisplaySleep` normally, `PreventUserIdleSystemSleep` only when "Allow display sleep" is on, released on drop. Track battery/AC with `IOPSNotificationCreateRunLoopSource` + `IOPSCopyPowerSourcesInfo` (event-driven, ~60 LOC); implement "while app is running" with `NSWorkspace` didLaunch/didTerminate notifications for GUI apps and kqueue `EVFILT_PROC NOTE_EXIT` for known CLI pids, and "while file is downloading" with kqueue `EVFILT_VNODE` plus a stall timer. Ship v1 without closed-lid mode: show the closed-display checkbox checked and disabled with a note that it needs an external display or an optional helper.

## Alternatives considered

### Option A — `keepawake` 0.6.1 (released 2026-08-20)
- **What:** Cross-platform keep-awake crate.
- **Pros:** IOKit / `PowerSetRequest` / logind+D-Bus; +512 B measured.
- **Cons:** Brings `derive_builder` (proc-macro), `thiserror`, `cfg-if`, `objc2-io-kit`; only display/idle/sleep flags — no battery, notifications or user activity.
- **Why not:** 40 LOC of FFI is simpler and does more. Reasonable later for Linux to avoid D-Bus code.

### Option B — Spawn `caffeinate -d -i [-w pid]`
- **What:** Shell out to the system tool.
- **Pros:** Zero code; `-w` waits for a pid.
- **Cons:** Extra process; orphaned caffeinate keeps the Mac awake after a crash; no battery events; flags can't change live.
- **Why not:** Worse crash safety than in-process assertions, which the kernel releases when we die.

### Option C — Closed-lid mode via `pmset -a disablesleep` (sudoers rule or `SMAppService.daemon`)
- **What:** Amphetamine's Closed-Display Mode.
- **Pros:** Only way to stay awake with the lid shut and no external display.
- **Cons:** Needs root; fragile (reset after ~70 s in Amphetamine #19); a crash leaving it at 1 means the Mac never sleeps (heat in a bag).
- **Why not:** Deferred to v2 with a crash-safe watchdog that resets `disablesleep 0` (open question in README).

### Option D — Poll for CLI processes continuously
- **What:** Scan the process list on a timer always.
- **Pros:** Detects any process.
- **Cons:** Polling; no public event source exists (Endpoint Security needs a restricted entitlement).
- **Why not:** Only poll (`proc_listallpids` + `proc_name`, ~25 LOC, every 10–15 s with large leeway) while a CLI trigger is armed and no matching pid is alive; document it in the UI.

## Consequences
- Good: 0 crates; no permissions; assertions auto-release on process death.
- Bad / tradeoffs: no closed-lid mode in v1; one tolerated poll for CLI triggers.
- Risks: `PreventSystemSleep` deprecation is inconsistent (header vs `caffeinate -s`) — don't rely on it. Whether `PreventUserIdleDisplaySleep` blocks the screensaver timer is unverified. Consider `IOPMAssertionCreateWithProperties` with `kIOPMAssertionTimeoutKey` for crash-safe timed sessions.

## Revisit when
- Apple ships a public lid-close API.
- We decide to ship a privileged helper (copy Amphetamine's watchdog lessons).

## Sources
- `docs/research/02-system-integration.md` §5 (and §0, §6).
- SDK headers `IOPMLib.h`, `IOPowerSources.h` (macOS 27.0 SDK).
- https://github.com/x74353/Amphetamine/issues/19 ; https://keepmacawake.com/blog/amphetamine-alternative-lid-closed
