# Kestrel — delivery plan

Spec: `design/stitch/` (13 Stitch screens). Decisions: `docs/decisions/`. Evidence: `docs/research/01–06`.

## Budgets (checked every phase)

| Metric | Budget | How measured |
|---|---|---|
| Idle memory, popover closed | ≤ 25 MB (prototype: 10.9 MB never-opened, 19 MB after first open) | `phys_footprint` via `proc_pid_rusage` = Activity Monitor "Memory" (ADR-0014) |
| Idle CPU | ≤ 0.1 % averaged over 60 s, ≤ 3 wakeups/s | `proc_pid_rusage` / `powermetrics` |
| Cold start → status item | ≤ 150 ms (prototype 66–98 ms) | log timestamp |
| Popover open | ≤ 50 ms warm | log timestamp |
| Release binary (stripped, arm64) | ≤ 8 MB (7.95 MB with the local speech engine, ADR-0068) | `ls -l` |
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

### Phase 2 — Clipboard (Flycut replacement) (done 2026-12-19, ADR-0018, ADR-0024, ADR-0025)
- Pasteboard watcher (adaptive changeCount poll, paused on sleep/lock), concealed/transient + ignored apps, source app.
- In-memory ring with byte budget + pins; encrypted append-only log persistence; fuzzy search; Code/Links/Shell classification; URL tracking stripping.
- Global hotkey ⌘⇧V (Carbon) → quick-paste panel (`KestrelClipboardPopover`): list + preview, ⌘1–5, Paste / Plain paste via CGEventPost, pin/delete.
- Permissions module + onboarding (Accessibility) and pasteboard-privacy check.
- Clipboard settings pane.
- Built: `kestrel-platform::clipboard` (snapshot/write with nspasteboard.org markers, `org.nspasteboard.source`, file URLs, PNG/TIFF→PNG via ImageIO, RTF/HTML→plain, `accessBehavior`, input-idle/screen-lock probes, Keychain key). Watcher: one GPUI timer, 250 ms while a Kestrel window is open or for 3 s after a copy, 500 ms normally, 1.5 s after 60 s without input, 5 s while the screen is locked (system sleep stops timers anyway). History: 200 clips / 10 pins / 4 MB RAM ceiling / 16 KB inline text (rest in an encrypted blob), FNV dedupe (re-copy moves to top), Code/Shell/Link/Text/Image/Files, tracking-param stripping. Persistence: `data_dir()/clipboard.log` + `clips/*.enc`, ChaCha20-Poly1305 with the key in the Keychain, CRC-checked frames, torn-tail truncation, compaction; unpinned clips kept 7 days, pinned forever, concealed/ignored never written; RAM-only without a key (`KESTREL_NO_KEYCHAIN=1` in dev). UI: card ("N clips · M pinned", shortcut keycap, Filter → quick paste), feed items with ⌘1–⌘9 in the popover, live "Paste Latest" footer via `Module::primary_action`, quick-paste panel (search, All/Pinned/Code/Links, preview incl. images, ↩ / ⇧↩ / ⌘P / ⌘⌫ / ⌘1–5 / Tab / Esc), settings pane (steppers, toggles incl. restore-after-paste and keep-across-restarts, pause, clear, ignored apps with "Add <previous app>", Accessibility + pasteboard-access status). Dev hook: `KESTREL_OPEN=hotkey:clipboard.quick_paste`.
- Verified: unit tests (store, classification, RTF/HTML, URL stripping, log replay/torn tail/wrong key/compaction, crypto round-trip and tamper, pasteboard write/read on a private pasteboard, ImageIO); in the running app, `pbcopy`/scripted copies of text, links (utm/si stripped), code, 40 KB text, PNG, TIFF, file URLs, concealed (masked, gone after 60 s, not persisted), transient (skipped) and `org.nspasteboard.source=com.1password.1password` (ignored); history reloads after restart; a log under another key is moved aside.
- Measured (debug build, M-series, macOS 27): idle footprint 13 MB with 200 clips loaded vs 12 MB with none (popover closed); 0.02 s CPU over 30 s idle; 200 clips load + decrypt in 52 ms off the main thread; log 270 KB. `chacha20poly1305` ≈ +6 KB code (ADR-0024).
- Not verified: synthetic ⌘V into another app (the terminal-launched binary has no Accessibility grant; paste falls back to "copied, press ⌘V"); the macOS 15.4+ pasteboard privacy prompt for a fresh signed bundle (ADR-0018 risk); release-build numbers.

