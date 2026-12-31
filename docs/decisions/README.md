# Architecture Decision Records

Immutable records of significant choices: what we chose, why, and why not each alternative. See `AGENTS.md` for the rules. Copy `0000-template.md` to add one.

| ADR | Title | Status | Date |
|-----|-------|--------|------|
| [0001](0001-native-rust-gpui-no-webview.md) | Native Rust + GPUI UI, no webview | Accepted | 2026-12-19 |
| [0002](0002-single-all-in-one-menubar-app.md) | One all-in-one menu-bar app instead of separate utilities | Accepted | 2026-12-19 |
| [0003](0003-minimal-dependency-policy.md) | Minimal-dependency policy: system frameworks and small hand-rolled code first | Accepted | 2026-12-19 |
| [0004](0004-macos-first-platform-abstraction.md) | macOS first, OS code behind a platform abstraction for Windows/Linux later | Accepted | 2026-12-19 |
| [0005](0005-modular-feature-modules.md) | Feature modules with a static registry (path to a Raycast-style launcher) | Accepted | 2026-12-19 |
| [0006](0006-stitch-design-system.md) | Stitch "Crisp Neutral Minimalism" design system as the single source of UI tokens | Accepted (colour tokens superseded by 0046) | 2026-12-19 |
| [0007](0007-product-name-kestrel.md) | Product name: Kestrel (working name) | Accepted (2026-12-19: user asked to proceed with the recommended defaults) | 2026-12-19 |
| [0008](0008-display-aware-notch-layout.md) | Display-aware placement: notch, safe area and per-screen geometry queried at runtime | Accepted | 2026-12-19 |
| [0009](0009-gpui-crates-io-pinned.md) | GPUI 0.3.0 from crates.io, pinned, minimal features, hand-built components | Accepted | 2026-12-19 |
| [0010](0010-workspace-layout-module-traits.md) | Cargo workspace layout and the Module trait | Accepted | 2026-12-19 |
| [0011](0011-concurrency-gpui-executors.md) | Concurrency: GPUI executors only, Obj-C callbacks bridged through the main run loop | Accepted | 2026-12-19 |
| [0012](0012-status-item-popover-lifecycle.md) | Hand-rolled NSStatusItem, create/destroy popover, borderless patch for notch HUD | Accepted | 2026-12-19 |
| [0013](0013-bundled-static-fonts.md) | Bundle four static OFL fonts; Menlo as mono fallback | Superseded by 0076 | 2026-12-19 |
| [0014](0014-release-profile-memory-budget-metrics.md) | Release profile, system allocator, phys_footprint budget, proc_pid_rusage metrics, `log` | Accepted (allocator amended by 0030, 0045; opt-level by 0052) | 2026-12-19 |
| [0015](0015-settings-json-serde.md) | Settings stored as versioned `settings.json` via serde/serde_json | Accepted | 2026-12-19 |
| [0016](0016-hotkeys-event-tap-paste-permissions.md) | Carbon hotkeys, flagsChanged event tap for hold-fn, CGEventPost paste, one permissions module | Accepted | 2026-12-19 |
| [0017](0017-keep-awake-iokit-power.md) | Keep Awake via IOPMAssertion FFI, IOPS battery events, NSWorkspace app triggers; no closed-lid mode in v1 | Accepted (trigger details refined by 0038) | 2026-12-19 |
| [0018](0018-clipboard-engine-persistence.md) | Clipboard engine: hand-rolled pasteboard watcher, append-only encrypted log, hand-rolled fuzzy search | Accepted | 2026-12-19 |
| [0019](0019-screen-capture-screencapturekit.md) | Screen capture via ScreenCaptureKit, freeze-then-select native overlay, ImageIO encoding | Accepted (overlay part superseded by 0028) | 2026-12-19 |
| [0020](0020-ocr-vision-helper-process.md) | OCR and QR via Apple Vision in a short-lived helper process; PII blur with `regex` | Accepted | 2026-12-19 |
| [0021](0021-voice-engines-capture.md) | Voice: Apple SpeechTranscriber default, optional whisper-rs, OpenAI-compatible cloud, cpal while dictating | Accepted (whisper superseded by 0068) | 2026-12-19 |
| [0022](0022-packaging-signing-macos-floor.md) | Packaging with `scripts/bundle.sh`, stable signing, notarization; arm64-only, macOS 14 floor | Accepted (bundle id and signing fallback recorded in 0036) | 2026-12-19 |
| [0023](0023-auto-update-deferred.md) | Auto-update deferred; later a hand-rolled signed updater instead of Sparkle | Superseded by 0064 | 2026-12-19 |
| [0024](0024-clipboard-encryption-crate-keychain-and-retention-defaults.md) | Clipboard history: `chacha20poly1305` dependency, Keychain via raw Security FFI, persisted by default with 7-day retention | Accepted | 2026-12-19 |
| [0025](0025-module-primary-action-hook.md) | `Module::primary_action` for the popover footer button | Accepted | 2026-12-19 |
| [0028](0028-capture-gpui-overlay-raw-cg-imageio.md) | Capture implementation: GPUI freeze overlay via `configure_overlay`, raw CoreGraphics/ImageIO FFI, BGRA `CapturedImage` | Accepted | 2026-12-19 |
| [0029](0029-ocr-worker-protocol-fast-fallback.md) | OCR helper protocol: one `--ocr-worker` process per request, fast-mode fallback via a fresh process and a 24 h marker | Accepted | 2026-12-19 |
| [0030](0030-returning-allocator-large-blocks.md) | Global allocator: map ≥ 1 MiB blocks with `mmap` so screenshot buffers leave the footprint on free | Accepted | 2026-12-19 |
| [0032](0032-voice-engine-defaults-cloud-provider.md) | Voice engine defaults, cloud provider, and how the speech shim is built | Accepted (whisper superseded by 0068) | 2026-12-19 |
| [0033](0033-globe-key-onboarding.md) | Globe (fn) key onboarding: one-click "Do Nothing" with an on-disk backup | Accepted | 2026-12-19 |
| [0034](0034-dictation-interaction-defaults.md) | Dictation interaction defaults: tap threshold, toggle shortcut, no pre-roll, RAM-only history | Accepted | 2026-12-19 |
| [0036](0036-bundle-id-signing-workflow.md) | Bundle id `dev.kestrel.Kestrel`, signing-identity fallback chain, committed app icon | Accepted (signing step superseded by 0063) | 2026-12-19 |
| [0037](0037-launch-at-login-smappservice.md) | Launch at login via `objc2-service-management` (`SMAppService.mainAppService`) | Accepted | 2026-12-19 |
| [0038](0038-keep-awake-trigger-sources.md) | Keep Awake triggers: crossing-only battery guard, NSWorkspace + armed-only process scan, stat-poll download watch | Accepted | 2026-12-19 |
| [0039](0039-first-run-onboarding.md) | First-run welcome window and the `onboarded` settings flag | Accepted | 2026-12-19 |
| [0040](0040-notch-hud-hardware-silhouette.md) | Notch HUD drawn as the camera housing "growing", no Esc keycap | Accepted (height and balance amended by 0053) | 2026-12-19 |
| [0041](0041-fn-tap-listen-only-own-thread.md) | Hold-fn tap: listen-only on its own thread, Input Monitoring first, watchdog | Accepted | 2026-12-19 |
| [0042](0042-voice-failure-recovery-retry-streaming-downloads.md) | Voice failure recovery: keep a failed clip 60 s for Retry; streamed, resumable model downloads | Accepted | 2026-12-19 |
| [0043](0043-clipboard-hardening-text-cap-log-recovery-keychain-retry.md) | Clipboard hardening: 8 MB text cap, log resync with backups, Keychain retry, event-driven watcher | Accepted (key-mismatch handling superseded by 0056) | 2026-12-19 |
| [0044](0044-capture-save-fallback-shared-base-buffer-ocr-process-group.md) | Capture robustness: capture timeout, atomic saves with Desktop fallback, one shared base buffer, OCR helper process group | Accepted | 2026-12-19 |
| [0045](0045-malloc-space-efficient-single-instance-logs.md) | Runtime hygiene: `MallocSpaceEfficient`, one instance per user, file log + crash record | Accepted | 2026-12-19 |
| [0046](0046-macos-native-palette-system-accent.md) | macOS-native neutral palette that follows the system accent colour | Accepted (accent made opt-in by 0047) | 2026-12-19 |
| [0047](0047-graphite-default-accent-opt-in.md) | Neutral graphite by default; system accent colour is opt-in | Accepted | 2026-12-19 |
| [0048](0048-render-path-memoisation-virtualised-quick-paste.md) | Render paths read caches: virtualised quick paste, shared clips, cached settings, isolated telemetry | Accepted | 2026-12-19 |
| [0049](0049-no-frame-rate-cap-on-interactive-windows.md) | No 30 fps cap on interactive windows | Accepted | 2026-12-19 |
| [0050](0050-no-os-or-fs-work-in-render-voice-awake.md) | Voice and Keep Awake: no OS or file-system work in `render`, async fn-tap start, HUD paced by the display link, ephemeral model downloads | Accepted (HUD pacing changed by 0058) | 2026-12-19 |
| [0051](0051-frame-rate-caps-for-capture-and-hud-windows.md) | No 30 fps caps on the capture overlay, annotator, pins and voice HUD | Accepted | 2026-12-19 |
| [0052](0052-hybrid-opt-level.md) | Hybrid optimisation: opt-level 3 for hot crates, "z" for the rest | Accepted (crate list narrowed by 0060) | 2026-12-19 |
| [0053](0053-notch-hud-taller-balanced.md) | Notch HUD: band drops below the notch; balanced wings | Accepted | 2026-12-20 |
| [0054](0054-stay-on-gpui-0-3-0-after-evaluating-main.md) | Stay on GPUI 0.3.0 after evaluating `main`; compare frame cost in instructions, not CPU % | Proposed | 2026-12-20 |
| [0055](0055-menu-bar-context-menu-quit-launch-at-login.md) | Menu-bar context menu, visible Quit, launch at login chosen during onboarding | Accepted | 2026-12-20 |
| [0056](0056-clipboard-keyed-blob-names-and-storage-safety.md) | Clipboard storage: keyed blob names, no writes to an unreadable log, serialised clears, quit flush | Accepted | 2026-12-20 |
| [0057](0057-verified-paste-layout-v-key-event-driven-clipboard-watch.md) | Verified synthetic paste, layout-aware ⌘V key code, event-driven clipboard checks | Accepted | 2026-12-20 |
| [0058](0058-fn-tap-ownership-revocation-and-hud-timer-pacing.md) | Voice: fn tap owns its port, stops on a revoked grant; HUD redraws from a timer | Accepted | 2026-12-20 |
| [0059](0059-cloud-dictation-key-bound-to-https-origin.md) | Cloud dictation: HTTPS-only base URL, API key bound to its origin, ephemeral session | Accepted | 2026-12-20 |
| [0060](0060-opt-level-3-only-for-gpui.md) | opt-level 3 only for GPUI's hot crates; Kestrel's own crates back to "z" | Accepted | 2026-12-20 |
| [0061](0061-release-hardening-dev-hooks-logs-licence-gate.md) | Release hardening: dev hooks behind a feature, private redacted logs, CI licence gate | Accepted | 2026-12-20 |
| [0062](0062-mit-licence-third-party-notices.md) | MIT licence for Kestrel; generated third-party notices shipped in the app | Accepted | 2026-12-20 |
| [0063](0063-dev-cert-minimal-keychain-access.md) | dev-cert.sh grants codesign access to its own key only; no partition-list changes | Accepted | 2026-12-20 |
| [0064](0064-signed-self-updater.md) | Signed self-updater: P-256 manifest signature, same-signer code check, atomic swap | Accepted | 2026-12-20 |
| [0065](0065-resume-keep-awake-after-restart.md) | Resume a manual Keep Awake session after Kestrel restarts | Accepted | 2026-12-20 |
| [0066](0066-closed-lid-mode-sudoers-rule.md) | Closed-lid mode through a one-time sudoers rule with a crash watchdog; user Quit ends a saved session | Accepted | 2026-12-20 |
| [0067](0067-display-off-with-lid-closed.md) | Turn the display off while the lid is closed in closed-lid mode | Superseded by 0078 | 2026-12-20 |
| [0068](0068-local-speech-engine-tstt.md) | Local speech engine: vendored tstt (Parakeet, Cohere Nano) replaces whisper-rs | Accepted | 2026-12-20 |
| [0069](0069-release-workflow-on-tags.md) | Releases built and signed by a tag-triggered GitHub workflow; push CI is lint/test/licences only | Accepted | 2026-12-20 |
| [0070](0070-no-redirects-for-secrets-and-pid-start-leases.md) | Security hardening: no redirects for cloud dictation; closed-lid lease names one process (pid + start time) | Accepted | 2026-12-21 |
| [0071](0071-dev-and-official-build-flavours.md) | "Kestrel Dev" build flavour (own bundle id, data, Keychain items, icon; no auto-update) runs next to the installed app | Accepted | 2026-12-21 |
| [0072](0072-launcher-file-index.md) | Launcher file search: own pruned index (mmap'd flat file, overlay, FSEvents), no Spotlight; memchr + memmap2 | Accepted | 2026-12-21 |
| [0073](0073-launcher-window-helper-process-protected-folders.md) | Launcher window and module: index built by a low-priority helper process, protected folders opt-in, ⌘Space next to Spotlight | Accepted | 2026-12-21 |
| [0074](0074-launcher-hidden-files-settle-folder-hint.md) | Launcher: hidden files off by default, settle 2.5 s before re-indexing, in-launcher Desktop/Documents/Downloads hint | Accepted | 2026-12-21 |
| [0075](0075-visual-overhaul-shared-chrome-tool-hues-launcher-actions.md) | Visual overhaul: fill instead of borders, one hue per tool, shared action bar, launcher suggestions and ⌘K actions | Accepted | 2026-12-23 |
| [0076](0076-glass-panels-system-font-one-row-per-tool.md) | Glass panels: one native glass sheet per transient window, ink tokens, system font, one row per tool | Accepted | 2026-12-23 |
| [0077](0077-menu-bar-panel-three-groups.md) | Menu-bar panel: Keep Awake group, a strip of quick actions, recent items | Accepted | 2026-12-23 |
| [0078](0078-dim-instead-of-display-off.md) | Dim the screen and turn the keyboard light off while nobody is at the Mac, instead of turning the display off | Accepted | 2026-12-26 |
| [0079](0079-lid-switch-in-menu-bar-panel.md) | The closed-lid switch is also in the menu-bar panel | Accepted | 2026-12-31 |
| [0080](0080-capsule-switch-live-hue.md) | Capsule switch, amber when it keeps the Mac awake with the lid closed | Accepted | 2026-12-31 |

## Known decisions without an ADR yet
- Settled on 2026-12-19 with the user's "use the recommended defaults": cloud voice provider (ADR-0032), clipboard persistence default (ADR-0024), Globe-key onboarding (ADR-0033), product name (ADR-0007).
