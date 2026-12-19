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
- Not yet: global hotkeys (Phase 2), launch at login (Phase 5), Custom duration / battery / app triggers for Keep Awake (Phase 2), search field has no IME/selection (minimal key handling).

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

### Phase 4 — Voice (Wispr Flow replacement) (done 2026-12-19; ADR-0021, 0032–0034)
- Hold fn (event tap, Accessibility) → mic opens (cpal, only while held) → notch HUD → release → trim → transcribe → paste at cursor (`shell::paste_text`, Keep by default). Taps < 250 ms ignored, Esc cancels, fn-chords abort. Toggle hotkey `voice.toggle` (⌃⌥Space) plus the card's "Dictate" and the "Start dictation" command for keyboards without fn.
- Engines behind one `Transcriber` trait: Apple on-device default (SpeechTranscriber on macOS 26+, SFSpeechRecognizer fallback) via `kestrel-platform/swift/SpeechShim.swift` (static lib from build.rs, C ABI); optional whisper.cpp (`--features whisper`, off by default, unloads after 60 s); Cloud (OpenAI-compatible) over NSURLSession with base URL/model settings and the key in the Keychain.
- Hand-rolled DSP: downmix, windowed-sinc + linear resampler to 16 kHz, 50 ms RMS levels, energy-gate trimming. Audio and the last 50 transcripts are RAM-only. No pre-roll: the HUD shows at once and the bars go live on the first buffer.
- Notch HUD (`KestrelVoiceHUD`): non-activating status-level window that hugs the notch of the frontmost app's display (pill under the menu bar elsewhere), ≤ 20 fps only while open; notices ("No speech detected", errors) as a short pill.
- Voice & Models pane: engine cards (Apple / whisper.cpp / Cloud), cloud fields (new `kestrel-ui::text_field::TextField`), model list with real sizes and Download (Range resume, SHA-256) / Use / Delete, toggles, Globe-key "Set to Do Nothing" with on-disk backup and Restore.
- Dev hooks: `KESTREL_OPEN=voice-hud[:transcribing]`, `KESTREL_OPEN=voice-file:<16-bit wav>`; examples `speech_file`, `mic_probe` in kestrel-platform.
- Measured (M2, macOS 27.0.1): Apple engine 0.60 s cold / 0.08 s warm (1.4 s clip), 0.30 / 0.22 s (8.5 s clip); full app pipeline on a 48 kHz stereo file 0.26–0.34 s for 4.1 s audio. whisper tiny.en: 8 s first (Metal compile) / 117 ms warm. Release binary 5,046,576 B (+206,816 B for voice vs. a no-voice build). Footprint: idle 11 MB (0.10 s CPU in 30 s), 25 MB peak while transcribing, 17–19 MB after. Mic first buffer 177 ms.
- Not verified end-to-end: the fn tap and the synthetic paste (the dev terminal has no Accessibility); SpeechAnalyzer permission behaviour inside a signed `.app`; the legacy macOS < 26 path. Toggle-mode Esc only via the HUD keycap.
### Phase 5 — Polish & ship
- Launch at login (SMAppService), permissions onboarding flow, bundle script, signing/notarization, CI with Xcode (precompiled shaders), memory/CPU regression check in CI.

### Phase 6 — Launcher (future, Raycast-like)
- ⌥Space command palette over `CommandSource`s (module commands, apps, files), out-of-process manifest extensions (ADR-0010 research), macOS "toolbar" style surface. Needs designs first.

### Phase 7 — Windows/Linux (future)
- Implement `kestrel-platform` traits for Windows (RegisterHotKey, SetThreadExecutionState, Windows.Graphics.Capture, Windows.Media.Ocr, tray-icon) and Linux.

## Parallelisation
Phases 2–4 touch disjoint crates (`kestrel-mod-*` + their platform submodules) and can be built by parallel agents in separate worktrees once Phase 1's traits and UI components are stable.
