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
    /// Persistent windows (settings, first run): always opaque.
    pub surface: Hsla,
    /// Transient panels: a tint over the window's glass, or opaque without it (ADR-0076).
    pub panel: Hsla,
    /// A group of controls on a panel: lighter than the glass in both modes, so it still
    /// separates over a busy wallpaper (ADR-0077).
    pub group: Hsla,
    /// Menus and tooltips that float over other content: opaque.
    pub raised: Hsla,
    /// Placeholders and shortcut hints; never the only carrier of information.
    pub on_surface_faint: Hsla,
    pub surface_container_lowest: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    /// Track of a switch that is off, under a white knob.
    pub switch_off: Hsla,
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
            hairline: 0x323232,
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
            hairline: 0xE4E4E8,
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

/// Fills, hairlines and text as a share of ink (white in dark, black in light) laid over
/// whatever is behind them, so the same tokens work on glass and on a solid window.
#[derive(Clone, Copy, Debug)]
pub struct Ink {
    /// 0xRRGGBB.
    pub color: u32,
    pub well: f32,
    /// White laid over the panel for a group (not ink: groups are lighter in both modes).
    pub group: f32,
    pub hover: f32,
    pub selected: f32,
    pub hairline: f32,
    pub switch_off: f32,
    pub text: f32,
    pub text_secondary: f32,
    pub text_faint: f32,
    /// Panel tint over glass: colour, alpha.
    pub tint: (u32, f32),
    /// The same panel without glass.
    pub solid: u32,
    pub raised: u32,
}

impl Ink {
    pub const DARK: Ink = Ink {
        color: 0xFFFFFF,
        well: 0.05,
        group: 0.08,
        hover: 0.08,
        selected: 0.14,
        hairline: 0.10,
        switch_off: 0.24,
        text: 0.92,
        text_secondary: 0.74,
        text_faint: 0.50,
        tint: (0x1C1C1E, 0.58),
        solid: 0x262628,
        raised: 0x343436,
    };
    pub const LIGHT: Ink = Ink {
        color: 0x000000,
        well: 0.04,
        group: 0.42,
        hover: 0.055,
        selected: 0.10,
        hairline: 0.10,
        switch_off: 0.42,
        text: 0.88,
        text_secondary: 0.62,
        text_faint: 0.50,
        tint: (0xF4F4F6, 0.50),
        solid: 0xF4F4F6,
        raised: 0xFFFFFF,
    };

    fn of(self, alpha: f32) -> Hsla {
        c(self.color).opacity(alpha)
    }
}

impl Palette {
    pub fn from_swatches(s: &Swatches, dark: bool, glass: bool) -> Self {
        let ink = if dark { Ink::DARK } else { Ink::LIGHT };
        Self {
            primary: c(s.strong),
            on_primary: c(s.on_strong),
            secondary_container: ink.of(ink.selected),
            on_secondary_container: ink.of(ink.text),
            tertiary: c(s.accent_text),
            tertiary_container: c(s.accent_fill),
            on_tertiary_container: c(s.on_accent),
            error: c(s.error),
            surface: c(s.canvas),
            panel: if glass {
                c(ink.tint.0).opacity(ink.tint.1)
            } else {
                c(ink.solid)
            },
            group: c(0xFFFFFF).opacity(ink.group),
            raised: c(ink.raised),
            surface_container_lowest: ink.of(ink.well),
            surface_container_low: ink.of(ink.well),
            surface_container: ink.of(ink.hover),
            surface_container_high: ink.of(ink.selected),
            switch_off: ink.of(ink.switch_off),
            on_surface: ink.of(ink.text),
            on_surface_variant: ink.of(ink.text_secondary),
            on_surface_faint: ink.of(ink.text_faint),
            outline: c(s.control_border),
            outline_variant: ink.of(ink.hairline),
            accent: c(s.accent_fill),
            on_accent: c(s.on_accent),
            action: c(s.accent_text),
        }
    }

    pub fn light() -> Self {
        Self::from_swatches(&Swatches::light(None), false, false)
    }

    pub fn dark() -> Self {
        Self::from_swatches(&Swatches::dark(None), true, false)
    }
}

/// How the shell says whether panels may be glass (off with Reduce Transparency or
/// Increase Contrast); kestrel-ui stays OS-free.
#[derive(Clone, Copy)]
pub struct GlassSource(pub fn() -> bool);
impl Global for GlassSource {}

