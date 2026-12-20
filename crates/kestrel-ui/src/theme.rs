//! Color, spacing, radius and motion tokens from `design/stitch/DESIGN.md`.

use gpui::{App, Global, Hsla, Pixels, WindowAppearance, px, rgb};
use std::time::Duration;

/// User preference: follow macOS or force a palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Material-style roles exactly as named in DESIGN.md.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub tertiary: Hsla,
    pub tertiary_container: Hsla,
    pub on_tertiary_container: Hsla,
    pub error: Hsla,
    pub surface: Hsla,
    pub surface_container_lowest: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
    /// Background of the "accent" pill/button: primary in light, tertiary-container in dark.
    pub accent: Hsla,
    pub on_accent: Hsla,
    /// Text links/actions ("Dictate", "Filter"): primary in light, tertiary in dark.
    pub action: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// macOS default accent (`NSColor.controlAccentColor`, blue) when the system value is unknown.
pub const DEFAULT_ACCENT: u32 = 0x007AFF;

/// Mix two 0xRRGGBB colours: `t` = 0 → `a`, 1 → `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |v: u32, s: u32| ((v >> s) & 0xFF) as f32;
    let m = |s: u32| {
        ((ch(a, s) + (ch(b, s) - ch(a, s)) * t)
            .round()
            .clamp(0.0, 255.0) as u32)
            << s
    };
    m(16) | m(8) | m(0)
}

