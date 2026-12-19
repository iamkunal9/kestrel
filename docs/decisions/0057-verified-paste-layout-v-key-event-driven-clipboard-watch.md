# 0057. Verified synthetic paste, layout-aware ⌘V key code, event-driven clipboard checks

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
The pre-release reviews (review D 5, 28; review A H2, H4; review C H2) found:
- Clipboard paste and `shell::paste_text` (dictation) activated the previous app, waited 90 ms and posted ⌘V to whatever app was frontmost, ignoring activation failure. Quitting the target, a focus change or a new copy during the delay sent private data to the wrong app or pasted something else.
- ⌘V used the fixed key code 9 (`kVK_ANSI_V`); on Dvorak that key types ".", so Kestrel sent ⌘. (cancel).
- An image copied with an HTML or RTF sibling (browsers' "Copy Image" writes `<img …>` beside the PNG) was never recorded: the text branch won and produced no text.
- The watcher polled at 250 ms whenever the popover or quick paste existed (4.5 wakeups/s measured), at 500 ms while the user was active, and called `CGSessionCopyCurrentDictionary` (a WindowServer round trip) every 1.5 s when input was idle to detect the lock screen. A copy made while history was loading was consumed and lost.

## Decision
- **One paste routine:** `shell::paste_written(written, target, cx)` activates the target, waits 90 ms and up to 600 ms more for it to become frontmost, and right before posting checks that the frontmost PID is the target's and the pasteboard change count is still the one our write returned. Otherwise it posts nothing and the content stays copied; the clipboard module shows "Copied · press ⌘V to paste". No known target also means no keystroke. Clipboard paste and `paste_text` both use it; `paste_text` still restores only when the change count is unchanged.
- **Key code:** `post_paste` looks up the key that types "v" in the current layout (`TISCopyCurrentKeyboardLayoutInputSource` + `UCKeyTranslate`, first with the ⌘ modifier so "Dvorak – QWERTY ⌘" resolves correctly, then without), falling back to `kVK_ANSI_V`. Computed per paste on the main thread (128 lookups, microseconds), so no cache or layout-change observer. Carbon is already linked for hotkeys (ADR-0016); no new framework.
- **Images with a rich sibling:** when the converted text is empty, the image branch runs.
- **Watcher:** 250 ms only for 3 s after a copy, 1 s while the user is active, 3 s after a minute without input. One immediate check when another app becomes frontmost (`NSWorkspaceDidActivateApplicationNotification`), when the popover or quick paste opens, and on unlock. Lock state comes from `com.apple.screenIsLocked` / `screenIsUnlocked` and `NSWorkspaceSessionDidResignActive` / `DidBecomeActive` (a `CGSessionCopyCurrentDictionary` probe only at start and on those event-driven checks while locked); on lock a last check runs, then no pasteboard reads until unlock. While storage is loading the change count is left unread and checked once loading finishes.

## Alternatives considered

### Option A — Keep the fixed 90 ms delay and only check the change count
- **What:** Guard the clipboard but not focus.
- **Pros:** Smaller change.
- **Cons:** Still pastes into whichever app took focus.
- **Why not:** The focus check is the part that prevents leaking into the wrong app.

### Option B — Cache the V key code and refresh on `kTISNotifySelectedKeyboardInputSourceChanged`
- **What:** As suggested in review.
- **Pros:** No lookup per paste.
- **Cons:** One more observer and global state for a lookup that costs microseconds and runs only on paste.
- **Why not:** Not worth the moving parts.

### Option C — Keep a fast poll while Kestrel windows are open
- **What:** The ADR-0043 hot interval.
- **Pros:** Lowest latency in quick paste.
- **Cons:** While Kestrel is frontmost no other app is copying; the poll is wasted wakeups.
- **Why not:** A check on open plus app-activation checks give the same freshness.

## Consequences
- Good: no ⌘V into the wrong app or of the wrong content; paste works on non-QWERTY layouts; Chrome "Copy Image" is recorded; idle wakeups drop (about 1/s active, 0.33/s idle, none while locked) with no WindowServer IPC in the loop.
- Bad / tradeoffs: a paste whose target takes over ~700 ms to come forward is left on the clipboard instead of pasted. Two copies within 1 s in the same app without switching apps record only the second (unless within 3 s of an earlier copy).
- Risks: if an unlock notification is missed, the watcher stays stopped until the next event-driven check (app activation, wake, popover or quick-paste open) re-probes the lock state once.

## Revisit when
- Users report missed pastes on slow-activating apps (raise the timeout).
- Users report missed rapid copies (shorten the active interval).

## Sources
- Pre-release reviews of `68fa753`: review D 5, 28; review A H2, H4; review C H2.
- ADR-0016, ADR-0018, ADR-0043.
- Apple: Text Input Sources Services, `UCKeyTranslate` (CarbonCore UnicodeUtilities.h).
