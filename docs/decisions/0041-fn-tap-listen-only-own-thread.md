# 0041. Hold-fn tap: listen-only on its own thread, Input Monitoring first, watchdog

- **Status:** Accepted
- **Date:** 2026-12-19
- **Amends:** 0016 (the hold-fn tap only; hotkeys, paste and the permissions module are unchanged)

## Context
ADR-0016 created the fn tap as an **active** tap (`kCGEventTapOptionDefault`) on the **main** run loop and rejected a listen-only tap (Option C) to avoid a second permission prompt. The systems review (`docs/reviews/2026-12-19-systems-review.md`, C2 and H1; code reading, not measured) found:
- An active tap makes every keystroke in the session wait for Kestrel's callback. The mask includes every `keyDown` (for fn+Esc and fn chords), and the callback ran on the UI thread, which blocks in several places: cpal device open on fn-down (177 ms to first buffer in PLAN, longer for Bluetooth), Keychain and Speech calls in render paths. A busy main thread therefore delays typing system-wide until macOS times the tap out.
- After a timeout the tap was re-enabled without resyncing, so an fn-up that happened while it was disabled was lost and the mic stayed open with no upper bound. Secure Event Input hides key events from taps in the same way.
- The callback always returned the event unchanged: it never needs to filter.

Permissions (research 02 §2, Apple `CGEvent.h`): a listen-only tap needs **Input Monitoring** (`CGPreflightListenEventAccess` / `CGRequestListenEventAccess`, deep link `Privacy_ListenEvent`); an active tap needs **Accessibility**. Whether Accessibility alone also admits a listen-only tap on macOS 27 was **not measured**: the only binary available here is terminal-launched with neither grant (`ax=0 listen=0`), and creating a listen-only tap without the grant can raise the system prompt. Kestrel needs Accessibility anyway to paste with ⌘V.

## Decision
Run the fn tap on a dedicated thread (`kestrel-fn-tap`) with its own `CFRunLoop`; the callback only updates a small state machine and `try_send`s. Create it **listen-only when Input Monitoring is granted**; if only Accessibility is granted, fall back to an active tap that passes every event through (safe now that it no longer depends on the UI thread). Add `Permission::InputMonitoring` to the platform permissions module and list it in the voice module's permissions, so onboarding and Settings offer it. On tap re-enable, read `CGEventSourceFlagsState(kCGEventSourceStateCombinedSessionState)` and emit a synthetic fn-up if fn is no longer held. A watchdog ends every dictation whose end event never came: for hold-fn it polls the fn state every 1 s while listening (trusted only after fn was seen held once), and every trigger stops at 5 minutes. The microphone is opened and closed on GPUI's background executor and installed into the listening state when ready; a cancel or stop before then releases it.

## Alternatives considered

### Option A — Keep the active tap, move it to a dedicated thread only
- **What:** ADR-0016's tap, unchanged options, on its own run loop.
- **Pros:** No new permission row; one code path.
- **Cons:** Still sits in the event path of every keystroke; any stall in our process (paging, priority inversion) is felt by the user's typing.
- **Why not:** Kept only as the fallback when Input Monitoring is missing, so existing Accessibility-only installs keep working without a new prompt.

### Option B — Listen-only tap, Input Monitoring required, no fallback
- **What:** Refuse to run hold-fn without Input Monitoring.
- **Pros:** Never in the event path.
- **Cons:** Users who granted only Accessibility (everyone so far) silently lose hold-fn until they find a second permission.
- **Why not:** A regression for no safety gain once the active tap is off the main thread.

### Option C — `NSEvent addGlobalMonitorForEventsMatchingMask:` for flagsChanged
- **What:** AppKit global monitor (research 02 §2).
- **Pros:** Cannot affect delivery.
- **Cons:** Delivered on the main thread (the problem this ADR removes); gated on Accessibility; no timeout notification to resync from.
- **Why not:** Main-thread delivery.

### Option D — Bound the session only by `MAX_SAMPLES`
- **What:** Previous behaviour: stop appending after 5 minutes but keep the stream.
- **Why not:** The mic indicator and the global Esc grab stayed on indefinitely after a missed fn-up.

## Consequences
- Good: the UI thread can no longer delay typing; a missed fn-up ends within ~1 s (or 5 min worst case for other triggers); fn-down no longer blocks the UI for the device open.
- Bad / tradeoffs: one more permission row ("Input Monitoring") in onboarding and Settings; one more thread (~512 KB reserved stack, idle in `mach_msg`). The `keyDown` mask still wakes the tap thread on every keystroke (as before), now off the UI thread.
- Risks: if `CGEventSourceFlagsState` does not report the fn bit on some keyboard, the poll never fires (by design) and only the 5-minute stop applies. A synthetic up on resync could end a dictation early if the session flags lag the hardware. Not exercised on hardware yet (needs the signed bundle with the grants).

## Revisit when
- Measured on the signed bundle: whether Accessibility alone admits a listen-only tap (then drop the active fallback and possibly the extra permission row).
- macOS 27.3 renames Accessibility (ADR-0016 risk).
- We add fn chords that need suppression (would require an active tap again).

## Sources
- `docs/reviews/2026-12-19-systems-review.md` C2, H1, M12 (systems review, 2026-12-19).
- `docs/research/02-system-integration.md` §2 (tap options and permissions), §7 (permission APIs and deep links).
- Apple `CGEvent.h`: `kCGEventTapOptionListenOnly`, `CGPreflightListenEventAccess`, `CGEventSourceFlagsState`.
