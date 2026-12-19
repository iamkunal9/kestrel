# Kestrel — delivery plan

Spec: `design/stitch/` (13 Stitch screens). Decisions: `docs/decisions/`. Evidence: `docs/research/01–06`.

## Budgets (checked every phase)

| Metric | Budget | How measured |
|---|---|---|
| Idle memory, popover closed | ≤ 25 MB (prototype: 10.9 MB never-opened, 19 MB after first open) | `phys_footprint` via `proc_pid_rusage` = Activity Monitor "Memory" (ADR-0014) |
| Idle CPU | ≤ 0.1 % averaged over 60 s, ≤ 3 wakeups/s | `proc_pid_rusage` / `powermetrics` |
| Cold start → status item | ≤ 150 ms (prototype 66–98 ms) | log timestamp |
| Popover open | ≤ 50 ms warm | log timestamp |
| Release binary (stripped, arm64) | ≤ 8 MB without whisper; ≤ 10 MB with | `ls -l` |
| New crates | only via an ADR (ADR-0003) | `cargo tree` diff |

## Architecture (ADR-0004, 0005, 0010)

```
crates/
  kestrel-core        pure Rust: FeedItem/SearchHit/Query, fuzzy scorer, settings schema, ring buffer   (no gpui, no objc)
  kestrel-ui          Theme (DESIGN.md tokens, light+dark), fonts, icons, components: Card, Keycap, Chip,
                      SegmentedTabs, Row, Toggle, SearchField, Button
  kestrel-platform    OS traits + #[cfg(target_os)] impls: StatusItem, Displays (notch/safe-area), Metrics,
                      PowerAssertion, Hotkeys, EventTap, Pasteboard, Capture, Permissions, LoginItem
  kestrel-module-api  Module / SearchProvider / FeedSource traits, ModuleRegistry (gpui Global)
  kestrel-mod-awake   Keep Awake
  kestrel-mod-clipboard
  kestrel-mod-capture
  kestrel-mod-voice
  kestrel-app         binary: main, status item → popover, settings window, quick-paste, HUD, module wiring
```

Adding a module = new `crates/kestrel-mod-x` implementing `Module` + one line in `kestrel-app/src/modules.rs` + one cargo feature. Shared surfaces (popover cards, unified search, recent feed, settings sidebar, later the launcher) iterate the registry.

Cross-platform: only `kestrel-platform` (and the Swift shim for voice) contains OS code. Windows/Linux later implement the same traits.

## Phases

### Phase 0 — Foundations (done 2026-12-19)
- Stitch export, renders, ADRs 0001–0008, AGENTS.md, research 01–06, ADRs 0009–0023.

### Phase 1 — Shell + design system (done 2026-12-19)
- Workspace with the crates above (modules as stubs where not implemented).
- `kestrel-ui`: theme tokens from `DESIGN.md` (dark + light, follows system), bundled fonts, components.
- Status item (template icon) → anchored popover "command deck" (`QuipBarMenuPopover`): header with live CPU/RAM, search field, 2×2 module cards from the registry, All/Clips/Voice/Shots tabs, recent feed, footer. Created on open, destroyed on dismiss (Esc / click outside).
- Settings window (`QuipBarSettings*`): sidebar from registry + General pane + footer metrics.
- Keep Awake module end-to-end (IOPMAssertion, 15m / 1h / ∞ presets, timer, status in card) — the simplest real module proves the module contract.
- Settings persisted to `settings.json`.
- Exit: budgets above met; `cargo test`, `clippy -D warnings` clean.
- Measured (release, M-series, macOS 27.0.1): binary 4.8 MB; idle with no window 11 MB footprint and 0.00 s CPU over 30 s; popover open 29 MB, ~0.3 % CPU (2 s telemetry tick, only while open); status item 111 ms after launch (415 ms on the very first launch of a new binary).
- Not yet: global hotkeys (Phase 2), search field has no IME/selection (minimal key handling). Launch at login and the Keep Awake custom duration / battery / app / download triggers landed with Phase 5 (ADR-0037, ADR-0038).

