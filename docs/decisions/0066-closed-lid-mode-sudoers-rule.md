# 0066. Closed-lid mode through a one-time sudoers rule with a crash watchdog; user Quit ends a saved session

- **Status:** Accepted
- **Date:** 2026-12-20
- **Supersedes:** 0017 (closed-lid deferral only; the rest of 0017 stands)

## Context
ADR-0017 shipped Keep Awake without closed-lid mode: keeping a MacBook awake with the lid shut, on battery and without an external display, needs `pmset -a disablesleep 1`, which only root can set; a crash that leaves it at 1 means the Mac never sleeps (heat in a bag). The user asked for it and chose the one-time sudo rule over an `SMAppService` daemon. In the same request the user asked that quitting Kestrel on purpose not restore a session (ADR-0065 restored it after any restart).

## Decision
**Closed-lid mode.** A "Stay awake with the lid closed" toggle in the Keep Awake pane (`closed_lid`, default off). Turning it on the first time shows the standard macOS admin dialog (`osascript … with administrator privileges`). As root, the script writes `<user> ALL=(root) NOPASSWD: /usr/bin/pmset -a disablesleep 1, /usr/bin/pmset -a disablesleep 0` into a root-owned temp file in `/etc/sudoers.d`, checks it with `visudo -c`, and moves it to `/etc/sudoers.d/kestrel`. No user-writable file is installed, and the user name is restricted to `[A-Za-z0-9._-]`. While a session runs with the mode on:
- Kestrel runs `sudo -n pmset -a disablesleep 1`, writes its pid to `~/Library/Application Support/Kestrel/lid-lease` and starts a detached watchdog shell. When Kestrel's pid exits, the watchdog resets `disablesleep 0` unless the lease names another live Kestrel (an update relaunch or a resumed session).
- Kestrel re-checks every 60 s and sets it again if something reset it.
- Ending the session resets it to 0 at once.
- At launch, a lease left by a dead pid resets it to 0.

A "Remove" button deletes the rule and resets it, with one admin prompt.

**Quit.** Quit from the menu, ⌘Q, the popover's power button or the Quit command goes through `shell::quit_by_user`, which calls a new `Module::quit_requested` hook. Keep Awake ends its session there, so nothing is restored. Crashes, update relaunches and logouts quit without the hook and still resume (ADR-0065).

## Alternatives considered

### Option A — `SMAppService.daemon` privileged helper
- **What:** A launchd daemon in the bundle, approved once in Login Items, called over XPC.
- **Pros:** Apple's sanctioned route; the daemon can watch the client connection and reset at once on a crash.
- **Cons:** A second binary, XPC code and launchd plist; approval UX in System Settings; unclear with a self-signed certificate (no Team ID).
- **Why not:** Much more code for the same effect; the user chose the sudoers rule. Revisit with a Developer ID.

### Option B — No closed-lid mode (ADR-0017)
- **Why not:** The user asked for it. On AC power with an external display, macOS already stays awake.

### Option C — `PreventSystemSleep` assertion
- **Why not:** Deprecated and documented as unsupported (ADR-0017); unreliable.

### Option D — Treat every quit as "stop"
- **Why not:** Update relaunches and logouts would drop sessions (the reason for ADR-0065).

## Consequences
- Good: the same mode Amphetamine offers. Sleep comes back on session end, crash (watchdog), and at next launch (lease). The rule allows only two exact commands. No new crates.
- Bad / tradeoffs: a system file outside the app (`/etc/sudoers.d/kestrel`) that uninstall must remove; one 60 s re-check while the mode is active (no event source for `disablesleep`); a `kill -9` of both Kestrel and the watchdog (e.g. a forced logout) can leave it at 1 until Kestrel next launches.
- Risks: other software (and Amphetamine, if also installed) can change `disablesleep` too; Kestrel only resets a value it set (lease). A laptop kept awake in a closed bag can get hot: the battery guard still ends sessions on battery.

## Revisit when
- A Developer ID exists (consider Option A).
- Apple ships a public lid-close API.

## Sources
- `crates/kestrel-platform/src/macos/lid.rs` (tests: user-name filter, exact rule text, `visudo -c` accepts the rule, `pmset -g` parsing), `crates/kestrel-mod-awake/src/lid.rs`.
- ADR-0017 context (Amphetamine's sudoers approach, issue #19 resets).
- `man pmset`, `man sudoers`.