### Phase 3 — Capture (Shottr replacement)
**Status: done (scrolling capture deferred to 3b).** ADR-0019, 0020 accepted; ADR-0028, 0029, 0030.
- ScreenCaptureKit full/area capture; freeze-then-select overlay per display (borderless GPUI window via `configure_overlay`, covers notch/menu bar). ✅
- Annotator window (`KestrelShotAnnotator`): arrow, box, redact (pixelate), crop, undo/redo, copy/save/pin, OCR; ImageIO encode; copy PNG (marked `dev.kestrel.internal`, recorded in the Shots feed). ✅
- OCR/QR via Vision in `--ocr-worker` helper process (fast fallback when accurate stalls); PII auto-blur. ✅
- Hotkeys ⇧⌘1/⇧⌘2/⌃⌥⌘O; Screenshots settings pane; popover card; Shots feed reopens the annotator. ✅ Scrolling capture: Phase 3b.
- Measured (release + `dev-shaders`, 2940×1912 display): idle 11 MB; area overlay 115–137 MB; annotator on a full-display shot 127–198 MB; **28 MB 10 s after closing** (1280×720 shot: 24 MB; residue is GPUI window teardown, see ADR-0028). OCR helper: 0.3–3 s fast mode, 31–111 MB peak in its own process, gone on exit; accurate stalls > 8 s in unsigned builds (ADR-0029). Binary +187 KB.
- QA hooks: `KESTREL_OPEN=capture:full|area|ocr|annotate=<png>|pin=<png>`, `KESTREL_CAPTURE_SELECT=x,y,w,h`, `KESTREL_CAPTURE_AUTOCLOSE=<s>`, `KESTREL_CAPTURE_DEMO=1`.

### Phase 4 — Voice (Wispr Flow replacement) (done 2026-12-19; ADR-0021, 0032–0034)
- Hold fn (event tap, Accessibility) → mic opens (cpal, only while held) → notch HUD → release → trim → transcribe → paste at cursor (`shell::paste_text`, Keep by default). Taps < 250 ms ignored, Esc cancels, fn-chords abort. Toggle hotkey `voice.toggle` (⌃⌥Space) plus the card's "Dictate" and the "Start dictation" command for keyboards without fn.
- Engines behind one `Transcriber` trait: Apple on-device default (SpeechTranscriber on macOS 26+, SFSpeechRecognizer fallback) via `kestrel-platform/swift/SpeechShim.swift` (static lib from build.rs, C ABI); local tstt engine (Parakeet / Cohere Nano, vendored C, unloads after 60 s; ADR-0068, replaced whisper.cpp); Cloud (OpenAI-compatible) over NSURLSession with base URL/model settings and the key in the Keychain.
- Hand-rolled DSP: downmix, windowed-sinc + linear resampler to 16 kHz, 50 ms RMS levels, energy-gate trimming. Audio and the last 50 transcripts are RAM-only. No pre-roll: the HUD shows at once and the bars go live on the first buffer.
- Notch HUD (`KestrelVoiceHUD`): non-activating status-level window that hugs the notch of the frontmost app's display (pill under the menu bar elsewhere), ≤ 20 fps only while open; notices ("No speech detected", errors) as a short pill.
- Voice & Models pane: engine cards (Apple / Local models / Cloud), cloud fields (new `kestrel-ui::text_field::TextField`), model list with real sizes and Download (Range resume, SHA-256) / Use / Delete, toggles, Globe-key "Set to Do Nothing" with on-disk backup and Restore.
- Dev hooks: `KESTREL_OPEN=voice-hud[:transcribing]`, `KESTREL_OPEN=voice-file:<16-bit wav>`; examples `speech_file`, `mic_probe` in kestrel-platform.
- Measured (M2, macOS 27.0.1): Apple engine 0.60 s cold / 0.08 s warm (1.4 s clip), 0.30 / 0.22 s (8.5 s clip); full app pipeline on a 48 kHz stereo file 0.26–0.34 s for 4.1 s audio. whisper tiny.en: 8 s first (Metal compile) / 117 ms warm. Release binary 5,046,576 B (+206,816 B for voice vs. a no-voice build). Footprint: idle 11 MB (0.10 s CPU in 30 s), 25 MB peak while transcribing, 17–19 MB after. Mic first buffer 177 ms.
- Not verified end-to-end: the fn tap and the synthetic paste (the dev terminal has no Accessibility); SpeechAnalyzer permission behaviour inside a signed `.app`; the legacy macOS < 26 path. Toggle-mode Esc only via the HUD keycap.

