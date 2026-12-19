# 0001. Native Rust + GPUI UI, no webview

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
Kestrel is a menu-bar utility that is resident 24/7. The user's explicit goals: "build on rust and gpui, no browser", "aimed for low resource usage", "faster and less resource-intensive, using less RAM, system CPU". Design targets shown in the Stitch screens: ~11 MB resident, ~0.2% CPU, "0 background webviews", "120 Hz ProMotion" (see `design/stitch/renders/QuipBarSettingsGeneral.png`). A resident app pays its idle cost all day, so baseline RAM/CPU matter more than peak.

## Decision
Build the UI in Rust with GPUI (Zed's GPU-accelerated, Metal-backed UI framework). No embedded browser engine, no WebView, no JS runtime.

## Alternatives considered

### Option A — Tauri (system WebView + Rust backend)
- **What:** Rust core, HTML/CSS UI rendered in WKWebView.
- **Pros:** Stitch designs are already HTML/Tailwind; fast UI iteration; mature tray/hotkey plugins.
- **Cons:** Every WKWebView spawns WebContent/GPU/Networking helper processes; a single webview window typically costs tens of MB across processes even when idle.
- **Why not:** Violates the user's "no browser" requirement and the RAM target.

### Option B — Electron
- **What:** Bundled Chromium + Node.
- **Pros:** Largest ecosystem.
- **Cons:** 100+ MB bundle, 100+ MB RSS baseline.
- **Why not:** Exactly what the user is replacing.

### Option C — Swift/SwiftUI (native Apple)
- **What:** Write the app in Swift with AppKit/SwiftUI.
- **Pros:** First-class access to every Apple API (SpeechAnalyzer, VisionKit, ScreenCaptureKit) with no FFI; small binaries.
- **Cons:** macOS-only; no path to Windows/Linux; not Rust.
- **Why not:** User chose Rust + GPUI and wants future Windows/Linux support (ADR-0004).

### Option D — Other Rust GUI toolkits (egui, iced, Slint, Dioxus native)
- **What:** Pure-Rust immediate/retained-mode GUIs.
- **Pros:** Cross-platform; some are small.
- **Cons:** egui redraws per input frame and has a non-native feel; iced/Slint have weaker macOS-native window kinds (panels, vibrancy) and text rendering; none is proven in a shipped high-polish macOS app at Zed's level.
- **Why not:** User chose GPUI explicitly; GPUI renders only on `notify`, uses Metal directly, and has native-quality text via CoreText.

## Consequences
- Good: no helper processes; GPU-rendered UI; same language for UI and system code.
- Bad / tradeoffs: GPUI is pre-1.0 with breaking API changes; ecosystem of components is small; Stitch HTML must be re-implemented as GPUI elements by hand.
- Risks: GPUI dependency pinning and upgrade churn (see the GPUI dependency ADR produced from `docs/research/01-ui-shell.md`).

## Revisit when
- Idle RSS of the GPUI shell exceeds 40 MB after optimisation.
- GPUI stops being published/maintained outside Zed or its Windows/Linux backends are dropped.

## Sources
- User request (2026-12-19 conversation).
- Stitch design system: `design/stitch/DESIGN.md`.
