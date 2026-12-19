# Architecture Decision Records

Immutable records of significant choices: what we chose, why, and why not each alternative. See `AGENTS.md` for the rules. Copy `0000-template.md` to add one.

| ADR | Title | Status | Date |
|-----|-------|--------|------|
| [0001](0001-native-rust-gpui-no-webview.md) | Native Rust + GPUI UI, no webview | Accepted | 2026-12-19 |
| [0002](0002-single-all-in-one-menubar-app.md) | One all-in-one menu-bar app instead of separate utilities | Accepted | 2026-12-19 |
| [0003](0003-minimal-dependency-policy.md) | Minimal-dependency policy: system frameworks and small hand-rolled code first | Accepted | 2026-12-19 |
| [0004](0004-macos-first-platform-abstraction.md) | macOS first, OS code behind a platform abstraction | Accepted | 2026-12-19 |
| [0005](0005-modular-feature-modules.md) | Feature modules with a static registry | Accepted | 2026-12-19 |
| [0006](0006-stitch-design-system.md) | Stitch design system as the single source of UI tokens | Accepted | 2026-12-19 |
| [0007](0007-product-name-kestrel.md) | Product name: Kestrel (working name) | Accepted | 2026-12-19 |
| [0008](0008-display-aware-notch-layout.md) | Display-aware placement: notch, safe area, per-screen geometry | Accepted | 2026-12-19 |
| [0009](0009-gpui-crates-io-pinned.md) | GPUI 0.3.0 from crates.io, pinned, minimal features, hand-built components | Accepted | 2026-12-19 |
| [0010](0010-workspace-layout-module-traits.md) | Cargo workspace layout and the Module trait | Accepted | 2026-12-19 |
| [0011](0011-concurrency-gpui-executors.md) | Concurrency: GPUI executors only, Obj-C callbacks bridged through the main run loop | Accepted | 2026-12-19 |
| [0012](0012-status-item-popover-lifecycle.md) | Hand-rolled NSStatusItem, create/destroy popover, borderless patch for notch HUD | Accepted | 2026-12-19 |
| [0013](0013-bundled-static-fonts.md) | Bundle four static OFL fonts; Menlo as mono fallback | Accepted | 2026-12-19 |
| [0014](0014-release-profile-memory-budget-metrics.md) | Release profile, system allocator, phys_footprint budget, proc_pid_rusage metrics, `log` | Accepted | 2026-12-19 |
| [0015](0015-settings-json-serde.md) | Settings stored as versioned `settings.json` via serde/serde_json | Accepted | 2026-12-19 |
| [0016](0016-hotkeys-event-tap-paste-permissions.md) | Carbon hotkeys, flagsChanged event tap for hold-fn, CGEventPost paste, one permissions module | Proposed | 2026-12-19 |
| [0017](0017-keep-awake-iokit-power.md) | Keep Awake via IOPMAssertion FFI, IOPS battery events, NSWorkspace triggers; no closed-lid mode in v1 | Proposed | 2026-12-19 |
| [0018](0018-clipboard-engine-persistence.md) | Clipboard engine: hand-rolled pasteboard watcher, append-only encrypted log, hand-rolled fuzzy search | Proposed | 2026-12-19 |
| [0019](0019-screen-capture-screencapturekit.md) | Screen capture via ScreenCaptureKit, freeze-then-select native overlay, ImageIO encoding | Proposed | 2026-12-19 |
| [0020](0020-ocr-vision-helper-process.md) | OCR and QR via Apple Vision in a short-lived helper process; PII blur with `regex` | Proposed | 2026-12-19 |
| [0021](0021-voice-engines-capture.md) | Voice: Apple SpeechTranscriber default, optional whisper-rs, OpenAI-compatible cloud, cpal while dictating | Proposed | 2026-12-19 |
| [0022](0022-packaging-signing-macos-floor.md) | Packaging with `scripts/bundle.sh`, stable signing, notarization; arm64-only, macOS 14 floor | Accepted | 2026-12-19 |
| [0023](0023-auto-update-deferred.md) | Auto-update deferred; later a hand-rolled signed updater instead of Sparkle | Accepted | 2026-12-19 |

## Known decisions without an ADR yet
- What "WhisperFlow wrapper" in the Voice settings design means, and which cloud provider to default to — needs the user's confirmation. ADR-0021 proposes an OpenAI-compatible cloud client (card renamed "Cloud (OpenAI-compatible)") and a Wispr provider only if Wispr approves API access.
- Clipboard history persisted across restarts by default? ADR-0018 picks the persistence mechanism but not the default; `docs/research/03-clipboard-storage.md` §4 recommends persisting unpinned history with 7-day retention (pinned always, concealed/ignored never). Needs the user's confirmation (privacy).
- fn-key `AppleFnUsageType` change UX: whether and how Kestrel offers to set the Globe key to "Do Nothing" (backup on disk, private `TISUpdateFnUsageType` behind a flag) — see ADR-0016 and `docs/research/02-system-integration.md` §2.
- Closed-lid keep-awake (needs a privileged helper: `SMAppService.daemon` or sudoers rule for `pmset -a disablesleep`, plus a crash-safe watchdog) — out of v1 per ADR-0017.
