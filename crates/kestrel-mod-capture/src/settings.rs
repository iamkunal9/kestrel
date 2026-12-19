//! `modules.capture` in settings.json (ADR-0015).

use gpui::App;
use kestrel_module_api::{settings, update_settings};
use kestrel_platform::capture::ImageFormat;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::ID;

/// What happens right after a capture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterCapture {
    #[default]
    Annotate,
    Pin,
    SilentCopy,
}

impl AfterCapture {
    pub const ALL: [AfterCapture; 3] = [Self::Annotate, Self::Pin, Self::SilentCopy];

    pub fn title(self) -> &'static str {
        match self {
            Self::Annotate => "Open Annotator",
            Self::Pin => "Pin Floating",
            Self::SilentCopy => "Silent Copy",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Annotate => "Blur, arrow, box and crop before copying.",
            Self::Pin => "Keep capture always-on-top as a reference card.",
            Self::SilentCopy => "Send straight to clipboard without opening UI.",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Annotate => "pencil",
            Self::Pin => "pin",
            Self::SilentCopy => "copy",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Png,
    Jpeg,
}

impl Format {
    pub fn image_format(self) -> ImageFormat {
        match self {
            Format::Png => ImageFormat::Png,
            Format::Jpeg => ImageFormat::Jpeg,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
        }
    }
}

/// Save folders offered in settings (no folder picker yet).
pub const FOLDERS: [&str; 3] = ["~/Desktop", "~/Desktop/Captures", "~/Pictures/Kestrel"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureSettings {
    pub after: AfterCapture,
    pub format: Format,
    /// Keep full Retina resolution (false = downscale to 1× points).
    pub retina: bool,
    /// Write every capture to `folder` (otherwise to Kestrel's own recent-shots folder).
    pub save_to_folder: bool,
    pub folder: String,
    pub auto_copy: bool,
    pub auto_blur: bool,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            after: AfterCapture::Annotate,
            format: Format::Png,
            retina: true,
            save_to_folder: true,
            folder: FOLDERS[0].into(),
            auto_copy: true,
            auto_blur: true,
        }
    }
}

impl CaptureSettings {
    /// "PNG · 2x Retina".
    pub fn format_label(&self) -> String {
        format!(
            "{} · {}",
            self.format.label(),
            if self.retina { "2x Retina" } else { "1x" }
        )
    }

    /// Folder captures are written to.
    pub fn output_dir(&self) -> PathBuf {
        if self.save_to_folder {
            expand_home(&self.folder)
        } else {
            kestrel_platform::data_dir().join("Shots")
        }
    }
}

pub fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(rest),
        None => PathBuf::from(p),
    }
}

pub fn get(cx: &App) -> CaptureSettings {
    settings(cx).module(ID)
}

pub fn set(cx: &mut App, f: impl FnOnce(&mut CaptureSettings)) {
    let mut s = get(cx);
    f(&mut s);
    update_settings(cx, |all| all.set_module(ID, &s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_round_trip() {
        let d = CaptureSettings::default();
        assert_eq!(d.after, AfterCapture::Annotate);
        assert!(d.auto_blur && d.auto_copy && d.retina);
        assert_eq!(d.format_label(), "PNG · 2x Retina");
        let mut all = kestrel_core::Settings::default();
        let s = CaptureSettings {
            after: AfterCapture::SilentCopy,
            format: Format::Jpeg,
            ..d
        };
        all.set_module(ID, &s);
        assert_eq!(all.module::<CaptureSettings>(ID), s);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"silent_copy\""), "{json}");
    }

    #[test]
    fn home_expansion() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            expand_home("~/Desktop"),
            PathBuf::from(home).join("Desktop")
        );
        assert_eq!(expand_home("/tmp/x"), PathBuf::from("/tmp/x"));
    }
}