### Phase 2 — Clipboard (Flycut replacement)
- Pasteboard watcher (adaptive changeCount poll, paused on sleep/lock), concealed/transient + ignored apps, source app.
- In-memory ring with byte budget + pins; encrypted append-only log persistence; fuzzy search; Code/Links/Shell classification; URL tracking stripping.
- Global hotkey ⌘⇧V (Carbon) → quick-paste panel (`KestrelClipboardPopover`): list + preview, ⌘1–5, Paste / Plain paste via CGEventPost, pin/delete.
- Permissions module + onboarding (Accessibility) and pasteboard-privacy check.
- Clipboard settings pane.

### Phase 3 — Capture (Shottr replacement)
- ScreenCaptureKit full/area capture; freeze-then-select overlay per display (borderless NSWindow covering notch/menu bar).
- Annotator window (`KestrelShotAnnotator`): arrow, box, redact (pixelate), crop, copy/save/pin; ImageIO encode; copy PNG.
- OCR/QR via Vision in `--ocr-worker` helper process; PII auto-blur.
- Hotkeys ⇧⌘1/⇧⌘2/⌃⌥⌘O; Screenshots settings pane. Scrolling capture: Phase 3b.

### Phase 4 — Voice (Wispr Flow replacement)
- Hold-fn event tap (Accessibility), fn-usage onboarding; cpal capture only while held; level meter.
- Notch HUD (`KestrelVoiceHUD`) hugging the notch, fallback pill on non-notched displays.
- Engine trait: Apple SpeechTranscriber (Swift shim) default → whisper-rs local models + downloader (resume, SHA-256) → OpenAI-compatible cloud over NSURLSession.
- Paste at cursor, record as Voice item in feed; Voice & Models settings pane.

### Phase 5 — Polish & ship (built 2026-12-19; Developer ID signing/notarization pending)
- Launch at login (SMAppService), permissions onboarding flow, bundle script, signing/notarization, CI with Xcode (precompiled shaders), memory/CPU regression check in CI.
- Done: `scripts/bundle.sh` → `dist/Kestrel.app` (bundle id `dev.kestrel.Kestrel`, LSUIElement, macOS 14 floor, mic/speech usage strings, committed `AppIcon.icns` from `AppIcon.svg` via `scripts/make-icon.sh`; signs with `$KESTREL_SIGN_IDENTITY` → "Kestrel Dev" → ad-hoc; hardened runtime + entitlements + optional notarization for Developer ID; `--zip`/`--dmg`) and `scripts/dev-cert.sh` (ADR-0036). Launch at login row in General backed by `SMAppService.mainAppService` (ADR-0037). First-run welcome window with modules, permissions (Grant buttons, re-checked on focus) and the menu-bar hint; `KESTREL_OPEN=onboarding` (ADR-0039). `.github/workflows/ci.yml`: fmt, clippy, test, release bundle without dev-shaders, ≤ 8 MB binary gate, idle-footprint smoke check (report-only), zip artifact.
- Keep Awake completed: Custom (30m/2h/4h/8h/until HH:MM, parsed from `settings.json`), battery guard (IOPS run-loop source, session-scoped), "while a watched app is running" (NSWorkspace observers; 10 s process scan only for CLI names while armed), "while a file is downloading" (5 s stat only during that session, ends after 30 s stable), menu-bar icon tinted while active (ADR-0038).
- Verified on this Mac: bundle signs with a stable DR (`identifier "dev.kestrel.Kestrel" and certificate leaf = …`) using a throwaway-keychain "Kestrel Dev"; `plutil -lint` OK; `open` → process type `UIElement` (no Dock icon); app trigger on Finder held both assertions in `pmset -g assertions` and armed the battery guard; release binary 4.90 MB (was 4.82 MB).
- Not verified: SMAppService register/unregister from the UI (row reads status correctly from the bundle, "Off"); notarization (no Developer ID); the CI workflow has not run yet; precompiled-shader build (no Xcode here).

### Phase 6 — Launcher (future, Raycast-like)
- ⌥Space command palette over `CommandSource`s (module commands, apps, files), out-of-process manifest extensions (ADR-0010 research), macOS "toolbar" style surface. Needs designs first.

### Phase 7 — Windows/Linux (future)
- Implement `kestrel-platform` traits for Windows (RegisterHotKey, SetThreadExecutionState, Windows.Graphics.Capture, Windows.Media.Ocr, tray-icon) and Linux.

## Parallelisation
Phases 2–4 touch disjoint crates (`kestrel-mod-*` + their platform submodules) and can be built by parallel agents in separate worktrees once Phase 1's traits and UI components are stable.