/// How the shell reads Reduce Motion, which GPUI does not do by itself.
#[derive(Clone, Copy)]
pub struct StillSource(pub fn() -> bool);
impl Global for StillSource {}

/// One quiet identity colour per tool, used only on its icon tile (ADR-0075). Everything
/// that signals state or selection stays graphite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hue {
    Amber,
    Rose,
    Violet,
    Teal,
    Slate,
}

impl Hue {
    pub const ALL: [Hue; 5] = [Hue::Amber, Hue::Rose, Hue::Violet, Hue::Teal, Hue::Slate];

    /// The tool a glyph belongs to; glyphs shared by several tools stay slate.
    pub fn of_icon(name: &str) -> Self {
        match name {
            "coffee" => Hue::Amber,
            "mic" => Hue::Rose,
            "capture" | "crop" | "monitor" | "scan-text" => Hue::Violet,
            "clipboard" => Hue::Teal,
            _ => Hue::Slate,
        }
    }

    /// Tile gradient, top and bottom. White glyphs clear 3:1 on both (unit-tested).
    pub fn stops(self) -> (u32, u32) {
        match self {
            Hue::Amber => (0xC27218, 0x9C560D),
            Hue::Rose => (0xD0544D, 0xAE3B3B),
            Hue::Violet => (0x8467CF, 0x684BB2),
            Hue::Teal => (0x1F8F7E, 0x166F62),
            Hue::Slate => (0x6E7178, 0x505359),
        }
    }

    pub fn glyph() -> Hsla {
        c(0xFFFFFF)
    }

    pub fn fill(self) -> gpui::Background {
        let (top, bottom) = self.stops();
        gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(c(top), 0.),
            gpui::linear_color_stop(c(bottom), 1.),
        )
    }
}

/// Sizes shared by the window chrome: search header, action bar, tiles, switches.
pub mod chrome {
    use gpui::{Pixels, px};
    /// Search header height (launcher, popover, quick paste).
    pub const SEARCH_H: Pixels = px(56.);
    pub const SEARCH_ICON: f32 = 18.;
    /// Bottom action bar height.
    pub const BAR_H: Pixels = px(40.);
    /// Text caret: static, no blink timer, so an idle open window costs no frames.
    pub const CARET_W: Pixels = px(1.5);
    pub const CARET_H: Pixels = px(20.);
    /// Side of one key in a shortcut.
    pub const KEY: Pixels = px(18.);
    /// Segment inside a [`segments`](crate::components::segments) track.
    pub const SEGMENT_H: Pixels = px(24.);
    /// Quick-action tile in the menu-bar panel.
    pub const TILE_H: f32 = 54.;
    pub const TILE_SM: f32 = 22.;
    pub const TILE_MD: f32 = 28.;
    pub const SWITCH_W: Pixels = px(36.);
    pub const SWITCH_H: Pixels = px(20.);
    pub const SWITCH_KNOB_W: Pixels = px(20.);
    pub const SWITCH_KNOB_H: Pixels = px(14.);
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
    /// Glass panels. Rows inside sit 8 px in, so theirs is 12 (`LG`): concentric corners.
    pub const PANEL: f32 = 20.;
}

pub mod motion {
    use super::Duration;
    pub const STATE_CHANGE: Duration = Duration::from_millis(100);
    pub const SURFACE_ENTER: Duration = Duration::from_millis(180);
    pub const SURFACE_EXIT: Duration = Duration::from_millis(120);
    /// Switch knob: critically damped (no bounce), settles in about 0.15 s.
    pub const SWITCH: gpui::SpringConfig = gpui::SpringConfig::new(1600., 80., 1.);
}