### Phase 5 — Polish & ship (built 2026-12-19; Developer ID signing/notarization pending)
- Launch at login (SMAppService), permissions onboarding flow, bundle script, signing/notarization, CI with Xcode (precompiled shaders), memory/CPU regression check in CI.
- Done: `scripts/bundle.sh` → `dist/Kestrel.app` (bundle id `dev.kestrel.Kestrel`, LSUIElement, macOS 14 floor, mic/speech usage strings, committed `AppIcon.icns` from `AppIcon.svg` via `scripts/make-icon.sh`; signs with `$KESTREL_SIGN_IDENTITY` → "Kestrel Dev" → ad-hoc; hardened runtime + entitlements + optional notarization for Developer ID; `--zip`/`--dmg`) and `scripts/dev-cert.sh` (ADR-0036). Launch at login row in General backed by `SMAppService.mainAppService` (ADR-0037). First-run welcome window with modules, permissions (Grant buttons, re-checked on focus) and the menu-bar hint; `KESTREL_OPEN=onboarding` (ADR-0039). `.github/workflows/ci.yml`: fmt, clippy, test, release bundle without dev-shaders, ≤ 8 MB binary gate, idle-footprint smoke check (report-only), zip artifact.
- Keep Awake completed: Custom (30m/2h/4h/8h/until HH:MM, parsed from `settings.json`), battery guard (IOPS run-loop source, session-scoped), "while a watched app is running" (NSWorkspace observers; 10 s process scan only for CLI names while armed), "while a file is downloading" (5 s stat only during that session, ends after 30 s stable), menu-bar icon tinted while active (ADR-0038).
- Verified on this Mac: bundle signs with a stable DR (`identifier "dev.kestrel.Kestrel" and certificate leaf = …`) using a throwaway-keychain "Kestrel Dev"; `plutil -lint` OK; `open` → process type `UIElement` (no Dock icon); app trigger on Finder held both assertions in `pmset -g assertions` and armed the battery guard; release binary 4.90 MB (was 4.82 MB).
- Not verified: SMAppService register/unregister from the UI (row reads status correctly from the bundle, "Off"); notarization (no Developer ID); the CI workflow has not run yet; precompiled-shader build (no Xcode here).
- Auto-update (2026-12-20, ADR-0064, supersedes 0023): daily signed check of GitHub Releases, "Install & Relaunch" banner in the popover, row in General, "Check for Updates…" in the right-click menu. `scripts/update-key.sh` (one-time key), `scripts/release.sh` (zip + `latest.json` + signature). Verified end-to-end from a local feed: 0.1.0 → 0.1.1 swapped and relaunched; forged manifest, wrong checksum, foreign signature, version mismatch and oversize download all refused. Pending: first real GitHub release; Developer ID + notarization (needs Apple Developer Program).

### Phase 6 — Launcher (future, Raycast-like)
- ⌥Space command palette over `CommandSource`s (module commands, apps, files), out-of-process manifest extensions (ADR-0010 research), macOS "toolbar" style surface. Needs designs first.

### Phase 7 — Windows/Linux (future)
- Implement `kestrel-platform` traits for Windows (RegisterHotKey, SetThreadExecutionState, Windows.Graphics.Capture, Windows.Media.Ocr, tray-icon) and Linux.

## Parallelisation
Phases 2–4 touch disjoint crates (`kestrel-mod-*` + their platform submodules) and can be built by parallel agents in separate worktrees once Phase 1's traits and UI components are stable.