/// WCAG relative-luminance contrast ratio between two 0xRRGGBB colours.
pub fn contrast(a: u32, b: u32) -> f32 {
    let lum = |v: u32| {
        let f = |s: u32| {
            let x = ((v >> s) & 0xFF) as f32 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Move `color` toward `toward` in small steps until it reaches `target` contrast against
/// every colour in `bgs` (keeps the hue, just as far as needed; ADR-0046).
pub fn ensure_contrast(mut color: u32, bgs: &[u32], target: f32, toward: u32) -> u32 {
    for _ in 0..40 {
        if bgs.iter().all(|&bg| contrast(color, bg) >= target) {
            break;
        }
        color = mix(color, toward, 0.06);
    }
    color
}

/// The user's macOS accent colour, published by the app shell (ADR-0046).
#[derive(Clone, Copy, Debug)]
pub struct SystemAccent(pub u32);
impl Global for SystemAccent {}

/// How the shell reads the live accent (kestrel-ui stays OS-free).
#[derive(Clone, Copy)]
pub struct AccentSource(pub fn() -> Option<u32>);
impl Global for AccentSource {}

/// Raw hex values behind a palette, so contrast can be unit-tested.
#[derive(Clone, Copy, Debug)]
pub struct Swatches {
    pub canvas: u32,
    pub sunken: u32,
    pub card: u32,
    pub hover: u32,
    pub selected: u32,
    pub hairline: u32,
    pub control_border: u32,
    pub text: u32,
    pub text_secondary: u32,
    /// Selection, primary buttons, active chips.
    pub accent_fill: u32,
    pub on_accent: u32,
    /// Links, live indicators, caret.
    pub accent_text: u32,
    /// Strongest mark: checked boxes, focus.
    pub strong: u32,
    pub on_strong: u32,
    pub error: u32,
}

impl Swatches {
    /// Neutral macOS-style dark mode (measured system values: window #1E1E1E, labels at
    /// 85 % / 55 % white, separators 10 %). Elevation gets lighter as it rises.
    pub fn dark(accent: Option<u32>) -> Self {
        let base = Self {
            canvas: 0x1E1E1E,
            sunken: 0x191919,
            card: 0x262626,
            hover: 0x2E2E2E,
            selected: 0x383838,
            hairline: 0x363636,
            control_border: 0x707070,
            text: 0xE3E3E3,
            text_secondary: 0x9C9C9C,
            // Graphite (default): monochrome. Selection is a soft lighter pill, links read
            // as primary text, the strongest mark is near-white (ADR-0047).
            accent_fill: 0x454545,
            on_accent: 0xF5F5F5,
            accent_text: 0xE3E3E3,
            strong: 0xE3E3E3,
            on_strong: 0x1E1E1E,
            error: 0xFF453A,
        };
        match accent {
            None => base,
            Some(a) => Self {
                // Darken the accent for fills until white labels clear 4.5:1 (macOS does
                // the same: selectedContentBackground #0059D1 for #007AFF).
                accent_fill: ensure_contrast(a, &[0xFFFFFF], 4.5, 0x000000),
                on_accent: 0xFFFFFF,
                accent_text: ensure_contrast(
                    mix(a, 0xFFFFFF, 0.2),
                    &[0x1E1E1E, 0x262626, 0x2E2E2E],
                    4.5,
                    0xFFFFFF,
                ),
                strong: ensure_contrast(
                    mix(a, 0xFFFFFF, 0.2),
                    &[0x1E1E1E, 0x262626, 0x2E2E2E],
                    4.5,
                    0xFFFFFF,
                ),
                on_strong: 0x1E1E1E,
                ..base
            },
        }
    }

    /// Apple light: #F5F5F7 canvas, white cards, #1D1D1F / #6E6E73 text.
    pub fn light(accent: Option<u32>) -> Self {
        let base = Self {
            canvas: 0xF5F5F7,
            sunken: 0xFFFFFF,
            card: 0xFFFFFF,
            hover: 0xEDEDF0,
            selected: 0xE3E3E7,
            hairline: 0xDEDEE2,
            control_border: 0x86868B,
            text: 0x1D1D1F,
            text_secondary: 0x636368,
            // Graphite (default): ink-grey pills, near-black strongest mark.
            accent_fill: 0x48484A,
            on_accent: 0xFFFFFF,
            accent_text: 0x1D1D1F,
            strong: 0x1D1D1F,
            on_strong: 0xFFFFFF,
            error: 0xD70015,
        };
        match accent {
            None => base,
            Some(a) => Self {
                accent_fill: ensure_contrast(a, &[0xFFFFFF], 4.5, 0x000000),
                on_accent: 0xFFFFFF,
                accent_text: ensure_contrast(a, &[0xF5F5F7, 0xFFFFFF, 0xEDEDF0], 4.5, 0x000000),
                strong: ensure_contrast(a, &[0xFFFFFF], 4.5, 0x000000),
                on_strong: 0xFFFFFF,
                ..base
            },
        }
    }
}

impl Palette {
    pub fn from_swatches(s: &Swatches) -> Self {
        Self {
            primary: c(s.strong),
            on_primary: c(s.on_strong),
            secondary_container: c(s.selected),
            on_secondary_container: c(s.text),
            tertiary: c(s.accent_text),
            tertiary_container: c(s.accent_fill),
            on_tertiary_container: c(s.on_accent),
            error: c(s.error),
            surface: c(s.canvas),
            surface_container_lowest: c(s.sunken),
            surface_container_low: c(s.card),
            surface_container: c(s.hover),
            surface_container_high: c(s.selected),
            on_surface: c(s.text),
            on_surface_variant: c(s.text_secondary),
            outline: c(s.control_border),
            outline_variant: c(s.hairline),
            accent: c(s.accent_fill),
            on_accent: c(s.on_accent),
            action: c(s.accent_text),
        }
    }

    pub fn light() -> Self {
        Self::from_swatches(&Swatches::light(None))
    }

    pub fn dark() -> Self {
        Self::from_swatches(&Swatches::dark(None))
    }
}

/// 4px-based spacing scale.
pub mod space {
    use gpui::{Pixels, px};
    pub const XS: Pixels = px(4.);
    pub const SM: Pixels = px(8.);
    pub const MD: Pixels = px(12.);
    pub const LG: Pixels = px(16.);
    pub const XL: Pixels = px(24.);
    pub const SECTION: Pixels = px(32.);
}

/// Corner radii: 12px shells, 8px cards, 6px buttons/keycaps.
pub mod radius {
    use gpui::{Pixels, px};
    pub const SM: Pixels = px(4.);
    pub const DEFAULT: Pixels = px(6.);
    pub const MD: Pixels = px(8.);
    pub const LG: Pixels = px(12.);
    pub const XL: Pixels = px(16.);
}

pub mod motion {
    use super::Duration;
    pub const STATE_CHANGE: Duration = Duration::from_millis(100);
    pub const SURFACE_ENTER: Duration = Duration::from_millis(180);
    pub const SURFACE_EXIT: Duration = Duration::from_millis(120);
}

pub const HAIRLINE: Pixels = px(1.);

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,
    pub is_dark: bool,
    pub colors: Palette,
}

impl Global for Theme {}

impl Theme {
    pub fn resolve(mode: ThemeMode, system: WindowAppearance) -> Self {
        let is_dark = match mode {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => matches!(
                system,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        Self {
            mode,
            is_dark,
            colors: if is_dark {
                Palette::dark()
            } else {
                Palette::light()
            },
        }
    }

    /// Resolve with the user's macOS accent colour.
    pub fn resolve_with_accent(
        mode: ThemeMode,
        system: WindowAppearance,
        accent: Option<u32>,
    ) -> Self {
        let mut t = Self::resolve(mode, system);
        t.colors = Palette::from_swatches(&if t.is_dark {
            Swatches::dark(accent)
        } else {
            Swatches::light(accent)
        });
        t
    }

    pub fn install(mode: ThemeMode, cx: &mut App) {
        let accent = cx.try_global::<SystemAccent>().map(|a| a.0);
        let theme = Self::resolve_with_accent(mode, cx.window_appearance(), accent);
        cx.set_global(theme);
    }

    /// Re-resolve against the current system appearance (call when it changes).
    pub fn refresh(cx: &mut App) {
        if let Some(accent) = cx.try_global::<AccentSource>().and_then(|s| (s.0)()) {
            cx.set_global(SystemAccent(accent));
        }
        let mode = cx.try_global::<Self>().map(|t| t.mode).unwrap_or_default();
        Self::install(mode, cx);
        cx.refresh_windows();
    }

    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>()
            .copied()
            .unwrap_or_else(|| Self::resolve(ThemeMode::System, cx.window_appearance()))
    }
}

#[cfg(test)]
mod contrast_tests {
    use super::*;

    /// Every text/background pair the components actually use must pass WCAG AA
    /// (4.5:1 text, 3:1 controls), in both appearances, for common macOS accents.
    #[test]
    fn palettes_pass_wcag_aa() {
        // Default graphite (None), then blue, purple, pink, red, orange, yellow, green, graphite.
        let accents = [
            None,
            Some(0x007AFF),
            Some(0x953D96),
            Some(0xF74F9E),
            Some(0xE0383E),
            Some(0xF7821B),
            Some(0xFCB827),
            Some(0x62BA46),
            Some(0x8C8C8C),
        ];
        for accent in accents {
            for (name, s) in [
                ("dark", Swatches::dark(accent)),
                ("light", Swatches::light(accent)),
            ] {
                for bg in [s.canvas, s.card, s.hover] {
                    assert!(contrast(s.text, bg) >= 7.0, "{name} text on {bg:06X}");
                    assert!(
                        contrast(s.text_secondary, bg) >= 4.5,
                        "{name} secondary on {bg:06X}"
                    );
                }
                for bg in [s.canvas, s.card] {
                    assert!(
                        contrast(s.control_border, bg) >= 3.0,
                        "{name} control border on {bg:06X}"
                    );
                    assert!(
                        contrast(s.accent_text, bg) >= 4.5,
                        "{name} accent text {accent:?} on {bg:06X}"
                    );
                }
                assert!(
                    contrast(s.on_accent, s.accent_fill) >= 4.5,
                    "{name} label on accent {accent:?}"
                );
                assert!(
                    contrast(s.on_strong, s.strong) >= 4.5,
                    "{name} mark on strong {accent:?}"
                );
                assert!(
                    contrast(s.strong, s.card) >= 3.0,
                    "{name} strong vs card {accent:?}"
                );
                assert!(
                    contrast(s.on_accent, s.accent_fill) >= 4.5,
                    "{name} pill label {accent:?}"
                );
            }
        }
        // The default blue keeps button labels at AA body-text contrast.
        assert!(contrast(0xFFFFFF, Swatches::dark(Some(DEFAULT_ACCENT)).accent_fill) >= 4.5);
    }

    #[test]
    fn mix_endpoints() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0.0), 0x000000);
        assert_eq!(mix(0x000000, 0xFFFFFF, 1.0), 0xFFFFFF);
        assert_eq!(mix(0x007AFF, 0x000000, 0.25), 0x005CBF);
        // Already-passing colours are left alone.
        assert_eq!(
            ensure_contrast(0x000000, &[0xFFFFFF], 4.5, 0x000000),
            0x000000
        );
    }
}

