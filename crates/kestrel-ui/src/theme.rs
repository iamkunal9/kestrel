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

impl Palette {
    pub fn light() -> Self {
        Self {
            primary: c(0x091426),
            on_primary: c(0xFFFFFF),
            secondary_container: c(0xDFE2ED),
            on_secondary_container: c(0x181C23),
            tertiary: c(0x00113B),
            tertiary_container: c(0x002367),
            on_tertiary_container: c(0xDBE1FF),
            error: c(0xBA1A1A),
            surface: c(0xFBF8FA),
            surface_container_lowest: c(0xFFFFFF),
            surface_container_low: c(0xF5F3F4),
            surface_container: c(0xF0EDEF),
            surface_container_high: c(0xEAE7E9),
            on_surface: c(0x1B1B1D),
            on_surface_variant: c(0x45474C),
            outline: c(0x75777D),
            outline_variant: c(0xC5C6CD),
            accent: c(0x091426),
            on_accent: c(0xFFFFFF),
            action: c(0x2563EB),
        }
    }

    pub fn dark() -> Self {
        Self {
            primary: c(0xBCC7DE),
            on_primary: c(0x263143),
            secondary_container: c(0x454952),
            on_secondary_container: c(0xDFE2ED),
            tertiary: c(0xB4C5FF),
            tertiary_container: c(0x002367),
            on_tertiary_container: c(0xDBE1FF),
            error: c(0xFFB4AB),
            surface: c(0x131315),
            surface_container_lowest: c(0x0E0E0F),
            surface_container_low: c(0x1B1B1D),
            surface_container: c(0x1F1F21),
            surface_container_high: c(0x2A2A2B),
            on_surface: c(0xE4E2E3),
            on_surface_variant: c(0xC5C6CD),
            outline: c(0x8F9097),
            outline_variant: c(0x45474C),
            accent: c(0x002367),
            on_accent: c(0xDBE1FF),
            action: c(0xB4C5FF),
        }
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

    pub fn install(mode: ThemeMode, cx: &mut App) {
        let theme = Self::resolve(mode, cx.window_appearance());
        cx.set_global(theme);
    }

    /// Re-resolve against the current system appearance (call when it changes).
    pub fn refresh(cx: &mut App) {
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
