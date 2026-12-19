# 0037. Launch at login via `objc2-service-management` (`SMAppService.mainAppService`)

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
The General pane shows "Launch Kestrel at login" (design `QuipBarSettingsGeneral`). `SMAppService` (macOS 13+, below our 14.0 floor) is Apple's supported API; it only works from a signed `.app`. The binding lives in `objc2-service-management` 0.3.2 (2025-10-04), from the same objc2 project GPUI already depends on (objc2 0.6, objc2-foundation 0.3.2). Research (`01-ui-shell.md` §5) recommended it at ~25 LOC.

Measured: adding the crate pulls no new transitive crates (it depends only on objc2 / objc2-foundation already in the tree); `Cargo.lock` gains one package. The release binary went from 4,822,176 B to 4,892,768 B (+70 KB) for this branch as a whole (login item + Keep Awake triggers + onboarding); the SMAppService part was not measured separately [estimate: a few KB — four Objective-C message sends]. On this machine a never-registered main app reports `SMAppServiceStatus::NotFound` (3), not `NotRegistered`.

## Decision
Add `objc2-service-management = { version = "0.3.2", default-features = false, features = ["std", "SMAppService", "objc2", "objc2-foundation"] }` to `kestrel-platform` only, wrapped in `kestrel_platform::login_item::{status, set, open_settings, bundle_id}`. The OS is the source of truth: the General row reads `status()` on render, treats `NotFound`/`NotRegistered` as "off", shows "Only available from the signed Kestrel.app" when not running from a bundle, offers "Open Login Items" when approval is required, and prints the `NSError` text from a failed register.

## Alternatives considered

### Option A — Raw `msg_send!` without the crate
- **What:** Look up `SMAppService` with `AnyClass::get` and send messages by hand.
- **Pros:** Zero new crates.
- **Cons:** Must hand-link ServiceManagement.framework and hand-type status enums/errors.
- **Why not:** The crate is the generated binding of the same family we already use; cost is ~0.

### Option B — `smappservice-rs` 0.1.3 / `auto-launch` 0.6.1
- **Why not:** Stale (2025-05) / pulls `dirs`, `os_info`, `windows-registry` (research §5).

### Option C — LaunchAgent plist in `~/Library/LaunchAgents`
- **Why not:** Deprecated pattern; shows as "unidentified developer" background item; not needed above macOS 13.

## Consequences
- Good: supported API; status visible in System Settings › Login Items.
- Bad / tradeoffs: does nothing from `cargo run` (row explains why).
- Risks: ad-hoc or self-signed bundles may be refused by `register` (error text is shown); untested on notarized builds until a Developer ID exists.

## Revisit when
- Windows/Linux backends (registry Run key / XDG autostart, ~30 LOC each).

## Sources
- `docs/research/01-ui-shell.md` §5.
- https://developer.apple.com/documentation/servicemanagement/smappservice/mainapp
