//! Kestrel design system (ADR-0006): `design/stitch/DESIGN.md` tokens as Rust, the bundled
//! fonts (ADR-0013), embedded icons, and the small set of components every surface shares.
//!
//! Views must take colors, sizes and fonts from here — never hard-code them.

pub mod components;
pub mod line_edit;
pub mod text_field;
pub mod theme;
pub mod typography;

pub use theme::{Palette, Theme, ThemeMode};
pub use typography::Typography;

use gpui::{App, AssetSource, SharedString};
use std::borrow::Cow;

pub const FONT_SANS: &str = "DM Sans";
pub const FONT_BODY: &str = "Geist";
pub const FONT_MONO: &str = "DM Mono";

const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/DMSans-Medium.ttf"),
    include_bytes!("../assets/fonts/DMSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/DMMono-Medium.ttf"),
];

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*
        ];
    };
}
icons!(
    "capture",
    "check",
    "clipboard",
    "code",
    "coffee",
    "command",
    "file",
    "gear",
    "image",
    "kestrel",
    "kestrel-filled",
    "link",
    "mic",
    "pin",
    "power",
    "search",
    "sliders",
    "text",
    "trash",
    // ---- capture (Phase 3)
    "arrow-up-right",
    "chevrons-up-down",
    "copy",
    "crop",
    "monitor",
    "pencil",
    "redact",
    "scan-text",
    "square",
    // ---- launcher (ADR-0073)
    "app-window",
    "folder",
    "package",
);

/// Raw SVG bytes of the app logo, used for the menu-bar template image.
pub fn logo_filled_svg() -> &'static [u8] {
    ICONS
        .iter()
        .find(|(p, _)| *p == "icons/kestrel-filled.svg")
        .map(|(_, b)| *b)
        .unwrap_or_default()
}

pub fn logo_svg() -> &'static [u8] {
    ICONS
        .iter()
        .find(|(p, _)| *p == "icons/kestrel.svg")
        .map(|(_, b)| *b)
        .unwrap_or_default()
}

/// Path for `gpui::svg().path(..)`, e.g. `icon_path("mic")`.
pub fn icon_path(name: &str) -> SharedString {
    format!("icons/{name}.svg").into()
}

/// Embedded assets (icons). Passed to `Application::with_assets`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, b)| Cow::Borrowed(*b)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

/// Register fonts and install the theme global. Call once at startup.
pub fn init(mode: ThemeMode, cx: &mut App) {
    if let Err(err) = cx
        .text_system()
        .add_fonts(FONTS.iter().map(|b| Cow::Borrowed(*b)).collect())
    {
        eprintln!("kestrel-ui: failed to register fonts: {err:#}");
    }
    Theme::install(mode, cx);
}

/// Dev aid: `KESTREL_RENDER_TIMING=1` logs how long building each view's element tree takes
/// (the part of a frame our code controls; GPUI layout/paint come after). Only in debug
/// builds and with the `dev-hooks` feature (ADR-0061); otherwise a no-op.
pub struct RenderTimer(Option<(&'static str, std::time::Instant)>);

impl RenderTimer {
    pub fn start(name: &'static str) -> Self {
        if !cfg!(any(debug_assertions, feature = "dev-hooks")) {
            return Self(None);
        }
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let on = *ON.get_or_init(|| std::env::var_os("KESTREL_RENDER_TIMING").is_some());
        Self(on.then(|| (name, std::time::Instant::now())))
    }
}

impl Drop for RenderTimer {
    fn drop(&mut self) {
        if let Some((name, t)) = self.0 {
            eprintln!(
                "render {name}: {:.2} ms",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}

/// Standard window shortcuts. Kestrel has no app menu (an accessory app), so macOS does
/// not route ⌘W/⌘Q/⌘, by itself; `kestrel-app` binds them for every element inside a
/// [`actions::CONTEXT`] key context, and views handle [`actions::CloseWindow`] when they
/// need to clean up on close.
pub mod actions {
    gpui::actions!(kestrel, [CloseWindow, Quit, OpenSettings]);
    /// Key context every Kestrel window's focused root carries.
    pub const CONTEXT: &str = "KestrelWindow";
    /// Added while a shortcut is being recorded, so ⌘W/⌘Q/⌘, can be recorded.
    pub const RECORDING: &str = "KestrelRecording";
}
