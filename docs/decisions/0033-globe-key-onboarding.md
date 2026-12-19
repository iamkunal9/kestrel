# 0033. Globe (fn) key onboarding: one-click "Do Nothing" with an on-disk backup

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
A short press of the Globe key runs the system action stored in `com.apple.HIToolbox AppleFnUsageType`: 0 Do Nothing, 1 Change Input Source, 2 Emoji & Symbols, 3 Start Dictation. An absent key means Emoji & Symbols. Several projects report that an event tap cannot suppress that action (ADR-0016, research 02 §2), so taps open the emoji picker while hold-fn dictation is in use. HIToolbox caches the value, so a plain preference write applies only after logout. The private `TISUpdateFnUsageType(int32)` applies it live; inputalk PR #10 calls it this way. The README lists this UX as an open question. The user delegated the choice.

## Decision
The Voice settings pane shows the current Globe action and offers a one-click **"Set Globe key to Do Nothing"** button. Nothing changes without that click. Before the first change, the original value is written to `data_dir()/globe-key-backup.txt` (a number, or `unset`). A **"Restore <original>"** button writes the original back and deletes the backup. The backup is written only once and never overwritten, so a crash or second click cannot replace the user's original with our own 0.

The write uses `CFPreferencesSetAppValue` + `CFPreferencesAppSynchronize`. The live apply resolves `TISUpdateFnUsageType` with `dlsym` from HIToolbox; if the symbol is missing, the pane says the change takes effect after logging out. Kestrel also ignores fn presses shorter than 250 ms itself, so a tap never starts a dictation.

## Alternatives considered

### Option A — Change the setting automatically when "Hold fn" is enabled
- **Pros:** Zero setup.
- **Cons:** Silently changes a system-wide setting the user may rely on.
- **Why not:** System settings change only with explicit consent.

### Option B — Only deep-link to Keyboard settings
- **Pros:** No private API; no backup needed.
- **Cons:** Several clicks, and users must know which menu to change.
- **Why not:** Worse onboarding. A deep link is still the fallback when the write fails.

### Option C — Remember the original in settings.json
- **Pros:** One file.
- **Cons:** settings.json is rewritten often. Keeping the backup separate makes the "written once" rule easy to keep and inspect.
- **Why not:** A separate tiny file is simpler and harder to corrupt.

## Consequences
- Good: one click fixes the emoji-picker problem; fully reversible.
- Bad / tradeoffs: it uses private API (`TISUpdateFnUsageType`), so it is not App Store safe; the call is optional, via `dlsym`.
- Risks: Apple could change the preference key or semantics. Uninstalling Kestrel does not restore the value automatically. Tests use a scratch preference domain and never touch the user's HIToolbox domain.

## Revisit when
- Apple adds a public API for the Globe key's action, or removes `TISUpdateFnUsageType`.
- An uninstaller exists (restore the backup there).

## Sources
- ADR-0016; `docs/research/02-system-integration.md` §2.
- https://github.com/sebi75/inputalk/pull/10 (`@_silgen_name("TISUpdateFnUsageType") func TISUpdateFnUsageType(_ value: Int32)`; unset = Emoji & Symbols).