pub const HAIRLINE: Pixels = px(1.);

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,
    pub is_dark: bool,
    /// Panels sit on native glass (`colors.panel` is translucent).
    pub glass: bool,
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
            glass: false,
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
        glass: bool,
    ) -> Self {
        let mut t = Self::resolve(mode, system);
        let swatches = if t.is_dark {
            Swatches::dark(accent)
        } else {
            Swatches::light(accent)
        };
        t.glass = glass;
        t.colors = Palette::from_swatches(&swatches, t.is_dark, glass);
        t
    }

    pub fn install(mode: ThemeMode, cx: &mut App) {
        let accent = cx.try_global::<SystemAccent>().map(|a| a.0);
        let glass = cx.try_global::<GlassSource>().is_some_and(|s| (s.0)());
        let theme = Self::resolve_with_accent(mode, cx.window_appearance(), accent, glass);
        cx.set_global(theme);
        let still = cx.try_global::<StillSource>().is_some_and(|s| (s.0)());
        cx.set_reduce_motion(still);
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

    /// `top` at `alpha` over `under`, per channel.
    fn over(top: u32, alpha: f32, under: u32) -> u32 {
        mix(under, top, alpha)
    }

    /// Text on a glass panel must stay readable over any wallpaper. The backdrops are the
    /// extremes NSGlassEffectView produced on macOS 27 (ADR-0076): dark glass over pure
    /// white renders #8B8B8B, light glass over pure black #999999.
    #[test]
    fn glass_text_passes_wcag_aa_on_the_worst_wallpaper() {
        for (name, ink, glass) in [
            ("dark", Ink::DARK, 0x8B8B8B),
            ("light", Ink::LIGHT, 0x999999),
        ] {
            for base in [over(ink.tint.0, ink.tint.1, glass), ink.solid] {
                let on = |fill: f32, text: f32| {
                    let bg = over(ink.color, fill, base);
                    contrast(over(ink.color, text, bg), bg)
                };
                for fill in [0.0, ink.well, ink.hover] {
                    assert!(on(fill, ink.text) >= 4.5, "{name} text on {fill}");
                    assert!(
                        on(fill, ink.text_secondary) >= 4.5,
                        "{name} secondary on {fill}: {}",
                        on(fill, ink.text_secondary)
                    );
                }
                let group = over(0xFFFFFF, ink.group, base);
                for text in [ink.text, ink.text_secondary] {
                    assert!(
                        contrast(over(ink.color, text, group), group) >= 4.5,
                        "{name} group {text}"
                    );
                }
                // Selected rows use primary text only.
                assert!(on(ink.selected, ink.text) >= 4.5, "{name} selected");
                assert!(on(0.0, ink.text_faint) >= 3.0, "{name} faint");
            }
        }
    }

    /// The knob must be easy to tell from its track on any panel (WCAG 1.4.11).
    #[test]
    fn a_white_knob_shows_on_an_off_switch() {
        for (ink, glass) in [(Ink::DARK, 0x8B8B8B), (Ink::LIGHT, 0x999999)] {
            for base in [over(ink.tint.0, ink.tint.1, glass), ink.solid, 0xFFFFFF] {
                if base == 0xFFFFFF && ink.color == 0xFFFFFF {
                    continue; // white cards exist only in light mode
                }
                let track = over(ink.color, ink.switch_off, over(0xFFFFFF, ink.group, base));
                let ratio = contrast(0xFFFFFF, track);
                assert!(ratio >= 3.0, "{base:06X} {ratio}");
            }
        }
    }

    #[test]
    fn tool_tiles_carry_a_white_glyph() {
        for hue in Hue::ALL {
            let (top, bottom) = hue.stops();
            for bg in [top, bottom] {
                assert!(contrast(0xFFFFFF, bg) >= 3.0, "{hue:?} {bg:06X}");
            }
        }
        assert_eq!(Hue::of_icon("coffee"), Hue::Amber);
        assert_eq!(Hue::of_icon("unknown"), Hue::Slate);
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
        c(0x191919).opacity(0.45)
    }
    /// Selection outline, crosshair and size label text over the frozen screen.
    pub fn selection() -> Hsla {
        Palette::dark().on_surface
    }
    /// Background of the W×H label next to the selection.
    pub fn label_bg() -> Hsla {
        c(0x191919).opacity(0.85)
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

    /// Window width.
    pub const WIDTH: f32 = 680.;
    /// Window height: search bar, filter chips, about eight result rows, footer.
    pub const HEIGHT: f32 = 482.;
    /// Height before anything is typed; it grows once, to `HEIGHT`, on the first key.
    pub const COMPACT: f32 = 350.;
    /// The folder prompt under the results.
    pub const HINT_H: f32 = 44.;
    /// Share of the free space above the window on the active display: keeps it in
    /// the upper third, like Spotlight.
    pub const TOP_SHARE: f32 = 0.3;
    /// Row icon side (app icons and tiles).
    pub const TILE: f32 = 28.;
    /// App icon bitmap side in pixels, enough for the tile on a 2× display.
    pub const APP_ICON_PX: u32 = 64;
    /// Longest a row's name may grow before it truncates, leaving room for its location.
    pub const NAME_MAX: Pixels = px(330.);
    /// Actions menu (⌘K).
    pub const ACTIONS_W: Pixels = px(280.);
}
