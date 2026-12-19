# 06 — Architecture, modularity, runtime, build/size/perf, packaging

Research date: 2026-12-19. Host: macOS 27.0.1 (26A434), Apple M2 (8 cores, 8 GB RAM), rustc/cargo 1.100.0, Command Line Tools only (no Xcode, so no `metal` compiler).

**Legend.** **[MEASURED]** means I ran it on this machine. Probe sources are in `/tmp/kestrel-probe` and `/tmp/sizetest`; the main probe is reproduced in Appendix A. **[SOURCE]** means I read it in the crate source, on crates.io, on GitHub or in Apple's docs, with the date I saw it. **[ESTIMATE]** means it is my judgement and was not measured.

## Versions seen (live, 2026-12-19)

| Item | Version / state | Date |
|---|---|---|
| `gpui` (crates.io) | **0.3.0** | released 2026-12-09 |
| `gpui_platform`, `gpui_platform_macos`, `gpui_platform_apple` | 0.3.0 (exact `=0.3.0` pins between them) | 2026-12-09 |
| GPUI repo `zed-industries/gpui` (GPUI now lives in its own repo, split from Zed) | latest commit `b3503fcd91` "gpui_platform_windows: Avoid logging stale monitor handles…" | 2026-12-19 12:19 UTC |
| GPUI precompiled Metal shader releases (`shaders-metal-d745e2f8fb7d`) | for the unreleased `gpui_renderer_metal` crate on `main` | 2026-12-18 |
| `gpui-component` | 1.0.0 | 2026-12-14 |
| `objc2` / `objc2-app-kit` / `objc2-foundation` | 0.6.5 / 0.3.2 / 0.3.2 | 2026-10-05 / 2025-10-04 |
| `log` | 0.4.35 | 2026-10-30 |
| `tracing` | 0.1.45 | 2026-12-14 |
| `sysinfo` | 0.40.5 | 2026-11-30 |
| `mimalloc` | 0.1.52 | 2026-05-22 |
| `wasmtime` / `wasmi` | 51.0.2 / 2.0.6 | 2026-12-17 / 2026-12-11 |
| `cargo-bundle` | 0.12.0 | 2026-09-20 |
| `cargo-packager` | 0.11.8 (the repo is active, but this is the last release) | 2025-11-27 |
| Sparkle | 2.11.0 | 2026-12-13 |
| `ed25519-dalek` / `minisign-verify` | 3.0.0 / 0.3.2 | 2026-07-06 / 2026-12-10 |
| `global-hotkey` | 0.11.0 | 2026-12-03 |

---

## Summary table