// ---- capture: frozen-screen overlay and annotation tokens (Phase 3, ADR-0028)
pub mod capture {
    use super::{Palette, c};
    use gpui::Hsla;

    /// Annotation ink (DESIGN.md `accent-cobalt`). Identical in light and dark because it
    /// is drawn onto the screenshot itself.
    pub fn ink() -> Hsla {
        c(0x2563EB)
    }
    /// Dim layer over the frozen screen outside the selection.
    pub fn scrim() -> Hsla {
        Palette::dark().surface_container_lowest.opacity(0.45)
    }
    /// Selection outline, crosshair and size label text over the frozen screen.
    pub fn selection() -> Hsla {
        Palette::dark().on_surface
    }
    /// Background of the W×H label next to the selection.
    pub fn label_bg() -> Hsla {
        Palette::dark().surface_container_lowest.opacity(0.85)
    }
    /// Arrow and box stroke width, in points (scaled by the image's pixel density).
    pub const STROKE: f32 = 3.0;
    /// Pixelate block size for redactions, in points.
    pub const PIXELATE_BLOCK: f32 = 8.0;
    /// Drags shorter than this (points) count as a click.
    pub const MIN_DRAG: f32 = 4.0;
}

// ---- launcher: ⌘Space window (design: `KestrelSpotlightLauncher`, ADR-0073)
pub mod launcher {
    use gpui::{Pixels, px};

    /// Window width (the design's `max-w-xl`).
    pub const WIDTH: f32 = 576.;
    /// Window height: search bar, filter chips, about eight result rows, footer.
    pub const HEIGHT: f32 = 560.;
    /// Share of the free space above the window on the active display: keeps it in
    /// the upper third, like Spotlight.
    pub const TOP_SHARE: f32 = 0.3;
    /// Kestrel glyph tile in the search bar.
    pub const LOGO_TILE: Pixels = px(28.);
    pub const LOGO_ICON: f32 = 14.;
    pub const SEARCH_ICON: f32 = 18.;
    /// Row icon tile (`w-8 h-8`) and the glyph inside it.
    pub const TILE: Pixels = px(32.);
    pub const TILE_ICON: f32 = 18.;
    /// App icon bitmap side in pixels: the 32 pt tile on a 2× display.
    pub const APP_ICON_PX: u32 = 64;
    /// Static caret (no blink timer: an idle open window costs no frames).
    pub const CARET_W: Pixels = px(1.5);
    pub const CARET_H: Pixels = px(16.);
    /// Vertical padding of chips and hint badges (`py-0.5` / `py-1`).
    pub const CHIP_PAD_Y: Pixels = px(2.);
}
