# 0070. Security hardening: no redirects for cloud dictation; closed-lid lease names one process

- **Status:** Accepted
- **Date:** 2026-12-21

## Context
A security review of the shipped app (2026-12-21) raised two Medium findings:

1. **Cloud dictation followed HTTP redirects.** `http_send` used a session without a
   delegate, so NSURLSession followed 3xx responses. A test against two local servers
   showed macOS drops the `Authorization` header on a cross-origin redirect, but a 307
   re-sends the POST body: the recorded audio would go to whatever host the provider (or
   a compromised proxy or CDN in front of it) named. ADR-0059 promises the key and audio
   go only to the configured origin.
2. **The closed-lid lease identified its owner by pid alone** (ADR-0066). If Kestrel and
   its watchdog both died during a hold and the Mac rebooted, the old pid could belong
   to an unrelated process; `kill(pid, 0)` then reported "alive", so launch cleanup never
   reset `disablesleep` and the Mac could stay unable to sleep on lid close.

## Decision
1. `HttpRequest` gets `follow_redirects`. When false, the session has a delegate that
   answers `willPerformHTTPRedirection` with nil, so the 3xx is returned as the response
   and nothing is sent to the new location. Cloud dictation sets it to false; the update
   check, update and model downloads (GitHub and Hugging Face redirect to CDNs) set it to
   true. The streaming delegate honours the same flag.
2. The lease holds `"<pid> <start time µs>"` (`proc_pidinfo(PROC_PIDTBSDINFO)`).
   `lid::lease_owner` treats it as held only if a process with that pid **and** start time
   is running; old pid-only leases, garbage and reused pids count as stale, so launch
   cleanup resets sleep. The watchdog shell reads only the pid field.

## Alternatives considered

### Option A — Allow same-origin redirects for cloud requests
- **Why not:** No known provider redirects its transcription endpoint; refusing all is
  simpler and the 3xx surfaces as a normal error.

### Option B — Check the lease pid's executable path instead of its start time
- **Why not:** Path checks still accept another Kestrel instance with a reused pid; the
  start time names exactly one process and costs one syscall.

## Consequences
- Good: Audio and keys reach only the configured origin. A crash plus reboot can no
  longer leave lid sleep disabled.
- Bad / tradeoffs: A provider that does redirect now fails with its 3xx status (shown
  to the user); they must enter the final URL.
- Risks: None known; a lease written by an older build is treated as stale once, which
  resets `disablesleep` to 0 (the safe direction).

## Revisit when
- A supported provider needs redirects.

## Sources
- Security review 2026-12-21 (findings: cloud redirect, lease pid reuse).
- `redirects_are_refused_unless_allowed` and `lease_names_one_process` tests.