| # | Question | Recommendation | Key evidence |
|---|---|---|---|
| 1 | Layout | **Cargo workspace.** Crates: `kestrel-core` (pure Rust, no GPUI), `kestrel-ui` (theme/components), `kestrel-platform` (traits + `cfg` impls, one crate), `kestrel-mod-*` (one per module), `kestrel-app` (binary). Each module sits behind a cargo feature in `kestrel-app`. | [MEASURED] Clean dev build 43 s. Touching the leaf crate rebuilds in 3.5 s, mostly linking. GPUI dominates compile time, so splitting our own code is cheap and keeps leaf rebuilds small. |
| 2 | Module system | Static registration. A `Module` trait plus `ModuleRegistry: gpui::Global`, filled by a `#[cfg(feature)]` list in `kestrel-app`. A `SearchProvider` trait and a unified `FeedItem`. Dynamic extensions come later, as out-of-process (JSON-RPC) or `wasmi`, never `wasmtime`, in core. | [MEASURED] Minimal `wasmtime` (cranelift+runtime) adds **3.0 MB** and 73 crates. `wasmi` adds **~0.8 MB** and 16 crates. |
| 3 | Concurrency | **No tokio.** Use `cx.spawn` (main thread), `cx.background_spawn` (worker pool), `background_executor().timer()`. Bridge Obj-C callbacks with `futures::channel::mpsc`, consumed by one `cx.spawn` loop. This is GPUI's own pattern. Run the event tap and notifications on the main CFRunLoop, with no thread per module. | [SOURCE] `gpui_platform_apple/src/process_info.rs` bridges NSNotificationCenter exactly this way. `AppContext::background_spawn` is in `gpui.rs:238`. `ForegroundExecutor::to_send()` returns a `SendForegroundExecutor` for cross-thread hops. |
| 4 | Idle discipline | GPUI draws only when something is dirty, and its display link pauses after an idle tick. **Destroy the popover on dismiss (do not keep it hidden).** Reopening costs 14–28 ms and saves ~9 MB. Open the settings window on demand and destroy it on close. | [MEASURED] Footprint: 10.9 MB idle with no window, 28 MB with the popover open, 18.5–19 MB after closing it. Hidden-but-alive stays at 27 MB. Idle CPU is ~0.04% at ~1 wakeup/s. Warm start to status item: **66–98 ms**. |
| 5 | Build profile | `opt-level="z"` (or `"s"`), `lto="fat"`, `codegen-units=1`, `panic="abort"`, `strip=true`, `debug=0`. Hot crates can be overridden to opt 3. Keep the system allocator. `gpui_platform` with `default-features=false, features=["font-kit"]` (font-kit is **required for text**). | [MEASURED] Stripped probe size: z = **3.68 MB**, s = 4.53 MB, opt3+fat = 5.45 MB, thin = 6.80 MB, default release (no LTO) = 10.99 MB. No runtime difference measured. mimalloc adds +105 KB and **+0.5–1 MB** footprint, so skip it. Deps: **263 crates** (macOS, normal). |
| 6 | Logging / metrics | `log` (already in GPUI's tree, so it costs 0 crates) with a ~15-line stderr/file logger. os_log via FFI is optional. Self-metrics via `proc_pid_rusage` FFI (~25 LOC, already written in the probe). Not `sysinfo`, not `tracing`. | [MEASURED] `log` adds +48 B. `tracing`+`tracing-subscriber` add +83 KB and 15 crates. `sysinfo` adds +34 KB and 7 crates (and does more work). |
| 7 | Packaging | A ~60-line `scripts/bundle.sh` (Info.plist, codesign, notarytool, stapler). Sign dev builds with a **stable Apple Development or self-signed identity** (never ad-hoc) so TCC grants survive rebuilds. **arm64-only, floor macOS 14.0.** SpeechAnalyzer (26) and other newer APIs are gated at runtime. | [SOURCE] Apple docs: `SCScreenshotManager` 14.0, `SMAppService` 13.0, `SpeechAnalyzer` 26.0, `captureImage(in:)` 15.2, `captureScreenshot(rect:…)` 26.0. GPUI itself targets macOS 12+. |
| 8 | Auto-update | **Defer.** For v1 use a "check for updates" link (GitHub releases API, version compare). Later, a hand-rolled updater (minisign or ed25519 verification, ~250 LOC) rather than Sparkle. | [MEASURED] Sparkle 2.11.0 framework is **3.0 MB** on disk (universal) and adds XPC services and Obj-C. `ed25519-dalek` adds +17 KB. `minisign-verify` is about the same size. |
| 9 | Testing | `kestrel-core` is pure, `#[test]`-able logic. Platform traits get in-memory fakes. GPUI `TestAppContext` (`#[gpui::test]`, `run_until_parked`, `simulate_keystrokes`, `dispatch_action`) needs the `test-support` feature in dev-deps only. | [SOURCE] `gpui/src/app/test_context.rs` |
| 10 | Cross-platform | One `kestrel-platform` crate with `pub trait`s and `#[cfg(target_os)] mod macos/windows/linux`, re-exporting `Platform::new()`. Modules depend only on the traits. | Mirrors how GPUI organizes `gpui_platform` → `gpui_platform_{macos,windows,linux}` [SOURCE]. |

**Important finding.** With `gpui_platform = { default-features = false }`, macOS gets a **`NoopTextSystem` and renders no text**: `gpui_platform_macos/src/platform.rs:223-233` logs "compiled without the `font-kit` feature, so no text will be rendered." Always enable `features = ["font-kit"]`. On macOS this is the CoreText-backed text system; the name is historical.

**Second gotcha.** `gpui_platform_apple` 0.3.0's `build.rs` runs `xcrun metal`. That needs **full Xcode with the Metal toolchain**, and Command Line Tools alone fail ("unable to find utility metal"). The alternatives are the `runtime_shaders` feature, which compiles the shader source at the first window open (measured 450–880 ms on a cold shader cache, 55–80 ms warm), or the `GPUI_SHADERS_DIR` mechanism on GPUI `main`, which takes precompiled shaders from the `shaders-metal-*` GitHub releases. **Ship release builds with precompiled shaders** (Xcode on CI). Use `runtime_shaders` only on dev machines without Xcode.

---

## 1. Workspace layout

### Recommended: a Cargo workspace with ~5 fixed crates plus one crate per module

```
aio-toolbar/
├─ Cargo.toml                 # [workspace], [workspace.dependencies], [profile.*]
├─ crates/
│  ├─ kestrel-core/           # pure Rust: models, settings schema, ring buffers, fuzzy search, FeedItem
│  │                          # deps: serde (+ serde_json, already in gpui's tree). NO gpui, NO objc2.
│  ├─ kestrel-ui/             # theme tokens (DESIGN.md → Rust consts), Theme: Global, components:
│  │                          # Card, Keycap, SegmentedTabs, SearchField, Row, Toggle. deps: gpui
│  ├─ kestrel-platform/       # traits (Pasteboard, HotkeyService, EventTap, PowerAssertion, ScreenCapture,
│  │                          # LoginItem, Permissions, Metrics) + #[cfg(target_os)] impls + fakes (feature "fake")
│  ├─ kestrel-module-api/     # Module, SearchProvider, FeedSource traits, ModuleRegistry, ModuleCx
│  │                          # deps: gpui, kestrel-core, kestrel-ui, kestrel-platform
│  ├─ kestrel-mod-clipboard/
│  ├─ kestrel-mod-capture/    # screenshot + annotate + OCR
│  ├─ kestrel-mod-voice/
│  ├─ kestrel-mod-awake/
│  └─ kestrel-app/            # binary: main(), status item, popover/settings windows, registry wiring
│                             # [features] default = ["clipboard","capture","voice","awake"]
└─ scripts/bundle.sh
```

Why this shape:

- **Compile time [MEASURED].** A clean dev build of a GPUI 0.3 app on the M2 took 43 s, and clean release builds took 59–122 s depending on LTO. After an edit, cargo recompiles only the changed crate and its dependents. Touching the binary crate cost **3.49 s**, mostly linking a 52 MB debug binary. In a workspace, editing `kestrel-mod-voice` recompiles that crate plus `kestrel-app`. In a single crate, any edit recompiles the whole app crate as one unit. That difference grows with code size, but GPUI dominates clean builds either way.
- **Boundaries enforced by the compiler.** `kestrel-core` cannot accidentally import GPUI or AppKit, so it stays unit-testable and portable. Modules cannot reach into each other; they only see `kestrel-module-api`.
- **Excluding modules.** `cargo build -p kestrel-app --no-default-features --features clipboard,awake` produces a binary without the voice and capture code or their deps (whisper/OCR/Vision bindings). Feature flags work at the crate-dependency level (`optional = true`), which is the clean way. `#[cfg]` sprinkled inside one crate is error-prone.
- **"Adding a module = one folder + one registration line"** maps directly to `crates/kestrel-mod-foo` plus one line in `kestrel-app/src/modules.rs` (sketch below).
- **One `kestrel-platform` crate rather than `-platform` plus `-platform-macos`.** At this size, a single crate with `#[cfg(target_os)]` submodules is simpler, because target-specific deps are already gated by `[target.'cfg(...)'.dependencies]`. Split it once the Windows/Linux impls exist and you want per-OS CI isolation; GPUI itself made that split (see §10).

### Alternatives considered

| Option | Pros | Cons | Why not |
|---|---|---|---|
| Single crate, `mod clipboard;` etc. | Simplest, one `Cargo.toml` | Every edit recompiles the whole app crate. Boundaries are convention only. Feature gating means `#[cfg(feature)]` on every `mod` and `use`. Core can't easily be tested without GPUI. | Fails the "modular" and "pure-testable core" goals |
| Crate per component (`kestrel-ui-button`, …) | Max parallelism | Too many tiny crates: `Cargo.toml` churn, and generic code still monomorphises in the leaf | Over-split. ~10 crates is the sweet spot |
| Dynamic libs (`cdylib` modules) | Runtime load | No stable Rust ABI, each dylib duplicates `std` and GPUI, and code signing gets harder | Defeats the size and RAM goals |

### Workspace `Cargo.toml` sketch

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
edition = "2024"
rust-version = "1.100"
version = "0.1.0"

[workspace.dependencies]
gpui          = { version = "=0.3.0", default-features = false }
gpui_platform = { version = "=0.3.0", default-features = false, features = ["font-kit"] }
objc2            = "0.6"
objc2-foundation = { version = "0.3.2", default-features = false, features = ["std"] }
objc2-app-kit    = { version = "0.3.2", default-features = false, features = ["std"] }
block2  = "0.6"
futures = "0.3"          # already pulled in by gpui
log     = "0.4"          # already pulled in by gpui
serde   = { version = "1", features = ["derive"] }   # already pulled in by gpui
serde_json = "1"         # already pulled in by gpui
anyhow  = "1"            # already pulled in by gpui

kestrel-core       = { path = "crates/kestrel-core" }
kestrel-ui         = { path = "crates/kestrel-ui" }
kestrel-platform   = { path = "crates/kestrel-platform" }
kestrel-module-api = { path = "crates/kestrel-module-api" }
kestrel-mod-clipboard = { path = "crates/kestrel-mod-clipboard" }
kestrel-mod-capture   = { path = "crates/kestrel-mod-capture" }
kestrel-mod-voice     = { path = "crates/kestrel-mod-voice" }
kestrel-mod-awake     = { path = "crates/kestrel-mod-awake" }

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

# ---- profiles: see §5 ----
[profile.dev]
debug = "line-tables-only"     # faster links, smaller target/
[profile.dev.package."*"]
opt-level = 1                  # GPUI is noticeably slow at opt 0; deps compile once

[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
debug = 0
incremental = false

# opt-in hot paths (example; enable when profiling shows need)
# [profile.release.package.kestrel-mod-capture]
# opt-level = 3

[profile.profiling]            # for Instruments / cargo-bloat
inherits = "release"
strip = false
debug = "line-tables-only"
```

`crates/kestrel-app/Cargo.toml`:

```toml
[package]
name = "kestrel-app"
edition.workspace = true
version.workspace = true

[[bin]]
name = "kestrel"
path = "src/main.rs"

[features]
default   = ["clipboard", "capture", "voice", "awake"]
clipboard = ["dep:kestrel-mod-clipboard"]
capture   = ["dep:kestrel-mod-capture"]
voice     = ["dep:kestrel-mod-voice"]
awake     = ["dep:kestrel-mod-awake"]
dev-shaders = ["gpui_platform/runtime_shaders"]   # for machines without Xcode Metal toolchain

[dependencies]
gpui.workspace = true
gpui_platform.workspace = true
kestrel-core.workspace = true
kestrel-ui.workspace = true
kestrel-platform.workspace = true
kestrel-module-api.workspace = true
kestrel-mod-clipboard = { workspace = true, optional = true }
kestrel-mod-capture   = { workspace = true, optional = true }
kestrel-mod-voice     = { workspace = true, optional = true }
kestrel-mod-awake     = { workspace = true, optional = true }
log.workspace = true
```

---

## 2. Module system

### Recommended: static registration plus a `ModuleRegistry` global

**GPUI concepts used [SOURCE: gpui 0.3.0].**
- `trait Global: 'static {}` is a marker. `cx.set_global(T)`, `cx.global::<T>()`, `cx.update_global`, `cx.observe_global::<T>(…)`.
- `Entity<T>` is created with `cx.new(|cx| T)`. `cx.notify()` marks views dirty. `cx.observe(&entity, …)` and `cx.subscribe(&entity, …)` work with `EventEmitter<E>`.
- `actions!(namespace, [A, B])`, `cx.on_action(...)`, and `cx.bind_keys([KeyBinding::new("cmd-k", A, Some("Popover"))])`. **GPUI keybindings only fire while a GPUI window has focus.** Global hotkeys (⌥Space, ⌘⇧V, hold fn) must come from `kestrel-platform` (Carbon `RegisterEventHotKey` or a CGEventTap) and then be dispatched as GPUI actions.

```rust
// crates/kestrel-module-api/src/lib.rs
use gpui::{AnyView, App, Global, SharedString, Task, Window, KeyBinding};
use kestrel_core::{FeedItem, SearchHit, Query};
use std::{rc::Rc, time::SystemTime};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ModuleId(pub &'static str);          // "clipboard", "capture", ...

pub enum IconName { Mic, Capture, Coffee, Clipboard, Custom(&'static str) } // maps to embedded SVGs in kestrel-ui

/// A command visible in the palette and bindable to a global hotkey.
pub struct CommandSpec {
    pub id: &'static str,                        // "clipboard.paste_latest"
    pub title: SharedString,                     // "Paste Latest"
    pub keywords: &'static [&'static str],
    pub default_global_hotkey: Option<&'static str>, // "cmd-shift-v" (platform hotkey service)
    pub run: Rc<dyn Fn(&mut App)>,
}

/// Static metadata + factory. Zero cost until `init` is called.
pub trait Module: 'static {
    fn id(&self) -> ModuleId;
    fn name(&self) -> SharedString;
    fn icon(&self) -> IconName;

    /// Called once at startup. MUST be cheap (<1 ms): register actions, settings defaults,
    /// in-window key bindings. No I/O, no permissions prompts.
    fn init(&self, cx: &mut App);

    /// Module enabled by user (or at launch if enabled). Start observers/timers here.
    fn activate(&self, cx: &mut App) -> anyhow::Result<()>;
    /// Module disabled or system sleep / low-power: stop timers, release resources.
    fn suspend(&self, cx: &mut App);

    /// Popover "command deck" card (the 2×2 grid). Built only while popover is open.
    fn card(&self, window: &mut Window, cx: &mut App) -> Option<AnyView>;
    /// Settings pane (one per module). Built only when settings window is open.
    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> Option<AnyView>;

    fn commands(&self) -> Vec<CommandSpec> { Vec::new() }
    fn search_provider(&self, _cx: &App) -> Option<Rc<dyn SearchProvider>> { None }
    fn feed_source(&self, _cx: &App) -> Option<Rc<dyn FeedSource>> { None }
}

/// Unified search ("Search clips, voice, shots, or run command…").
pub trait SearchProvider {
    fn id(&self) -> ModuleId;
    /// Synchronous, in-memory, must return within ~2 ms for typing latency;
    /// providers needing I/O keep an in-memory index updated in background.
    fn search(&self, q: &Query, limit: usize, cx: &App) -> Vec<SearchHit>;
    /// Activate a hit (paste clip, open shot, run command).
    fn activate(&self, hit: &SearchHit, window: &mut Window, cx: &mut App);
}

/// Mixed "recent items" feed.
pub trait FeedSource {
    fn id(&self) -> ModuleId;
    fn recent(&self, since: Option<SystemTime>, limit: usize, cx: &App) -> Vec<FeedItem>;
}

#[derive(Default)]
pub struct ModuleRegistry {
    modules: Vec<Box<dyn Module>>,
    enabled: Vec<ModuleId>,
}
impl Global for ModuleRegistry {}

impl ModuleRegistry {
    pub fn register(&mut self, m: impl Module) { self.modules.push(Box::new(m)); }
    pub fn iter(&self) -> impl Iterator<Item = &dyn Module> { self.modules.iter().map(|m| &**m) }
    pub fn get(&self, id: ModuleId) -> Option<&dyn Module> { self.iter().find(|m| m.id() == id) }
}
```

```rust
// crates/kestrel-core/src/feed.rs — pure data, no GPUI
#[derive(Clone, Debug, PartialEq)]
pub enum FeedKind { Clip, Voice, Shot, Command, Other(&'static str) }

#[derive(Clone, Debug)]
pub struct FeedItem {
    pub module: &'static str,        // "clipboard"
    pub key: u64,                    // module-local stable id
    pub kind: FeedKind,
    pub title: String,               // "SQL Active Users Query"
    pub subtitle: String,            // "SELECT id, email FROM users…" / "1280×720 · Annotated · 240 KB"
    pub at: std::time::SystemTime,
    pub pinned: bool,
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub module: &'static str,
    pub key: u64,
    pub kind: FeedKind,
    pub title: String,
    pub subtitle: String,
    pub score: f32,                  // provider-normalised to 0..=1
    pub match_ranges: Vec<std::ops::Range<usize>>, // for highlight
}

pub struct Query { pub text: String, pub kinds: Option<Vec<FeedKind>> } // "All / Clips / Voice / Shots" tabs

/// Merge provider results: normalised score + small recency bonus + kind boost.
pub fn merge(mut hits: Vec<SearchHit>, now: std::time::SystemTime, limit: usize) -> Vec<SearchHit> {
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(limit);
    let _ = now; hits
}
```

```rust
// crates/kestrel-app/src/modules.rs — the ONLY place a new module is registered
use kestrel_module_api::ModuleRegistry;

pub fn register_all(reg: &mut ModuleRegistry) {
    #[cfg(feature = "voice")]     reg.register(kestrel_mod_voice::VoiceModule::default());
    #[cfg(feature = "capture")]   reg.register(kestrel_mod_capture::CaptureModule::default());
    #[cfg(feature = "awake")]     reg.register(kestrel_mod_awake::AwakeModule::default());
    #[cfg(feature = "clipboard")] reg.register(kestrel_mod_clipboard::ClipboardModule::default());
}

// main.rs
fn main() {
    gpui_platform::application().run(|cx| {
        cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
        kestrel_ui::init(cx);                         // Theme global, fonts
        let mut reg = kestrel_module_api::ModuleRegistry::default();
        modules::register_all(&mut reg);
        for m in reg.iter() { m.init(cx); }
        cx.set_global(reg);
        status_item::install(cx);                     // NSStatusItem → toggles popover
        // activate enabled modules after first runloop turn, off the cold-start path:
        cx.spawn(async |cx| { cx.update(|cx| activate_enabled(cx)); }).detach();
    });
}
```

Module state inside a module crate is an `Entity<ClipboardStore>`, held by a small `Global` newtype, so the card view, settings pane and search provider share it:

```rust
pub struct ClipboardState(pub gpui::Entity<ClipboardStore>);
impl gpui::Global for ClipboardState {}
// card view: cx.observe(&store, |_, _, cx| cx.notify()) → re-render only when the store changes.
```

Search wiring: the popover's search field calls `registry.iter().filter_map(search_provider)`, then `provider.search(q, 20, cx)` for each, then `kestrel_core::merge`. Every provider searches an in-memory index (clipboard ring, voice transcript list, shot metadata, command titles), so this runs synchronously on the main thread under a ~2 ms budget. If it gets heavier, move scoring to `cx.background_spawn` over a snapshot (`Arc<[Item]>`) and drop stale results by generation counter.

### Alternatives considered (dynamic extensions, future command palette)

| Option | Size / deps [MEASURED unless noted] | Pros | Cons |
|---|---|---|---|
| **Static modules (recommended now)** | 0 | Fastest, smallest, type-safe | Requires a rebuild to add modules |
| `inventory`-style auto-registration (`inventory` 0.3 is **already in GPUI's tree**) | 0 extra crates | No central list | Hidden linker-section magic, and it interacts with feature flags and LTO in surprising ways. An explicit list is clearer for ~5–10 modules. |
| Raycast-style **out-of-process extensions** (an executable or script speaking JSON-RPC over stdio, manifest-declared commands, results rendered by Kestrel's own list UI) | 0 in core (`serde_json` already present) | Any language, crash-isolated, no RAM unless running, no runtime in the binary | Process spawn latency (~5–20 ms [ESTIMATE]), sandboxing is up to the OS |
| `wasmi` 2.0.6 interpreter | **+0.80 MB**, 16 crates (z+fat LTO, hello-wasm host) | In-process, sandboxed, small | Slower (interpreted), and an extension API/WIT must be designed |
| `wasmtime` 51 (`cranelift`, `runtime`, `std` only) | **+3.0 MB**, 73 crates, +71 s clean build | Fast JIT, component model | Large, and the JIT needs the `allow-jit` entitlement under hardened runtime. Defaults (wat, cache, component-model) add more. |
| `extism` 1.42 | wraps wasmtime, so ≥ wasmtime | Ready-made plugin PDK | Same size issue |
| `rquickjs` 0.15 / `mlua` 0.12 | not measured; QuickJS ~1 MB and Lua ~0.3 MB C code [ESTIMATE] | JS/Lua scripting matches the Raycast DX | C build dependency, and JS needs an API surface |

**Recommendation for later:** design the command palette around a `CommandSource` trait (same shape as `SearchProvider`). Make the first dynamic source **out-of-process manifest extensions**, which add zero binary size. Revisit `wasmi` if in-process sandboxing is needed.

---

## 3. Concurrency

### Recommended: GPUI's executors only (no tokio or async-std)

API **[SOURCE: gpui 0.3.0]**:
- `App::spawn(async move |cx: &mut AsyncApp| …) -> Task<R>` runs on the **main thread** (`app.rs:2712`). `Context<T>::spawn(async move |this: WeakEntity<T>, cx| …)` and `spawn_in(window, …)` exist for views.
- `AppContext::background_spawn(fut: impl Future + Send) -> Task<R>` runs on GPUI's background thread pool (`gpui.rs:238`).
- `cx.background_executor().timer(Duration) -> Task<()>` (`executor.rs:200`).
- `ForegroundExecutor::spawn_when_idle(timeout, fut)` runs low-priority main-thread work during idle time, for example warming the search index.
- `ForegroundExecutor::to_send() -> SendForegroundExecutor` lets another thread submit `Send` futures onto the main thread (`executor.rs:37,318`).
- A `Task` is cancelled on drop. Keep it in the owning entity or call `.detach()`.

Why no tokio: GPUI already runs `async-task` executors on GCD (`AppleDispatcher`). Tokio would add a second thread pool (≈ ncpu idle threads, each with its own stack), ~30+ crates and ~300–600 KB [ESTIMATE], and cross-runtime wakeups. HTTP (model downloads, update checks) can use `gpui_http_client` (already in the tree) with a small blocking client on `background_spawn`, or `NSURLSession` via objc2. Neither needs tokio.

**Bridging Obj-C callbacks with no thread per module.** GPUI's main thread runs the NSApplication run loop, so anything that can attach to the **main CFRunLoop or main dispatch queue** costs no extra threads:

| Source | Mechanism | Thread |
|---|---|---|
| NSNotificationCenter / NSWorkspace notifications (sleep/wake, app activation, screen params) | `addObserverForName:object:queue:usingBlock:` → block sends into `futures::channel::mpsc::unbounded` → one `cx.spawn` loop drains it | main. This is exactly how GPUI does thermal/power observers (`gpui_platform_apple/src/process_info.rs`) |
| CGEventTap (hold fn, global hotkeys fallback) | `CGEventTapCreate` → `CFMachPortCreateRunLoopSource` → `CFRunLoopAddSource(CFRunLoopGetMain(), …, kCFRunLoopCommonModes)` | main. The callback must be fast and only enqueue. Re-enable on `kCGEventTapDisabledByTimeout`. |
| Carbon `RegisterEventHotKey` (⌥Space, ⌘⇧V) | event handler on the application event target | main |
| Pasteboard changes (no change notification exists) | GPUI timer loop on main thread reading `NSPasteboard.changeCount` (cheap integer read, no content access) | main |
| ScreenCaptureKit / SpeechAnalyzer completion handlers | completion block → `SendForegroundExecutor::spawn` or `mpsc` → entity update | system queue → main |
| Audio capture (AVAudioEngine tap) | Apple's realtime thread. Copy into a lock-free ring and wake the consumer with `mpsc` | Apple's audio thread (unavoidable) plus `background_spawn` for inference |

```rust
// kestrel-platform/src/macos/notify.rs — generic NSNotification → GPUI bridge
use futures::{StreamExt, channel::mpsc};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSNotificationName};
use block2::RcBlock;

pub struct Observer { center: objc2::rc::Retained<NSNotificationCenter>,
                      token: objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
                      _task: gpui::Task<()> }
impl Drop for Observer { fn drop(&mut self) { unsafe { self.center.removeObserver(&self.token) } } }

pub fn observe(center: objc2::rc::Retained<NSNotificationCenter>, name: &NSNotificationName,
               cx: &mut gpui::App, mut on_fire: impl FnMut(&mut gpui::App) + 'static) -> Observer {
    let (tx, mut rx) = mpsc::unbounded::<()>();
    let block = RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| { let _ = tx.unbounded_send(()); });
    let token = unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
    let _task = cx.spawn(async move |cx| { while rx.next().await.is_some() { cx.update(|cx| on_fire(cx)); } });
    Observer { center, token, _task }
}
```

```rust
// Pasteboard poll — adaptive, one main-thread timer, no thread
pub fn start_pasteboard_watch(cx: &mut gpui::App, store: gpui::WeakEntity<ClipboardStore>) -> gpui::Task<()> {
    cx.spawn(async move |cx| {
        let pb = kestrel_platform::pasteboard();
        let mut last = pb.change_count();
        let mut idle_ticks = 0u32;
        loop {
            // 250 ms after recent activity, back off to 1 s when nothing changes for ~30 s
            let ms = if idle_ticks < 120 { 250 } else { 1000 };
            cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
            let now = pb.change_count();
            if now == last { idle_ticks += 1; continue; }
            last = now; idle_ticks = 0;
            let Some(item) = pb.read_current() else { continue };
            if store.update(cx, |s, cx| { s.push(item); cx.notify(); }).is_err() { break; }
        }
    })
}
```

GPUI timers vs `dispatch_after` / NSTimer: use GPUI timers. They run on the same scheduler and are cancelled by dropping the `Task`, so no manual invalidation. Apple's timer coalescing still applies because GPUI's Apple dispatcher sits on GCD. For Keep Awake no timer is needed at all: hold an `IOPMAssertionCreateWithName` handle and release it on a single timer for the "15m / 1h" presets.

### Alternatives considered

| Option | Why not |
|---|---|
| tokio (`rt-multi-thread`) | Duplicate thread pool, ~30+ crates, idle threads, and nothing in scope needs it |
| `smol` / `async-std` | `smol` is only an optional GPUI dep (for hot-reload). It would still be a second reactor. |
| Thread per module with blocking loops | Each thread is ~0.5 MB of stack reservation plus wakeups, and violates the ~0% idle CPU goal |

---

## 4. Idle CPU/RAM discipline in GPUI

### Evidence that GPUI does not redraw continuously

- **[SOURCE]** `WindowInvalidator` (gpui `window.rs:134-233`) holds `dirty` and `dirty_views`. It wakes the platform only when the window **becomes** dirty (via `cx.notify()`, input or animation).
- **[SOURCE]** `gpui_platform_apple/src/display_link.rs:204`: "The link pauses after any tick in which GPUI neither presented nor asked for another frame, so an idle window receives no callbacks." macOS 14+ uses a per-view `CADisplayLink`; older systems use a shared `CVDisplayLink`.
- **[SOURCE]** `WindowOptions` has `inactive_frame_interval`, `low_power_frame_interval` and `thermal_frame_interval` to throttle animation when inactive or in low-power mode.

### Measurements [MEASURED]

Setup: probe app, `gpui`/`gpui_platform` 0.3.0 with `font-kit`+`runtime_shaders`, `opt-level=z`, fat LTO, `ActivationPolicy::Accessory`, an NSStatusItem, and a 420×560 `WindowKind::PopUp` with 12 bordered text rows (the popover shape). Metrics come from `proc_pid_rusage` (`ri_phys_footprint` is the number Activity Monitor's "Memory" column shows, `ri_resident_size` is RSS). Runs were repeated 2–3×, warm.

| State | phys_footprint | RSS | Notes |
|---|---|---|---|
| `main()` entry | 2.2 MB | 7.8 MB | |
| after `application()` (NSApp, Metal-less platform init, CoreText) | 6.0 MB | 21.7 MB | 42–60 ms after main (warm). First run after a new build: 106–216 ms (code-signature and dyld caches) |
| status item visible | **9.0–9.3 MB** | 39 MB | **66–98 ms after main** (warm), under the 150 ms goal |
| idle, never opened a window (3–30 s) | **10.7–11.1 MB** | 30–42 MB | |
| popover open (first open) | 26–28.5 MB | 75–78 MB | first open **55–80 ms** warm. **450–880 ms** on a cold Metal shader cache with `runtime_shaders` |
| popover open, idle 3–30 s | 27–29.7 MB | 24–78 MB | |
| popover **closed (window destroyed)** | **18.0–19.3 MB** | 27–75 MB | the per-window renderer, CAMetalLayer and drawables are freed |
| reopen after close | 26.8–28.5 MB | | **11–28 ms** |
| popover **hidden** (`orderOut:`, kept alive) | 26.3–27.0 MB | 48–63 MB | reopen `orderFrontRegardless` takes 0.4–1.5 ms |
| mimalloc instead of system malloc | +0.5–1.0 MB in every state | | |

Idle CPU and wakeups:

| State (30 s window) | CPU time | Wakeups (pkg_idle + interrupt) |
|---|---|---|
| status item only, no window | ~31 ms / 31 s ≈ **0.1%** (includes launch tail) | ~37 (≈1.2/s) |
| popover open, idle | 45 ms / 30 s ≈ **0.15%** | ~43 (≈1.4/s) |
| after close | 12 ms / 31 s ≈ **0.04%** | ~30 (≈1/s) |

So GPUI meets the ~0% idle goal, though about 1 wakeup per second remains. The likely sources are GPUI's scheduler/hang-monitor housekeeping or AppKit itself. Profile with `sudo powermetrics --samplers tasks --show-process-energy` or Instruments' "Energy Log" before adding a pasteboard poll, which adds 1–4 wakeups/s.

**RSS vs footprint.** RSS of 40–78 MB is dominated by **shared** system framework pages (AppKit, Metal, CoreText) that other apps also map. The design's "11 MB" and "11.4 MB RAM" match **phys_footprint**, which is what Activity Monitor and Xcode's memory gauge show. **Define the "< 25 MB idle" budget as phys_footprint with the popover closed.** By that definition the probe is at 10.9 MB before any window has been opened and 19 MB after.

**Where the memory goes.**
- Per window: a CAMetalLayer with `maximumDrawableCount = 3` [SOURCE `metal_renderer.rs`]. Each drawable at 2× scale is 840×1120×4 B ≈ 3.6 MB. With the instance buffers and atlas textures, that matches the ~8–9 MB freed on close.
- The baseline rise from 10.9 to 18.5 MB after the first window persists. It is the Metal device and pipelines, font caches, glyph caches and allocator high-water mark.
- Fonts: CoreText (`font-kit` feature) memory-maps system fonts. Three embedded families (DM Sans, Geist, DM Mono; ~100–300 KB each as TTF/variable [ESTIMATE]) registered with `cx.text_system().add_fonts(...)` stay in the binary's `__const` and are parsed lazily. **Measure:** register them in `kestrel_ui::init` and compare startup time. If it costs >5 ms, defer `add_fonts` to the first popover open (status item first, fonts later).

### Recommended window lifecycle policy

1. **Status item at launch, no GPUI window.** Target ≤ 100 ms and ~11 MB.
2. **Popover: create on click, destroy on dismiss** (`window.remove_window()` on resign-key / Esc / outside click). Measured cost is 11–28 ms to reopen versus ~9 MB saved. 28 ms is below one 120 Hz frame-pair and imperceptible for a menu-bar popover. Optionally, after a *recent* close (<10 s), keep it hidden and then destroy it on a timer, which gets 1 ms reopen for rapid toggling.
3. **Settings window:** created on demand and destroyed on close. Never pre-warm.
4. **Voice HUD / screenshot annotator:** created per use and destroyed after. The annotator holds a full-resolution image texture (a 5K screenshot is 5120×2880×4 ≈ 59 MB), so it **must** be destroyed and the image dropped.
5. **Pre-warm (optional):** if the first-ever open (55–80 ms warm, much more on a cold shader cache) is noticeable, call `spawn_when_idle` ~2 s after launch to create the popover offscreen once and destroy it. This leaves the 19 MB baseline instead of 11 MB, so make it a setting and default it off.
6. **No animations while idle.** Any `with_animation` or repeating `request_animation_frame` keeps the display link running. The recording pulse in the voice HUD is fine because it is short-lived.
7. **Release builds must use precompiled Metal shaders** (Xcode toolchain on CI, or `GPUI_SHADERS_DIR` once on a GPUI release containing `gpui_renderer_metal`). This avoids the cold `runtime_shaders` compile of hundreds of ms on the first window.

---

## 5. Build profile, size, allocator, dependency audit

### Binary size by profile [MEASURED]

Probe = GPUI 0.3.0 + status item + popover (`font-kit` OFF for the first five rows, ON where noted). Clean build times are on the M2 with `CARGO_INCREMENTAL=0`.

| Profile | opt | LTO | CGU | panic | strip | Size | Clean build |
|---|---|---|---|---|---|---|---|
| plain `--release` defaults | 3 | off | 16 | unwind | no | **10.99 MB** | n/a (built first, cold) |
| `release-thin` | 3 | thin | 16 | abort | yes | 6.80 MB | 59 s |
| `release` (fat) | 3 | fat | 1 | abort | yes | 5.45 MB | 122 s |
| `release-s` | s | fat | 1 | abort | yes | 4.53 MB | 81 s |
| **`release-z`** | z | fat | 1 | abort | yes | **3.68 MB** | 69 s |
| `release-z` + mimalloc | z | fat | 1 | abort | yes | 3.79 MB (+105 KB) | |
| **`release-z` + `font-kit`** (real config) | z | fat | 1 | abort | yes | **3.74 MB** | 85 s |
| `dev` (default) | 0 | – | 256 | unwind | no | 52.6 MB | 43 s, 3.5 s incremental leaf |

Runtime across opt levels (start time, open/reopen latency, idle CPU) was **indistinguishable** within noise for this workload: status item 74–86 ms for all of them, first open 55–72 ms, reopen 18–28 ms. Opt `z` may cost something in layout-heavy or image-processing paths. Use per-package `opt-level = 3` overrides for `kestrel-mod-capture` (annotation, image ops), the audio resampler/VAD, and possibly `taffy`/`gpui` if frame times regress. Measure with `cargo build --profile profiling` and Instruments' "Animation Hitches".

`cargo bloat --crates` (z, unstripped, `.text` = 2.3 MiB of the 6.6 MiB file) [MEASURED]: gpui 422 KiB, std 290 KiB, usvg 195 KiB, harfrust 184 KiB, regex_automata 142 KiB, skrifa 126 KiB, gpui_platform_macos 101 KiB, regex_syntax 68 KiB, jiff 61 KiB, read_fonts 55 KiB, aho_corasick 54 KiB, taffy 35 KiB, accesskit_* 58 KiB. Mach-O `__TEXT,__const` is 671 KB, mostly ICU segmenter data and SVG/font tables. All of these are GPUI's dependencies and cannot be dropped through features in 0.3.0.

Tools:
- `cargo install cargo-bloat`, then `CARGO_PROFILE_RELEASE_STRIP=false cargo bloat --release --crates -n 30` (per crate) or `cargo bloat --release -n 50` (per function).
- `cargo install cargo-llvm-lines`, then `cargo llvm-lines -p kestrel-mod-clipboard --release | head -40`. This finds monomorphisation bloat in our own generic code; run it per crate.
- `size -m target/release/kestrel` shows the Mach-O section breakdown.
- Track size in CI: fail if `stat -f%z` grows more than 5% between PRs.

### Allocator

**System malloc (recommended).** macOS libmalloc's nano zones are good for small objects and return memory to the OS well. mimalloc 0.1.52 measured **+105 KB binary and +0.5–1 MB footprint** at every stage, and adds a C build dependency. Revisit only if profiling shows malloc contention in the background thread pool (OCR, whisper), which is unlikely.

### Dependency audit [MEASURED with `cargo tree`, target `aarch64-apple-darwin`, normal edges]

| Config | Unique crates (normal) | Incl. build deps |
|---|---|---|
| `gpui` + `gpui_platform` (`default-features=false`, `runtime_shaders`) + objc2-app-kit | 251 | 265 |
| + `font-kit` (**required**) | **263** | 277 |
| `--target all` (Windows/Linux crates that never compile on macOS) | ~480 | |

- **Duplicates:** `objc2` 0.5/0.6, `objc2-app-kit` 0.2/0.3 and `objc2-foundation` 0.2/0.3 all come via `accesskit_macos 0.26`. Also `getrandom` 0.3/0.4, `hashbrown` 0.16/0.17, `miniz_oxide` 0.8/0.9, `spin` 0.9/0.10, `syn` 2/3. None can be fixed from our side. Report the accesskit one upstream.
- **Big ones:** `image` (gpui enables bmp, dds, exr, gif, hdr, ico, jpeg, png, pnm, qoi, tga, tiff, webp **and rayon**), `resvg`/`usvg`, ICU (`icu_segmenter` with compiled data), `harfrust`/`skrifa`/`read-fonts`, `regex`, `jiff`, `schemars`, `accesskit`, `taffy`.
- **GPUI features [SOURCE crates.io 0.3.0].**
  - `gpui` default = `font-kit, wayland, x11, windows-manifest`. Use `default-features=false`, since `gpui_platform` is what turns on the per-OS bits.
  - `gpui_platform` default = `multithreaded` (web only). Set `default-features=false` and add `font-kit` (macOS text, required) and optionally `runtime_shaders` (dev only) or `screen-capture` (pulls `objc2-screen-capture-kit`, which might be reusable by the capture module, though we'd want our own bindings).
  - `wayland`/`x11` are irrelevant on macOS: the target-gated deps are never compiled.
  - Never enable `inspector`, `profiler`, `hot-reload` (pulls dioxus/subsecond/smol/tungstenite), `test-support` or `bench` in release.
- **Our own budget:** aim for **≤ 15 direct non-GPUI deps total.** Prefer crates already in GPUI's graph: `serde`, `serde_json`, `futures`, `log`, `anyhow`, `parking_lot`, `smallvec`, `uuid`, `image`, `regex`, `jiff` (timestamps such as "2m ago" are free). For Apple APIs use `objc2-*` 0.3.2, the same version GPUI uses, so it costs 0 new crates. Turn on only the AppKit/Foundation `features` you need.

### Alternatives considered

| Option | Why not |
|---|---|
| `opt-level=3` everywhere | +1.7 MB (+48%) with no measured runtime benefit here. Use per-crate overrides instead. |
| thin LTO, cgu 16 | Faster clean build (59 s vs 69–122 s) but +3.1 MB. Use it for CI dev-release channels only. |
| `build-std` + `panic_immediate_abort` | Nightly-only. Saves maybe a few hundred KB of std [ESTIMATE]. Not worth the toolchain risk. |
| UPX-style compression | Breaks code signing and notarization |

---

## 6. Logging, telemetry, self-metrics

### Recommended

- **`log` facade** (already a GPUI dep, measured **+48 B**) plus a ~20-line logger. It writes `level target: msg` to stderr in dev, and in release to a size-capped file under `~/Library/Logs/Kestrel/kestrel.log` (rotate at 1 MB). GPUI itself logs through `log`, so its warnings appear too.
- Optional `os_log` backend via FFI (`os_log_create` plus the `_os_log_impl` shim). It shows in Console.app with zero file I/O. os_log's API is macro-based C, so the simplest FFI is a 10-line C shim compiled with `cc`, which adds a build dependency. **Defer**; file plus stderr is enough for v1.
- **No telemetry** by default (privacy, and a clipboard app is sensitive). If ever added, make it opt-in and aggregate-only.

### Self-metrics for the popover header ("0.2% · 11 MB") [MEASURED: the code below ran in the probe]

```rust
// kestrel-platform/src/macos/metrics.rs (~30 LOC, no deps)
#[repr(C)] #[derive(Default)]
struct RusageInfoV0 { uuid: [u8; 16], user_time: u64, system_time: u64, pkg_idle_wkups: u64,
    interrupt_wkups: u64, pageins: u64, wired_size: u64, resident_size: u64, phys_footprint: u64,
    proc_start_abstime: u64, proc_exit_abstime: u64 }
#[repr(C)] #[derive(Default)] struct MachTimebase { numer: u32, denom: u32 }
unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV0) -> i32; // libproc, in libSystem
    fn mach_timebase_info(info: *mut MachTimebase) -> i32;
}
pub struct ProcSample { pub cpu_ns: u64, pub footprint_bytes: u64, pub wakeups: u64, pub at: std::time::Instant }

pub fn sample() -> ProcSample {
    let (mut r, mut tb) = (RusageInfoV0::default(), MachTimebase::default());
    unsafe { proc_pid_rusage(std::process::id() as i32, 0 /* RUSAGE_INFO_V0 */, &mut r); mach_timebase_info(&mut tb); }
    // ri_user/system_time are mach absolute units on Apple Silicon (numer/denom = 125/3)
    let cpu_ns = (r.user_time + r.system_time) * tb.numer as u64 / tb.denom as u64;
    ProcSample { cpu_ns, footprint_bytes: r.phys_footprint, wakeups: r.pkg_idle_wkups + r.interrupt_wkups,
                 at: std::time::Instant::now() }
}
/// CPU% between two samples, normalised to one core (Activity Monitor convention).
pub fn cpu_percent(a: &ProcSample, b: &ProcSample) -> f64 {
    (b.cpu_ns - a.cpu_ns) as f64 / b.at.duration_since(a.at).as_nanos() as f64 * 100.0
}
```

Sample **only while the popover or settings window is visible**, every 2 s via a GPUI timer tied to the view's `Task`, so it is dropped on close. Never sample in the background. Show `phys_footprint`, which matches Activity Monitor.

### Alternatives considered

| Option | Cost [MEASURED, z+fat LTO hello-world delta] | Why not |
|---|---|---|
| `tracing` 0.1.45 + `tracing-subscriber` (fmt) | **+83 KB, 15 crates** | Spans are nice but unnecessary here, and GPUI already uses `log` |
| `sysinfo` 0.40.5 (`system` feature only) | **+34 KB, 7 crates** | Enumerates more than needed and needs a refresh model. The FFI is 30 LOC. |
| `task_info(MACH_TASK_BASIC_INFO)` | 0 | Gives RSS, not footprint. `TASK_VM_INFO` gives footprint but needs a larger struct. `proc_pid_rusage` gives both plus CPU and wakeups. |

---

## 7. Packaging, signing, notarization, macOS floor

### Recommended: a shell script (`scripts/bundle.sh`, ~60 lines)

```bash
#!/usr/bin/env bash
set -euo pipefail
APP=Kestrel; BIN=kestrel; ID=dev.kestrel.app
VERSION=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import sys,json;print([p for p in json.load(sys.stdin)["packages"] if p["name"]=="kestrel-app"][0]["version"])')
IDENTITY="${KESTREL_SIGN_IDENTITY:-Apple Development}"     # stable identity, never "-" (ad-hoc)
OUT=target/bundle/$APP.app

cargo build --release -p kestrel-app --target aarch64-apple-darwin
rm -rf "$OUT"; mkdir -p "$OUT/Contents/"{MacOS,Resources}
cp target/aarch64-apple-darwin/release/$BIN "$OUT/Contents/MacOS/$BIN"
cp assets/AppIcon.icns "$OUT/Contents/Resources/"
cat > "$OUT/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>$APP</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$(git rev-list --count HEAD)</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>                                  <!-- menu-bar only, no Dock icon -->
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Kestrel records audio only while you hold the dictation key.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>Kestrel transcribes your dictation on this Mac.</string>
  <key>NSAppleEventsUsageDescription</key><string>Kestrel pastes text into the frontmost app.</string>
  <!-- Screen Recording and Accessibility/Input Monitoring have no Info.plist key; TCC prompts by API use -->
</dict></plist>
PLIST

codesign --force --options runtime --timestamp \
  --entitlements scripts/Kestrel.entitlements --sign "$IDENTITY" "$OUT"
codesign --verify --strict --verbose=2 "$OUT"

if [[ "${NOTARIZE:-0}" == 1 ]]; then                  # needs "Developer ID Application" identity
  ditto -c -k --keepParent "$OUT" "target/bundle/$APP.zip"
  xcrun notarytool submit "target/bundle/$APP.zip" --keychain-profile kestrel-notary --wait
  xcrun stapler staple "$OUT"
  ditto -c -k --keepParent "$OUT" "target/bundle/$APP-$VERSION.zip"   # re-zip stapled app
fi
```

`scripts/Kestrel.entitlements` (hardened runtime):

```xml
<dict>
  <key>com.apple.security.device.audio-input</key><true/>   <!-- mic under hardened runtime -->
  <!-- add com.apple.security.cs.allow-jit ONLY if a JIT (wasmtime) is ever embedded -->
</dict>
```

**Stable dev signing, so TCC permissions survive rebuilds.** TCC keys grants to the app's *designated requirement*. Ad-hoc signatures (`codesign -s -`) derive the requirement from the cdhash, which changes on every build, so the user must re-grant Accessibility, Screen Recording and Microphone after every rebuild. Fixes:

1. Sign with an "Apple Development" certificate (free with an Apple ID in Xcode) or a self-signed "Code Signing" certificate made in Keychain Access. Use the same bundle ID and the same path.
2. Always run the bundled `.app` (not `target/release/kestrel`) when testing permission flows, because TCC attributes the request to the responsible bundle.
3. `tccutil reset ScreenCapture dev.kestrel.app` (also `Accessibility`, `Microphone`) to test first-run flows.

**Notarization** needs a paid Developer ID ($99/yr), hardened runtime (`--options runtime`), a secure timestamp, `xcrun notarytool submit --wait`, then `xcrun stapler staple`. Distribute as a zip or DMG from GitHub Releases.

### Architecture and minimum macOS

- **arm64-only for v1.** Universal (`lipo` of `aarch64` + `x86_64`) roughly doubles the binary (~3.7 MB to ~7.5 MB [ESTIMATE]) and doubles release CI time. Apple has said macOS 26 Tahoe is the last release for Intel Macs (WWDC 2025). The host here is already on macOS 27, so Intel users are a shrinking slice. Add x86_64 only on demand; the script change is two `cargo build --target` calls and `lipo -create`.
- **Floor: macOS 14.0 (Sonoma).** [SOURCE Apple docs JSON, 2026-12-19]:
  - `SCScreenshotManager` and `captureImage(contentFilter:configuration:)`: 14.0, the modern screenshot API without `CGWindowListCreateImage`, which is deprecated.
  - `captureImage(in:)` (rect): **15.2**. `captureScreenshot(rect:configuration:)` (HDR): **26.0**. Gate these at runtime.
  - `SMAppService` (login item): 13.0.
  - `SpeechAnalyzer`: **26.0**. Gate at runtime, falling back to `SFSpeechRecognizer` or local whisper on 14–25.
  - Vision `RecognizeDocumentsRequest`: 26.0. `VNRecognizeTextRequest`: 10.15 (OCR fallback).
  - `NSPasteboard.AccessBehavior`: 15.4 (relevant to the clipboard agent's privacy prompts).
  - GPUI 0.3 builds its shaders with `-mmacosx-version-min=12.0` and has a `CVDisplayLink` path for <14, so GPUI does not constrain the floor.
  - Set `MACOSX_DEPLOYMENT_TARGET=14.0` in `.cargo/config.toml` `[env]` so Rust and the linker agree.

Runtime gating pattern:

```rust
pub fn macos_at_least(major: u64, minor: u64) -> bool {
    use objc2_foundation::{NSOperatingSystemVersion, NSProcessInfo};
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: major as _, minorVersion: minor as _, patchVersion: 0 })
}
```

Weak-link newer frameworks: when binding a class that only exists on 26, look it up with `objc2::runtime::AnyClass::get(c"SpeechAnalyzer")` at runtime instead of a static `extern_class!` link. Otherwise dyld fails on 14.

### Alternatives considered

| Tool | State (seen 2026-12-19) | Pros | Cons / why not |
|---|---|---|---|
| `cargo-bundle` 0.12.0 (2026-09-20) | maintained | One command, `[package.metadata.bundle]` | Limited Info.plist control (custom keys via a plist merge file). No notarization. Another tool to install. |
| `cargo-packager` 0.11.8 (last release 2025-11-27, repo active) | release is a year old | DMG, updater integration (Tauri-style) | Heavy tool, opinionated, and its updater plugin pulls a large dependency tree |
| **Shell script** | – | Full control and transparency, ~60 lines, matches Apple's own docs | Must maintain it yourself (trivial) |

---

## 8. Auto-update

### Recommended: defer, then hand-roll

- **v1:** "Check for updates" menu item plus an optional weekly check (`GET https://api.github.com/repos/<owner>/<repo>/releases/latest` via `background_spawn`, semver compare with `semver`, already in GPUI's tree). Show a banner linking to the release page. ~60 LOC, 0 new crates (HTTP via `gpui_http_client` or `NSURLSession`).
- **v2 (hand-rolled updater, ~250 LOC [ESTIMATE]):**
  1. Fetch a signed `appcast.json` with version, url, sha256, size and an ed25519/minisign signature.
  2. Download the zip to `~/Library/Caches/Kestrel/`.
  3. Verify the signature (minisign-verify 0.3.x or ed25519-dalek 3; measured **+17 KB** with ed25519-dalek, 15 crates; minisign-verify has 1 crate).
  4. `ditto -x -k` to a staging directory and verify `codesign --verify --deep --strict` plus the same Team ID as the running app (`SecStaticCodeCheckValidity` via FFI, or shell out).
  5. Swap the bundle atomically with `rename(2)` when the app is in a user-writable location, or fall back to "Move to Applications" instructions. Relaunch via `open -n`.

  The Apple codesign check after the ed25519 check gives two independent signatures.

### Alternatives considered

| Option | Size / cost | Pros | Cons |
|---|---|---|---|
| **Sparkle 2.11.0** (2026-12-13) | **3.0 MB** framework on disk [MEASURED] (Sparkle binary 956 KB universal, Autoupdate 708 KB, Updater.app 344 KB, XPC services 408 KB). Loaded at launch if linked, so it costs startup and RAM unless `dlopen`ed lazily. | Battle-tested, delta updates, EdDSA, standard UI | Obj-C framework to embed and sign. Nearly doubles bundle size relative to our ~3.7 MB binary. Needs bridging. Bundled UI is AppKit, not GPUI. |
| `self_update` 1.4.0 | pulls reqwest/tokio-ish HTTP stacks [ESTIMATE] | Generic GitHub release swapper | Built for CLIs, doesn't understand .app bundles or codesign, and its dependency tree is large |
| `cargo-packager` updater | Tauri-style | Ready | Ties us to packager's formats |

---

## 9. Testing strategy

| Layer | How | Tools |
|---|---|---|
| `kestrel-core` (clipboard ring: dedupe, pin, cap, eviction; fuzzy search scoring and merge; feed merging; settings migrate and validate; relative-time formatting) | Plain `#[test]`, property tests where valuable | std only. `proptest` as a dev-dep is acceptable (dev-deps don't affect the binary). |
| Platform traits | `kestrel-platform` exposes `trait Pasteboard`, `trait HotkeyService`, `trait PowerAssertion`, … plus a `fake` module behind `features = ["fake"]` (in-memory pasteboard with a settable `change_count`, scripted hotkey events) | Modules take `Rc<dyn Pasteboard>` from a `PlatformServices: Global` |
| Module logic and UI | GPUI `TestAppContext` via `#[gpui::test]`: `cx.add_window(...)`, `cx.simulate_keystrokes("cmd-k")`, `cx.dispatch_action(...)`, `cx.run_until_parked()`, `background_executor().advance_clock(d)` for timers (the pasteboard poll is testable without sleeping) [SOURCE `gpui/src/app/test_context.rs`, `executor.rs`] | `gpui = { workspace = true, features = ["test-support"] }` in **dev-dependencies only** |
| macOS integration | A few `#[ignore]` tests run manually or on a self-hosted mac: real NSPasteboard round-trip, IOPMAssertion create/release | `cargo test -- --ignored` |
| Perf regression | CI job: build release, run the bundled app with `KESTREL_SELFTEST=1` (opens popover, closes, prints `proc_pid_rusage` samples), and assert footprint < 25 MB closed, status item < 150 ms, binary size delta < 5% | the probe in Appendix A is the seed for this |

```rust
#[gpui::test]
async fn pasteboard_poll_pushes_new_clip(cx: &mut gpui::TestAppContext) {
    let pb = std::rc::Rc::new(kestrel_platform::fake::FakePasteboard::default());
    let store = cx.new(|_| ClipboardStore::with_capacity(100));
    cx.update(|cx| { cx.set_global(PlatformServices::fake(pb.clone()));
                     start_pasteboard_watch(cx, store.downgrade()).detach(); });
    pb.set_text("hello");
    cx.background_executor.advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert_eq!(s.latest().unwrap().text(), Some("hello")));
}
```

Note: `test-support` turns on `wayland`/`x11` features in gpui (harmless on macOS) and pulls `proptest`, `postage` and `futures-concurrency` into **test builds only**.

---

## 10. Cross-platform structure

GPUI already solves the windowing and rendering side (`gpui_platform` picks the macOS, Windows or Linux backend by `cfg`). Kestrel's own OS surface is the system services: status item/tray, global hotkeys, pasteboard, screen capture, mic, power assertions, login item, permissions, OCR, speech.

```rust
// crates/kestrel-platform/src/lib.rs
pub trait Pasteboard { fn change_count(&self) -> u64; fn read_current(&self) -> Option<ClipContent>; fn write(&self, c: &ClipContent); }
pub trait HotkeyService { fn register(&self, chord: &str, id: u32) -> anyhow::Result<()>; fn unregister(&self, id: u32);
                          fn set_handler(&self, f: Box<dyn Fn(HotkeyEvent)>); }
pub trait PowerAssertion { fn hold(&self, reason: &str) -> anyhow::Result<Box<dyn std::any::Any>>; } // drop = release
pub trait TrayItem { fn set_title(&self, s: &str); fn set_icon(&self, template_png: &[u8]); fn on_click(&self, f: Box<dyn Fn(TrayClick)>); }
pub trait ScreenCapture { fn capture_area(&self, r: Rect) -> futures::future::LocalBoxFuture<'static, anyhow::Result<Image>>; }
pub trait LoginItem { fn set_enabled(&self, on: bool) -> anyhow::Result<()>; fn is_enabled(&self) -> bool; }
pub trait Permissions { fn status(&self, p: Permission) -> PermissionStatus; fn request(&self, p: Permission); fn open_settings(&self, p: Permission); }
pub trait Metrics { fn sample(&self) -> ProcSample; }

pub struct PlatformServices {
    pub pasteboard: std::rc::Rc<dyn Pasteboard>,
    pub hotkeys: std::rc::Rc<dyn HotkeyService>,
    pub power: std::rc::Rc<dyn PowerAssertion>,
    pub tray: std::rc::Rc<dyn TrayItem>,
    pub capture: std::rc::Rc<dyn ScreenCapture>,
    pub login: std::rc::Rc<dyn LoginItem>,
    pub permissions: std::rc::Rc<dyn Permissions>,
    pub metrics: std::rc::Rc<dyn Metrics>,
}
impl gpui::Global for PlatformServices {}

#[cfg(target_os = "macos")]   mod macos;
#[cfg(target_os = "windows")] mod windows;
#[cfg(target_os = "linux")]   mod linux;
#[cfg(any(test, feature = "fake"))] pub mod fake;

pub fn init(cx: &mut gpui::App) -> PlatformServices {
    #[cfg(target_os = "macos")]   { macos::services(cx) }
    #[cfg(target_os = "windows")] { windows::services(cx) }
    #[cfg(target_os = "linux")]   { linux::services(cx) }
}
```

```toml
# crates/kestrel-platform/Cargo.toml
[target.'cfg(target_os = "macos")'.dependencies]
objc2 = { workspace = true }
objc2-foundation = { workspace = true, features = ["NSNotification", "NSProcessInfo", "NSString", "NSData"] }
objc2-app-kit    = { workspace = true, features = ["NSPasteboard", "NSStatusBar", "NSStatusItem", "NSWorkspace"] }
block2 = { workspace = true }
[target.'cfg(target_os = "windows")'.dependencies]
windows = { version = "0.62", features = ["Win32_System_DataExchange", "Win32_UI_Input_KeyboardAndMouse", "Win32_System_Power"] } # same major as gpui uses
```

Rules:
1. **No `#[cfg(target_os)]` outside `kestrel-platform`** (and `kestrel-app/src/main.rs` if needed). Modules stay OS-agnostic.
2. Capability flags instead of `cfg` in modules: `Permissions::status(Permission::ScreenRecording)` returns `NotApplicable` on Linux/X11, and modules adapt.
3. Optional services return `Option<Rc<dyn …>>`. For example, Wayland has no global hotkeys without portals, so the palette falls back to a desktop-file shortcut.
4. Keep `kestrel-ui` free of `cfg`. Platform look-and-feel differences (traffic lights, menu bar height) come from GPUI or from a `PlatformStyle` value in the `Theme` global.
5. CI: `cargo check --target x86_64-pc-windows-msvc -p kestrel-core -p kestrel-ui` early on, to keep the core portable before Windows impls exist.

---

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| GPUI is pre-1.0 and API churns (0.2.2 to 0.3.0 changed `open_window` to return `Task`, split platforms into crates, and moved to a separate repo) | Breakage on upgrades | Pin `=0.3.0`, upgrade deliberately, and keep GPUI usage behind `kestrel-ui` components |
| `font-kit` feature easy to miss | **No text rendered** | Set it in `[workspace.dependencies]` (done in the sketch) |
| Release builds need Xcode's Metal compiler (0.3.0) | CLT-only machines can't build without `runtime_shaders`, and `runtime_shaders` costs 0.45–0.9 s on first window open with a cold cache | Build releases on CI with Xcode. Use the `dev-shaders` feature locally. Move to `GPUI_SHADERS_DIR` precompiled shaders when the next GPUI release ships `gpui_renderer_metal`. |
| ~1 idle wakeup/s observed | Energy-impact column in Activity Monitor | Investigate with `powermetrics`/Instruments, and keep our timers adaptive (pasteboard poll backoff) |
| First-window baseline stays ~19 MB (vs 11 MB never-opened) | Budget headroom | Still under 25 MB. Avoid caching large images and fonts beyond need, and drop the annotator image on close. |
| Global hotkeys and hold-fn need CGEventTap (Accessibility/Input Monitoring) | Permission friction, plus the tap being disabled by timeout | Stable signing, a clear permission UI, and re-enabling the tap on `kCGEventTapDisabledByTimeout` |
| `accesskit_macos` drags in old objc2 0.5/app-kit 0.2 | Duplicate code (tens of KB) | Upstream issue. Nothing to do locally. |
| Measurements were taken on a nearly-full disk and a loaded machine | Timing noise of ±20 ms | Re-run the Appendix A probe on a clean machine in CI |

## Revisit when

- **GPUI releases 0.4 / `gpui_renderer_metal` on crates.io:** switch to `GPUI_SHADERS_DIR` precompiled shaders, re-measure the first-open time and binary size, and re-check feature names.
- **Binary > 6 MB or idle footprint > 20 MB:** run `cargo bloat`/`llvm-lines` and Instruments Allocations, and consider opt 3 only where needed.
- **Command palette with third-party extensions becomes a priority:** prototype out-of-process extensions first, and evaluate `wasmi` only if in-process isolation is required.
- **> 10 modules or module crates with heavy deps (whisper.cpp, ONNX):** consider splitting `kestrel-platform` into per-OS crates and making heavy modules default-off features.
- **Windows/Linux work starts:** split per-OS platform crates, and add a CI matrix.
- **Users request Intel support:** add an x86_64 slice with `lipo` (≈2× binary).
- **More than ~2% of users stay on old versions for 30+ days:** implement the hand-rolled updater (v2 above).
- **Pasteboard change notification API appears in a future macOS:** replace polling.

---

## Appendix A — probe used for the measurements

`/tmp/kestrel-probe/Cargo.toml` (abridged):

```toml
[dependencies]
gpui = { version = "=0.3.0", default-features = false }
gpui_platform = { version = "=0.3.0", default-features = false, features = ["runtime_shaders", "font-kit"] }
objc2 = "0.6"
objc2-foundation = { version = "0.3.2", default-features = false, features = ["std", "NSString"] }
objc2-app-kit = { version = "0.3.2", default-features = false, features = ["std", "NSStatusBar", "NSStatusItem", "NSStatusBarButton", "NSButton", "NSControl", "NSView", "NSResponder", "NSWindow"] }
raw-window-handle = "0.6"
anyhow = "1"
mimalloc = { version = "0.1", optional = true, default-features = false }
```

Core of `src/main.rs`. The `sample()` FFI is identical to §6.

```rust
fn main() {
    let t0 = Instant::now();
    let app = gpui_platform::application();
    app.with_quit_mode(QuitMode::Explicit).run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        status_item();                                   // NSStatusBar::systemStatusBar().statusItemWithLength(..)
        mark(t0, "status_item");
        cx.spawn(async move |cx| {
            let ex = cx.background_executor().clone();
            ex.timer(dwell).await; mark(t0, "idle, no window");
            for c in 0..cycles {
                // open: cx.open_window(WindowOptions{kind: WindowKind::PopUp, 420x560, ..}) (a Task in 0.3)
                // or, in HIDE mode, ns_window(w).orderFrontRegardless() on the existing window
                ex.timer(dwell).await; mark(t0, "open idle");
                // close: window.remove_window()   |   hide: ns_window(w).orderOut(None)
                ex.timer(dwell).await; mark(t0, "closed/hidden idle");
            }
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
// NSWindow from a GPUI Window (for hide/show experiments):
fn ns_window(w: &Window) -> Retained<NSWindow> {
    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(w).unwrap().as_raw() else { unreachable!() };
    unsafe { h.ns_view.cast::<NSView>().as_ref() }.window().unwrap()
}
```

Run with `CYCLES=2 DWELL=3 ./kestrel-probe` (close mode) or `HIDE=1 CYCLES=3 ./kestrel-probe` (hide mode).

## Sources

- crates.io API: `https://crates.io/api/v1/crates/{gpui,gpui_platform,gpui_platform_macos,…}` (versions, features, deps), fetched 2026-12-19
- GPUI source (crate tarballs 0.3.0): `gpui/src/{app.rs,executor.rs,global.rs,gpui.rs,window.rs,platform.rs,app/test_context.rs}`, `gpui_platform_apple/src/{display_link.rs,metal_renderer.rs,process_info.rs}`, `gpui_platform_apple/build.rs`, `gpui_platform_macos/src/platform.rs`
- GPUI repo: https://github.com/zed-industries/gpui (commit `b3503fcd91`, 2026-12-19) and `crates/gpui_renderer_metal/build.rs` on `main` (`GPUI_SHADERS_DIR`)
- GPUI precompiled shaders release: https://github.com/zed-industries/gpui/releases (`shaders-metal-d745e2f8fb7d`, 2026-12-18)
- Sparkle 2.11.0: https://github.com/sparkle-project/Sparkle/releases/tag/2.11.0
- Apple docs (JSON endpoints under `developer.apple.com/tutorials/data/documentation/…`): ScreenCaptureKit `SCScreenshotManager` (14.0), `captureImage(in:)` (15.2), `captureScreenshot(rect:configuration:)` (26.0); ServiceManagement `SMAppService` (13.0); Speech `SpeechAnalyzer` (26.0); Vision `RecognizeDocumentsRequest` (26.0) and `VNRecognizeTextRequest` (10.15); AppKit `NSPasteboard.AccessBehavior` (15.4)
- cargo-packager: https://github.com/crabnebula-dev/cargo-packager; cargo-bundle: https://github.com/burtonageo/cargo-bundle
