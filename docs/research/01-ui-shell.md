# 01 — UI framework and app shell (GPUI, menu bar, notch, login item, fonts)

Researched 2026-12-19 on macOS 27.0.1 (Apple Silicon MacBook Air with a notch, 1470×956 pt), rustc 1.100.0, Command Line Tools only (no full Xcode).

**Legend:** **[M]** = I measured it on this machine. **[R]** = I read it in a live source, linked inline. Everything else is a recommendation or an estimate, labelled as such.

Prototype code used for the measurements was a scratch crate outside the repo (not committed): `src/main.rs` (hello world), `src/bin/tray.rs` (status item + anchored popover), `src/bin/hud.rs` (notch HUD), `src/bin/fonts.rs` (bundled fonts).

---

## Summary of recommendations

| Need | Choice | Version | Last release / commit seen | Size / RAM impact |
|---|---|---|---|---|
| UI framework | `gpui` + `gpui_platform` from crates.io, pinned with `=` | `=0.3.0` (both) | crates.io 2026-12-09; repo `zed-industries/gpui` last commit 2026-12-19 | **[M]** Hello world: 4.57 MB stripped binary (LTO, `opt-level="s"`). Physical footprint 23.7–24.5 MB with a window open, ~0% CPU when idle |
| Shaders without full Xcode | `gpui_platform` feature `runtime_shaders` in dev builds; full Xcode (precompiled metallib) for release builds | — | — | Small one-time shader compile at startup (not measured separately) |
| Component library | **Hand-built components** on GPUI primitives. Not `gpui-component` | (`gpui-component` 1.0.0) | 2026-12-14 | `gpui-component` has 86 normal deps, including `lsp-types`, `markdown`, `notify`, `ropey` and `rust-i18n`. Size not measured |
| Menu bar status item | **Hand-rolled `NSStatusItem`** with `objc2-app-kit` (already in GPUI's dependency tree) | objc2 0.6.5 / objc2-app-kit 0.3.2 | 2026-10-05 / 2025-10-04 | **[M]** About 70 non-blank LOC, +33 KB binary. Physical footprint 11.5 MB with no window open |
| Hide the Dock icon | `cx.set_activation_policy(ActivationPolicy::Accessory)` (GPUI API) plus `LSUIElement=true` in Info.plist | gpui 0.3.0 | — | **[M]** `lsappinfo` reports `type="UIElement"` |
| Popover window | `WindowKind::PopUp`, `titlebar: None`, `Transparent` background, close when the window deactivates | gpui 0.3.0 | — | **[M]** Works: anchored under the status item and closes when another app activates |
| Notch HUD | `WindowKind::PopUp` plus about 10 lines of `NSWindow` FFI to drop the `Titled` style mask, sized from `NSScreen.auxiliaryTop{Left,Right}Area` and `safeAreaInsets` | macOS 12+ APIs | — | **[M]** Required: without the FFI, AppKit pushes the window below the menu bar (y=33) |
| Display changes | `cx.observe_displays(...)` (GPUI) | gpui 0.3.0 | — | 0 |
| Launch at login | Hand-rolled `SMAppService.mainAppService` with `objc2-service-management` (about 25 LOC) | 0.3.2 | 2025-10-04 | ~0 (one small crate) |
| Fonts | Bundle a minimal static set: DM Sans Medium + SemiBold, Geist Regular, DM Mono Medium (OFL). Optional "System font" setting | — | Geist v1.10.0 2026-12-10 | **[M]** +330 KB binary, no measurable RAM change. Subsetting would bring it to about 120 KB (estimate) |
| Cross-platform later | `trait Platform` in a `kestrel-platform` crate; `tray-icon` + `global-hotkey` on Windows/Linux only | tray-icon 0.28.0, global-hotkey 0.11.0 | 2026-12-03 both | Only compiled on non-mac targets |
| objc2 family | `default-features = false` plus an explicit feature list, matching GPUI's versions | objc2 0.6.5, objc2-foundation 0.3.2, objc2-app-kit 0.3.2 | see §8 | Reuses crates already in the graph, so no new dependencies |

**Measured baseline (hello world → menu bar prototype):**

| Binary | Size (stripped, fat LTO, `opt-level="s"`, `panic="abort"`) | Physical footprint, idle | CPU, idle |
|---|---|---|---|
| `kestrel-hello`: one 420×300 GPUI window | 4,572,720 B | 24.5 MB with window open (peak 28.0 MB) | 0.0% (0.35 s CPU total after 21 s, mostly startup) |
| `tray`: status item, no popover open | 4,605,936 B | **11.5 MB** | 0.0% (0.14 s CPU total after 29 s) |
| `tray` after opening and closing the popover | — | 20.5 MB (28.6 MB while open) | 0.0% |
| `fonts`: hello world + 4 bundled TTFs | 4,902,832 B | 28.2 MB with or without the fonts loaded | — |

`ps -o rss` reported 37–82 MB for the same processes. RSS includes shared system-framework pages (Metal, AppKit), so use physical footprint (`vmmap --summary`, the number Activity Monitor shows) to judge the 25 MB target. `cargo tree` shows **226 unique crates** under `gpui` and 263 for the whole prototype. That is the baseline cost of GPUI; Kestrel's own dependency list should stay near zero on top of it.

---

## 1. GPUI: how to depend on it, cadence, API, baseline

### Recommended

```toml
[dependencies]
gpui          = { version = "=0.3.0", default-features = false, features = ["font-kit"] }
gpui_platform = { version = "=0.3.0", default-features = false, features = ["font-kit"] }
# Dev machines without full Xcode: add "runtime_shaders" to gpui_platform (I built this way).

[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

* **Use crates.io, not a git dependency on `zed-industries/zed`.** GPUI now lives in its own repo, [zed-industries/gpui](https://github.com/zed-industries/gpui) (7.9k stars, last commit 2026-12-19). Zed itself switched to it on 2026-12-09 ("gpui: Use GPUI from the zed-industries/gpui repository (#68052)"). Releases are published to crates.io by a CI workflow ([RELEASING.md](https://github.com/zed-industries/gpui/blob/main/RELEASING.md)). **[R]**
* **Pin with `=`.** The README says "Upgrade both crates together". Next release, `gpui` will declare `links = "gpui"`, so Cargo will reject a graph with two copies of `gpui`, for example one from git and one from crates.io ([release_notes/breaking/single-gpui-version.md](https://github.com/zed-industries/gpui/tree/main/release_notes/breaking)). Use a git `rev` only if you need an unreleased fix, and then use it for every GPUI crate. **[R]**
* **Turn off default features.** `gpui`'s defaults are `font-kit, wayland, x11, windows-manifest`. On macOS, `font-kit` is mandatory: without it, `gpui_platform_macos` logs "no text will be rendered" (`gpui_platform_macos/src/platform.rs:223`). **[R]**
* **Shaders.** By default the macOS build runs `xcrun metal`, which needs full Xcode. This machine only has Command Line Tools, so I used `runtime_shaders`, which compiles the shaders when the renderer starts ([docs/platforms/macos.md](https://github.com/zed-industries/gpui/blob/main/docs/src/platforms/macos.md)). Use full Xcode (precompiled metallib) for release builds. Unreleased: `GPUI_SHADERS_DIR` precompiled-shader support (`release_notes/added/apple-precompiled-shaders.md`). **[R/M]**
* **Build time [M]:** cold release build of the whole graph took about 3 min of wall time on this machine (interrupted once when the disk filled). Incremental relinks with fat LTO take about 1 min. Free disk matters: `target/` reached about 0.9 GB.

### Cadence and API stability [R]

| Version | Date |
|---|---|
| 0.2.0 / 0.2.1 / 0.2.2 | 2025-10-09 / 10-14 / 10-22 |
| **0.3.0** | **2026-12-09** (a 14-month gap, then the standalone repo) |

* The README says: "pre-1.0 … releases can include breaking API changes". There is no MSRV; GPUI tracks the latest stable Rust.
* The project is very active. There were 100+ commits in the 10 days after 0.3.0. The `release_notes/breaking/` directory already holds **34 unreleased breaking fragments** for the next release (for example `screen-capture` removal, `background-executor-timer-return-type`, `macos-menu-shortcuts`, `linear-gradient-stops`). Expect each minor release to need a migration pass; [gpui.rs/docs/reference/migrations](https://gpui.rs/docs/reference/migrations/) documents each one.
* Notable unreleased items: `Window::set_bounds` (moving an open window, which 0.3.0 cannot do) and removal of the built-in screen capture APIs (Kestrel's screenshot module has to use ScreenCaptureKit directly).

### Current API names (0.3.0, checked against the source at tag `v0.3.0`, commit `531fd5d`)

* `gpui_platform::application()` → `Application`, `.run(|cx: &mut App| …)`
* `App` (global context), `Context<T>` (entity context; this replaces the old `ViewContext`/`ModelContext`), `Window`, `Entity<T>`, `WindowHandle<T>`, `AsyncApp`, `Task`, `Render`, `IntoElement`, `div()`, `svg()`, `img()`.
* **`cx.open_window(...)` now returns `Task<Result<WindowHandle<V>>>`** (async). Call `.detach()` on it, or await it. **[M]** My prototype first failed to compile because it assumed the old synchronous return type.
* `AsyncApp::update(|cx| …)` returns the value directly, not a `Result`. **[M]**
* `cx.set_activation_policy(ActivationPolicy::Accessory)`, `cx.observe_displays(...)`, `cx.observe_window_activation(window, ...)`, `cx.text_system().add_fonts(...)`, `Application::with_assets(...)` / `AssetSource`.

The design render's `ViewContext<Self>` (QuipBarMenuPopover.png) is outdated. Use `Context<Self>`.

### Minimal hello world (compiles against 0.3.0) [M]

```rust
use gpui::{App, Bounds, Context, SharedString, Window, WindowBounds, WindowOptions,
           div, prelude::*, px, rgb, size};
use gpui_platform::application;

struct Hello { text: SharedString }

impl Render for Hello {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().items_center().justify_center()
            .bg(rgb(0x1f1f21)).rounded_xl().border_1().border_color(rgb(0x45474c))
            .text_color(rgb(0xe4e2e3)).text_sm()
            .child(format!("Hello, {}!", self.text))
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(420.), px(300.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |_, cx| cx.new(|_| Hello { text: "Kestrel".into() }),
        ).detach();
        cx.activate(true);
    });
}
```

### Alternatives considered

| Option | Pros | Cons | Why not |
|---|---|---|---|
| Git dependency on `zed-industries/zed` (`crates/gpui`) | Unreleased fixes | Zed no longer hosts GPUI (moved 2026-12-09). Pulls the whole Zed workspace lockfile. `links="gpui"` conflicts with crates.io copies | Obsolete |
| Git dependency on `zed-industries/gpui` at a `rev` | Unreleased fixes (variable fonts, `Window::set_bounds`) | Breaking changes land daily. Every GPUI crate must come from the same source | Keep as an escape hatch only |
| **`gpui-component` 1.0.0** ([longbridge/gpui-kit](https://github.com/longbridge/gpui-kit), 23.5k stars, released 2026-12-14, last commit 2026-12-19) | 60+ ready widgets (input, list, tabs, popover, theme) | **86 normal deps**, including `lsp-types`, `markdown`, `notify`, `ropey 2.0.0-beta.1`, `rust-i18n`, `smol`, `tracing`, `jiff`. Pins `gpui =0.3.0`, so its release cadence couples to yours. The default feature `gpui-pre` uses a different render path (`gpui-fast` fork) | Kestrel's UI is about 10 simple components (card, keycap, segmented tabs, list row, search field, button, badge). Hand-built they are an estimated 600–1,000 LOC, against an estimated several MB of binary and many crates. I did not build it to measure because of disk space. |
| `gpui-fluent-ui`, `gpuicn` and similar | — | Alpha, single-maintainer | Not mature |

### Risks
* Breaking churn: about 34 breaking changes are queued for 0.4. Mitigation: keep all GPUI calls in a `ui` crate and keep platform code separate.
* GPUI's own dependency graph (226 crates: `image`, `resvg`/`usvg`, `icu_segmenter`, `accesskit`, `taffy`, `regex`, `serde_json`…) is the floor for binary size and compile time. I found no way to trim it in 0.3.0.
* Two objc2 generations are compiled: `accesskit_macos` pulls `objc2 0.5`/`objc2-app-kit 0.2`. That is GPUI's problem; it costs compile time, not runtime.

### Revisit when
* GPUI 0.4 ships: migrate, and drop the native window-move workaround once `Window::set_bounds` exists.
* The binary goes over about 8 MB or the idle footprint goes over 25 MB with the popover closed.
* `gpui-component` splits into feature-gated widget crates without the LSP/markdown dependencies.

---

## 2. GPUI window capabilities (macOS backend, 0.3.0)

| Capability | Status | Evidence |
|---|---|---|
| No titlebar | **Yes**, `titlebar: None`. Internally the window is still `Titled \| FullSizeContentView` with a transparent, hidden title (`window.rs:1068, 1265`) | **[M]** rendered without chrome |
| Transparent background | **Yes**, `WindowBackgroundAppearance::Transparent`. Rounded `div` corners show through | **[M]** |
| Blurred (vibrancy) | **Yes**, `WindowBackgroundAppearance::Blurred` adds an `NSVisualEffectView` subclass (`window.rs:280, 1976`). The material is fixed by GPUI; there is no API to choose `.popover`/`.hudWindow` | **[R]** |
| Popup / panel | **Yes**, `WindowKind::PopUp` → `NSPanel` with `NonactivatingPanel`, `NSPopUpWindowLevel` (101), `CanJoinAllSpaces \| FullScreenAuxiliary` (`window.rs:1077, 1320`). Also `Floating` (NSPanel at `NSFloatingWindowLevel`), `Dialog`, and `AnchoredPopup` (rejected on macOS) | **[R/M]** |
| Always on top | Yes, through `PopUp` (level 101, above the menu bar's level 24) or `Floating` (level 3) | **[R]** |
| Non-activating | Yes for `PopUp`. To receive keyboard input, call `cx.activate(true)` with `focus: true` | **[M]** typing not tested |
| Arbitrary screen position | **Yes at open time**: `window_bounds` in **per-display, top-left-origin** coordinates plus `display_id`. **No `set_position` in 0.3.0** (only `resize`); `Window::set_bounds` is unreleased. **Gap:** AppKit clamps titled windows below the menu bar, see §4 | **[M]** |
| Multiple displays | `cx.displays()`, `display.bounds()/visible_bounds()`, `DisplayId::new(CGDirectDisplayID)`, `cx.observe_displays()` with `DisplayEvent::{Added, Removed, Changed}`, `observe_window_display` | **[R]** |
| Custom fonts | `cx.text_system().add_fonts(Vec<Cow<'static,[u8]>>)` | **[M]** |
| SVG icons | `svg().path("icons/x.svg")` plus `AssetSource` through `with_assets` (rasterised by `resvg`, tinted with `text_color`) | **[R]** |
| Text input | **Primitive only.** `EntityInputHandler` plus `ElementInputHandler`; the official `examples/input.rs` is **918 lines** for a single-line field with IME, selection and clipboard | **[R]** Gap: budget about 400–600 LOC for a search field, or copy from the example |
| Frame-rate throttling | `WindowOptions::{inactive_frame_interval, low_power_frame_interval, thermal_frame_interval}`, default about 30 fps when inactive. Rendering is on demand; idle measured at 0.0% CPU | **[R/M]** |
| Native view embedding | `examples/native_view.rs`, `native_view_appkit_field.rs` | **[R]** |
| Access to the native window | `gpui::Window: raw_window_handle::HasWindowHandle` → `AppKitWindowHandle.ns_view` → `[view window]` | **[M]**, used in §4 |

**Gaps to plan for:** no tray API; no `set_position` (reopen the window or use FFI); no material selection for blur; the text field is DIY; titled-window clamping under the menu bar; no global hotkey API.

### Revisit when
GPUI exposes `set_bounds` (next release), vibrancy materials, or a status-item API (watch the `release_notes/added/` directory).

---

## 3. Menu bar status item

### Recommended: hand-rolled `NSStatusItem` with objc2 [M]

GPUI 0.3.0 has **no tray/status-item API**; grep for `NSStatusBar` and `StatusItem` finds nothing. `objc2-app-kit 0.3.2` is already in the graph through `gpui_platform_macos`, so the hand-rolled version **adds zero crates**. The prototype `src/bin/tray.rs` is 70 non-blank lines for the status item, click target and anchor computation, and adds +33 KB to the binary. It worked end to end:

* The status item appears (SF Symbol image, or a text title as fallback).
* A click computes the anchor (`clicked: Anchor { display: 1, x: 894.0, y: 33.0, w: 35.0 }`) and opens a `PopUp` window under it.
* The popup closed when another app (Finder) was activated.

```rust
// Cargo: objc2 = "0.6.5"; objc2-foundation/objc2-app-kit = "0.3.2", default-features = false,
// app-kit features: std NSStatusBar NSStatusItem NSStatusBarButton NSButton NSControl NSView
// NSResponder NSWindow NSScreen NSImage NSCell NSGraphics
struct TargetIvars { tx: async_channel::Sender<Anchor> }

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct StatusTarget;
    unsafe impl NSObjectProtocol for StatusTarget {}
    impl StatusTarget {
        #[unsafe(method(clicked:))]
        fn clicked(&self, sender: &AnyObject) {
            let win: Option<Retained<NSWindow>> = unsafe { msg_send![sender, window] };
            if let Some(a) = win.and_then(|w| anchor_for(&w.frame(), self.mtm())) {
                let _ = self.ivars().tx.try_send(a);   // hop into GPUI via a channel
            }
        }
    }
);

fn install_status_item(tx: async_channel::Sender<Anchor>) -> (Retained<NSStatusItem>, Retained<StatusTarget>) {
    let mtm = MainThreadMarker::new().unwrap();
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let target = StatusTarget::alloc(mtm).set_ivars(TargetIvars { tx });
    let target: Retained<StatusTarget> = unsafe { msg_send![super(target), init] };
    let button = item.button(mtm).unwrap();
    if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        ns_string!("bird"), Some(ns_string!("Kestrel"))) { img.setTemplate(true); button.setImage(Some(&img)); }
    unsafe { button.setTarget(Some(&target)); button.setAction(Some(sel!(clicked:))); }
    (item, target)   // keep both alive for the app's lifetime
}
```

**Getting the anchor (status item frame → GPUI coordinates).** `button.window().frame()` is in global Cocoa coordinates, with the origin at the bottom-left of the primary display. GPUI window bounds are **per display with a top-left origin**: `MacDisplay::bounds()` returns `origin: 0,0`, and window creation adds `screen.frame.origin` (`window.rs:1104`).

```rust
fn anchor_for(btn: &NSRect, mtm: MainThreadMarker) -> Option<Anchor> {
    let mid_x = btn.origin.x + btn.size.width / 2.0;
    for s in NSScreen::screens(mtm).iter() {
        let f = s.frame();
        if mid_x >= f.origin.x && mid_x < f.origin.x + f.size.width {
            let top = f.origin.y + f.size.height;
            return Some(Anchor { display: screen_number(&s),          // deviceDescription["NSScreenNumber"]
                                 x: (btn.origin.x - f.origin.x) as f32,
                                 y: (top - btn.origin.y) as f32,      // = bottom edge of the menu bar
                                 w: btn.size.width as f32 });
        }
    }
    None
}
// then: WindowOptions { window_bounds: Windowed(Bounds{ origin: point(x_centered, anchor.y + 6), .. }),
//                       display_id: Some(DisplayId::new(anchor.display as u64)), kind: PopUp, titlebar: None,
//                       window_background: Transparent, focus: true, is_movable: false, .. }
```

On macOS 26+, `NSScreen.CGDirectDisplayID` is a direct property (present in objc2-app-kit 0.3.2). The `deviceDescription["NSScreenNumber"]` lookup used here works on every supported version.

**Hiding the Dock icon.**
* **[M]** `cx.set_activation_policy(ActivationPolicy::Accessory)` is a first-class GPUI API (`app.rs:2370`; the docs name "a menu bar utility" as the use case). `lsappinfo` reported `type="UIElement"`.
* For the shipped `.app`, also set `LSUIElement = true` in Info.plist. GPUI only applies `Accessory` before the run loop starts if it is set before `run` (`platform.rs:545`). Calling it inside `run` can cause a brief Dock flash; the plist key avoids that.

**Closing on click-outside [M].** The prototype uses `cx.observe_window_activation(window, |_, w, _| if !w.is_window_active() { w.remove_window() })`, which closes the panel when it resigns key. The test was `open -a Finder`, and the panel closed. Edge case: clicking the status item while the popover is open makes the panel resign and then the click reopens it. Debounce this ("closed < 250 ms ago → don't reopen") or compare the click time.
* Alternative: `NSEvent.addGlobalMonitorForEventsMatchingMask(LeftMouseDown|RightMouseDown)`. It needs no permission for mouse events. Add it only if the key-loss approach misbehaves with non-activating panels.

### Alternatives considered

| Option | Pros | Cons | Why not |
|---|---|---|---|
| `tray-icon` 0.28.0 ([tauri-apps/tray-icon](https://github.com/tauri-apps/tray-icon), released 2026-12-03) | Cross-platform (Win32, Linux `libappindicator`/`ksni`), menus via `muda` | Pulls `muda` 0.22 (a menu library Kestrel doesn't need, since the menu is a GPUI popover), `crossbeam-channel`, `png`. Its own event channel needs bridging into GPUI. Rect reporting is coarse | The macOS version is about 70 LOC by hand. **Use it for the Windows/Linux backends only.** |
| `muda` alone | Native menus | Not needed | — |
| A native `NSMenu` instead of a popover | Zero UI code | Doesn't match the design (rich popover) | — |

### Revisit when
GPUI adds a tray API, or a right-click native `NSMenu` becomes necessary (then about 30 more LOC with `NSMenu`/`NSMenuItem`; GPUI already enables those app-kit features).

---

## 4. Notch and multi-display awareness

### Measured on this MacBook Air (built-in display, notched) [M]
```
frame=1470×956  visibleFrame.y+h=923  →  menu bar height = 33 pt
safeAreaInsets.top = 32
auxiliaryTopLeftArea  = { x: 0,     y: 924, w: 645.5, h: 32 }
auxiliaryTopRightArea = { x: 824.5, y: 924, w: 645.5, h: 32 }
⇒ notch: x = 645.5 … 824.5 (179 pt wide), 32 pt tall
NSStatusBar.thickness = 22   ← legacy value; do NOT use for layout
```
* Non-notched displays and external monitors: `safeAreaInsets.top == 0`, and `auxiliaryTop*Area` is `NSZeroRect`. Compute the menu bar height as `frame.maxY - visibleFrame.maxY` (24 pt on non-notched macOS 11+ displays per Apple HIG; I could not measure it, since no external display was attached). It is 0 when the menu bar auto-hides.
* API availability: `safeAreaInsets` macOS 12.0+ ([Apple docs](https://developer.apple.com/documentation/appkit/nsscreen/safeareainsets)); `auxiliaryTopLeftArea`/`auxiliaryTopRightArea` macOS 12.0+. **[R]**
* The menu bar appears on every display when "Displays have separate Spaces" is on, and the status item shows on the active one. `anchor_for` picks the screen from the button's x, so this works.

### HUD flush around the notch (KestrelVoiceHUD.png)

The render shows a black pill whose centre segment is the notch itself, with a waveform on the left wing and a timer plus Esc on the right wing, at y=0 inside the menu bar.

**Finding [M]:** a GPUI `PopUp` requested at `y = 0` was placed at **y = 33**, below the menu bar. AppKit's `constrainFrameRect:toScreen:` clamps **titled** windows, and GPUI always sets `NSWindowStyleMask::Titled`. Calling `setFrame:display:` afterwards was **still clamped** (Cocoa y = 891). Switching the style mask to **borderless + non-activating** fixed it: the frame landed at Cocoa y = 924 (flush with the top) and the screenshot showed the pill hugging the notch.

```rust
// after cx.open_window(..PopUp..) — in the build closure
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
if let Ok(wh) = window.window_handle() { if let RawWindowHandle::AppKit(ak) = wh.as_raw() {
    let view = ak.ns_view.as_ptr() as *mut AnyObject;
    let w: Option<Retained<NSWindow>> = unsafe { msg_send![view, window] };
    if let Some(w) = w {
        let _: () = unsafe { msg_send![&*w, setStyleMask: 1usize << 7] }; // Borderless|NonactivatingPanel
        let top = screen.frame().origin.y + screen.frame().size.height;
        let l = screen.auxiliaryTopLeftArea(); let r = screen.auxiliaryTopRightArea();
        let notch_x = l.origin.x + l.size.width; let notch_w = r.origin.x - notch_x;
        let h = screen.safeAreaInsets().top;              // 32 on this Mac
        let wing = 90.0;
        w.setFrame_display(NSRect::new(NSPoint::new(screen.frame().origin.x + notch_x - wing, top - h),
                                       NSSize::new(notch_w + 2.0*wing, h)), true);
        w.setIgnoresMouseEvents(true);  // if the HUD is display-only (let Esc be a global key)
    }
}}
```
* Draw the pill with `rounded_b_xl()` and a pure black (#000) fill so it merges with the physical notch. Put the waveform in the left wing and the timer/Esc in the right; leave the notch segment empty.
* Re-test after each GPUI upgrade. Changing the style mask under GPUI is unsupported: it worked for a static HUD, but resizing or traffic-light code paths might touch the titlebar container. An alternative is a separate tiny `NSPanel` whose content view hosts GPUI's view; that is more FFI.
* **Non-notched or external display:** no notch exists, so draw a compact centred pill directly *under* the menu bar (y = menu-bar height + 6). That is a plain `PopUp` and needs no FFI. Alternatively, mimic the notch at the top centre with the borderless trick: width 180 + 2×wing, height = menu bar height. Choose the display under the mouse or the one with the key window, rather than always the primary.
* **Screen changes:** `cx.observe_displays(|event, cx| …)` (GPUI, `app.rs:2010`) covers connect, disconnect and changes. It is driven by `NSApplicationDidChangeScreenParametersNotification` internally. Recompute the anchor and notch geometry on every event, and close the open popovers or HUDs on `Removed`.

### Risks
Clamping behaviour could change in GPUI or AppKit. Full-screen apps hide the menu bar: the `PopUp` collection behaviour includes `FullScreenAuxiliary`, so the HUD should still show; not measured.

### Revisit when
GPUI exposes a borderless or "overlay" window option, or `Window::set_bounds` with unclamped semantics.

---

## 5. Launch at login

### Recommended: `SMAppService.mainAppService` via `objc2-service-management` 0.3.2 (released 2025-10-04)

macOS 13.0+ ([Apple docs](https://developer.apple.com/documentation/servicemanagement/smappservice/mainapp)). The API surface, verified in the crate source: `mainAppService()`, `registerAndReturnError()`, `unregisterAndReturnError()`, `status() -> SMAppServiceStatus`, `openSystemSettingsLoginItems()`.

```rust
// objc2-service-management = { version = "0.3.2", default-features = false, features = ["std", "SMAppService"] }
use objc2_service_management::{SMAppService, SMAppServiceStatus};
pub fn set_launch_at_login(on: bool) -> Result<(), String> {
    let svc = unsafe { SMAppService::mainAppService() };
    let r = unsafe { if on { svc.registerAndReturnError() } else { svc.unregisterAndReturnError() } };
    r.map_err(|e| e.localizedDescription().to_string())
}
pub fn launch_at_login() -> bool {
    unsafe { SMAppService::mainAppService().status() } == SMAppServiceStatus::Enabled
}
// RequiresApproval → call SMAppService::openSystemSettingsLoginItems()
```
This is about 25 LOC. It only works from a signed `.app` bundle, not a bare `cargo run` binary; I did not measure it for that reason.

### Alternatives considered

| Option | Pros | Cons | Why not |
|---|---|---|---|
| `smappservice-rs` 0.1.3 (last release 2025-05-27, last commit 2025-05-27) | Small wrapper | Stale for 19 months, and adds nothing over objc2 | — |
| `auto-launch` 0.6.1 (2026-12-04) | Cross-platform (Windows registry, Linux `.desktop`) | Pulls `dirs`, `os_info`, `smappservice-rs`, `windows-registry` | Use it only as a reference for the Windows/Linux backends. Each is about 30 LOC by hand. |
| LaunchAgent plist | Works pre-13 | Deprecated pattern, user-visible plist | macOS 13+ is fine |

### Revisit when
You need to support macOS < 13, which would need a LaunchAgent fallback.

---

## 6. Fonts

| Font | File (static) | Size | License |
|---|---|---|---|
| DM Sans Medium / SemiBold / Bold | `googlefonts/dm-fonts` `Sans/fonts/ttf` | 78,124 / 78,404 / 78,356 B | OFL 1.1 |
| DM Sans variable (opsz,wght) | `google/fonts ofl/dmsans` | 240,164 B | OFL 1.1 |
| Geist Regular | `vercel/geist-font` v1.10.0 (2026-12-10) | 126,048 B (woff2 45 KB, which GPUI can't load) | OFL 1.1 |
| Geist variable | `google/fonts ofl/geist` | 169,056 B | OFL 1.1 |
| DM Mono Medium | `google/fonts ofl/dmmono` | 50,360 B | OFL 1.1 |

**[M]** Embedding DM Sans Medium + SemiBold, Geist Regular and DM Mono Medium (333 KB) with `include_bytes!` + `add_fonts` grew the binary by **+330 KB**. The physical footprint did not change (28.2 MB with and without), because the font pages are file-backed. All three families rendered correctly. The `⌘⇧` glyphs fall back to the system font, which is fine.

**Recommendation.**
* **Bundle the four static files above** (about 333 KB raw). Optionally subset them to Latin + punctuation + arrows with `pyftsubset` at build time, which should give about 120 KB total (estimate, not measured: fontTools isn't installed here).
* **Use static, not variable, fonts.** In 0.3.0 the macOS text system draws variable fonts only at their named instances. [gpui#419](https://github.com/zed-industries/gpui/issues/419) was fixed by [PR #477](https://github.com/zed-industries/gpui/pull/477) on 2026-12-15, which is unreleased.
* Offer a "Use system font" setting (`.SystemUIFont`, mono `Menlo`). **[M]** Note: the family name **"SF Mono" did not resolve**; it fell back to the proportional system font. SF Mono is not a public system font (it ships inside Terminal/Xcode), so "SF Mono" can't be the bundle-free fallback. Use `Menlo` or bundle DM Mono.
* The OFL allows embedding in an app binary. Ship `OFL.txt` for each family in `Kestrel.app/Contents/Resources/` or the About panel.

### Revisit when
GPUI releases #477 (then a single variable DM Sans at 240 KB could replace three statics at 235 KB, which is not worth it), or the binary-size budget gets tight (then subset the fonts).

---

## 7. Cross-platform outlook (December 2026)

**GPUI status [R].** The README says it "runs natively on macOS, Windows, Linux, and FreeBSD, and in the browser via WebAssembly. iOS support is experimental."
* **Windows:** Win32 + Direct3D 11 + DirectWrite (`gpui_platform_windows`, `gpui_renderer_d3d11`), with active fixes (commits on 2026-12-19). Mica backdrops are available via `WindowBackgroundAppearance::MicaBackdrop`.
* **Linux:** Wayland and X11 (enable the `wayland`/`x11` features), rendered by wgpu (Vulkan). `WindowKind::LayerShell` is useful for a notch-less HUD or overlay on Wayland. The README recommends optional `[patch]` entries for `calloop`/`khronos-egl`.

**Tray and hotkeys outside macOS.**

| Need | Windows | Linux |
|---|---|---|
| Tray | `tray-icon` 0.28.0 (Win32 `Shell_NotifyIcon`) | `tray-icon` (`libappindicator` or `ksni`/StatusNotifierItem); GNOME needs the AppIndicator extension |
| Global hotkey | `global-hotkey` 0.11.0 (2026-12-03, `RegisterHotKey`) | `global-hotkey` (X11 only); on Wayland use the `org.freedesktop.portal.GlobalShortcuts` portal |
| Autostart | Registry `Run` key (hand-rolled or `auto-launch`) | XDG `~/.config/autostart/*.desktop` |

**Suggested structure.** GPUI already abstracts windows, so the trait only covers what GPUI doesn't.

```rust
// crates/kestrel-platform/src/lib.rs
pub struct Anchor { pub display: u64, pub x: f32, pub y: f32, pub w: f32 }   // GPUI per-display coords
pub struct TopInsets { pub menubar_h: f32, pub notch: Option<(f32, f32)> }    // notch x, width

pub enum ShellEvent { StatusClicked(Anchor), StatusRightClicked(Anchor), Hotkey(HotkeyId) }

pub trait Shell: 'static {
    fn install_status_item(&mut self, icon: StatusIcon, tx: async_channel::Sender<ShellEvent>) -> anyhow::Result<()>;
    fn set_status_icon(&mut self, icon: StatusIcon);          // e.g. "recording" tint
    fn top_insets(&self, display: u64) -> TopInsets;
    fn make_overlay(&self, window: &gpui::Window);            // borderless/unclamped (mac FFI; Wayland layer-shell)
    fn set_launch_at_login(&self, on: bool) -> anyhow::Result<()>;
    fn launch_at_login(&self) -> bool;
}

#[cfg(target_os = "macos")]   mod mac;      // objc2 (about 300 LOC total)
#[cfg(target_os = "windows")] mod windows;  // tray-icon, global-hotkey, registry
#[cfg(target_os = "linux")]   mod linux;    // tray-icon(ksni), portals, xdg autostart
pub fn shell() -> Box<dyn Shell> { /* cfg-select */ }
```
* Feature modules (Voice, Capture, Awake, Clipboard, and later the Launcher) depend only on `kestrel-platform` traits and `gpui`, never on `objc2`.
* Keep `objc2*` dependencies under `[target.'cfg(target_os = "macos")'.dependencies]` and `tray-icon`/`global-hotkey` under the non-mac targets, so macOS builds never compile them.

### Revisit when
You start the Windows/Linux port. Re-check `tray-icon`'s Linux backend at that point, since GNOME support moves.

---

## 8. objc2 family

| Crate | Latest | Released | Note |
|---|---|---|---|
| `objc2` | 0.6.5 | 2026-10-05 | 0.5.3 was released the same day (maintenance) |
| `objc2-foundation` | 0.3.2 | 2025-10-04 | GPUI pins `=0.3.2` |
| `objc2-app-kit` | 0.3.2 | 2025-10-04 | — |
| `objc2-service-management` | 0.3.2 | 2025-10-04 | — |
| `block2` | 0.6.2 | 2025-10-04 | — |
| `dispatch2` | 0.3.1 | 2026-02-26 | — |

The [madsmtm/objc2](https://github.com/madsmtm/objc2) repo is active (last commits 2026-12-10, "Update to Xcode 27.2"), so a 0.4 framework-crate release with macOS 27 SDK bindings is likely soon.

**Feature-flag approach.** The `objc2-app-kit` default features enable *every* class, which is a large compile. Use:

```toml
[target.'cfg(target_os = "macos")'.dependencies]
objc2 = "0.6.5"
objc2-foundation = { version = "0.3.2", default-features = false, features = ["std", "NSString", "NSGeometry", "NSDictionary", "NSValue", "NSArray", "NSObject"] }
objc2-app-kit = { version = "0.3.2", default-features = false, features = ["std", "NSStatusBar", "NSStatusItem", "NSStatusBarButton", "NSButton", "NSControl", "NSView", "NSResponder", "NSWindow", "NSScreen", "NSImage", "NSCell", "NSGraphics"] }
objc2-service-management = { version = "0.3.2", default-features = false, features = ["std", "SMAppService"] }
```

* **Match GPUI's versions exactly** (`objc2-foundation =0.3.2`, `objc2-app-kit 0.3.2`) so Cargo unifies them into the same crate. GPUI already enables most of the AppKit classes Kestrel needs (`NSApplication, NSButton, NSCell, NSControl, NSEvent, NSImage, NSMenu, NSPanel, NSPasteboard, NSScreen, NSView, NSVisualEffectView, NSWindow, NSWorkspace…`). **[R]** Kestrel's extra features add only a few generated modules, and the binary grew by 33 KB. **[M]**
* Upgrade objc2 in lockstep with GPUI. Bumping to objc2-app-kit 0.4 before GPUI does would compile two copies.

### Revisit when
GPUI moves to objc2 frameworks 0.4. Bump in the same PR.

---

## Open risks (cross-cutting)
1. **GPUI churn.** 34 breaking changes are queued. Isolate GPUI calls and pin with `=`.
2. **The borderless-mask hack for the notch HUD** is outside GPUI's contract. It is about 10 LOC, behind `Shell::make_overlay`, with a fallback to the under-menu-bar pill.
3. **Footprint budget.** The measured 11.5 MB with no window and about 20–24 MB after a window has been shown leaves little headroom under 25 MB. Close popovers with `remove_window()` instead of hiding them; footprint dropped from 28.6 to 20.5 MB after closing. Keep image and screenshot buffers out of the GPUI sprite atlas when not visible.
4. **Disk and build cost.** Fat LTO over 263 crates. CI caching is essential.
