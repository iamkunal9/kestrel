# 0061. Release hardening: dev hooks behind a feature, private redacted logs, CI licence gate

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
The pre-release review (2026-12-20) found, for a build about to be published:
- Release binaries honoured QA hooks: `KESTREL_OPEN` (opens surfaces, loads arbitrary PNGs into the annotator), `KESTREL_SCROLL_BENCH`, `KESTREL_RENDER_TIMING`, `KESTREL_CAPTURE_DEMO`, `KESTREL_CAPTURE_AUTOCLOSE`, `KESTREL_CAPTURE_SELECT`. Anything able to set the user's launch environment could drive them.
- The panic hook wrote the full panic message to `last-panic.txt` and `kestrel.log`. Formatted std panics quote the string involved (a slice panic prints up to 256 characters of it), and the parsers most likely to panic read clipboard text. The log was created 0644 and rotated only at startup, while a menu-bar app runs for weeks.
- CI had no licence check; the shipped tree has ~400 crates.
- Any failure to take the single-instance lock (full disk, unwritable data folder) was treated as "already running" and the app exited silently.

## Decision
- **Dev hooks:** compiled in only for debug builds or with a new `dev-hooks` cargo feature (`kestrel-app`, forwarding to `kestrel-ui` and `kestrel-mod-capture`). It is in `default` next to `dev-shaders`, so local `cargo run`/`cargo build --release` keep working, and any build with an explicit feature list (the bundle script with Xcode, CI) drops it. `KESTREL_LOG`, `KESTREL_NO_KEYCHAIN` and `KESTREL_NO_REEXEC` stay: CI's smoke check and support need them.
- **Logs:** log directory 0700 and files 0600 (existing ones are tightened); rotate to `kestrel.log.1` whenever the file passes 1 MB, also while running. The panic record keeps thread, location and payload type; a `String` payload is replaced by its length. A `&'static str` payload is a literal from the binary and is kept.
- **Licence gate:** `cargo deny check licenses` in CI with `deny.toml` allowing permissive licences plus MPL-2.0 for `aarch64-apple-darwin`; workspace crates are skipped. No secrets needed.
- **Instance lock:** only `flock`'s `EWOULDBLOCK` means another instance. Any other error is logged, the app runs without the lock, and the popover shows a notice.

## Alternatives considered

### Option A — Gate hooks on `cfg(debug_assertions)` only
- **What:** No feature; release builds never have hooks.
- **Pros:** Simplest; no way to ship them by mistake.
- **Cons:** Release-mode measurements (scroll bench, render timing, footprint after close) and the documented `open --env KESTREL_OPEN=… dist/Kestrel.app` screenshot flow stop working.
- **Why not:** Performance work is measured on release builds (ADR-0052, ADR-0060).

### Option B — Keep the panic text, cap it at 120 characters
- **What:** Log the message up to the first back-tick, truncated.
- **Pros:** More useful crash reports.
- **Cons:** Still leaks short secrets (a password is shorter than 120 characters) when the panic text quotes user data.
- **Why not:** Location and payload type are enough to find a panic in the source.

### Option C — Exit with an error when the lock cannot be taken
- **What:** Show an alert and quit.
- **Pros:** No chance of two instances.
- **Cons:** A full disk or a broken data folder leaves the user with no app at all.
- **Why not:** Running with RAM-only state and a visible notice is more useful; two instances need the same broken folder.

## Consequences
- Good: release bundles carry no env-driven QA surface; crash records and logs cannot hold clipboard text and are owner-only; licence regressions fail CI.
- Bad / tradeoffs: panic records are less descriptive; QA on a CI/Xcode-built bundle needs a build with `--features dev-hooks`.
- Risks: the voice module's `KESTREL_OPEN=voice-file:<wav>` hook is outside this change and still honoured in release builds until it is gated the same way.

## Revisit when
- A crash cannot be diagnosed from location and payload type.
- A dependency under another licence (e.g. CDLA, OFL as a crate) is needed.

## Sources
- Pre-release review 2026-12-20: code-quality report P-M1, P-M2, P-M3; edge-case report H1; performance report L2.
