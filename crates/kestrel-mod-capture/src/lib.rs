//! Screenshots, annotation, pinning and OCR (Shottr replacement; ADR-0019, ADR-0020,
//! ADR-0028).
//!
//! Zero cost while idle: no windows, no timers, no captured pixels. A capture starts on a
//! hotkey or command, every surface (overlay, annotator, pin, toast) is a window created
//! for that use and destroyed after, and OCR runs in a separate `--ocr-worker` process.

mod annotate;
mod annotator;
mod geometry;
mod ocr;
mod overlay;
mod pii;
mod pin;
mod settings;
mod store;
mod toast;
mod view;

pub use ocr::worker_main_if_requested;
pub use settings::{AfterCapture, CaptureSettings};

use geometry::Rect;
use gpui::{AnyElement, App, Task, Window};
use kestrel_core::FeedItem;
use kestrel_module_api::{Command, Hotkey, Module, Permission};
use kestrel_platform::PlatformError;
use kestrel_platform::capture::{self, CapturedImage, ImageFormat};
use std::future::Future;
use std::path::PathBuf;
use std::time::SystemTime;

pub const ID: &str = "capture";

pub const HOTKEY_FULL: &str = "capture.full";
pub const HOTKEY_AREA: &str = "capture.area";
pub const HOTKEY_OCR: &str = "capture.ocr";

/// Why an area is being selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Capture,
    Ocr,
}

/// Where a capture came from on screen (display-local points), so pins can appear in
/// place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Origin {
    pub display: u32,
    pub rect: Rect,
}

/// A capture written to disk and listed in the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub key: u64,
    pub path: PathBuf,
    pub bytes: u64,
}

// ------------------------------------------------------------------ entry points

/// ⇧⌘1: the display under the pointer, routed per settings.
pub fn capture_full(cx: &mut App) {
    if overlay::is_active(cx) {
        return;
    }
    kestrel_module_api::shell::close_popover(cx);
    let Some(id) = capture::display_under_cursor()
        .or_else(|| kestrel_platform::displays().first().map(|d| d.id))
    else {
        return;
    };
    let display = kestrel_platform::displays()
        .into_iter()
        .find(|d| d.id == id);
    let pending = capture_async(id);
    cx.spawn(async move |cx| {
        let result = pending.await;
        cx.update(|cx| match result {
            Ok(img) => {
                let origin = display.map(|d| Origin {
                    display: d.id,
                    rect: Rect::new(0., 0., d.width, d.height),
                });
                on_selected(
                    img,
                    origin.unwrap_or(Origin {
                        display: id,
                        rect: Rect::default(),
                    }),
                    Purpose::Capture,
                    cx,
                )
            }
            Err(e) => capture_failed(Some(e), cx),
        })
    })
    .detach();
}

/// ⇧⌘2: freeze every display and let the user drag an area.
pub fn capture_area(cx: &mut App) {
    overlay::start(Purpose::Capture, cx)
}

/// ⌃⌥⌘O: select an area, recognize text / QR codes, copy the text.
pub fn recognize_area(cx: &mut App) {
    overlay::start(Purpose::Ocr, cx)
}

/// One display, at native resolution, as a future.
pub(crate) fn capture_async(
    display: u32,
) -> impl Future<Output = Result<CapturedImage, PlatformError>> + 'static {
    let (tx, rx) = async_channel::bounded(1);
    capture::capture_display(display, move |r| {
        let _ = tx.send_blocking(r);
    });
    async move {
        rx.recv()
            .await
            .unwrap_or_else(|_| Err(PlatformError("capture was cancelled".into())))
    }
}

pub(crate) fn capture_failed(err: Option<PlatformError>, cx: &mut App) {
    let msg = err.map(|e| e.0).unwrap_or_default();
    log::warn!("capture failed: {msg}");
    if kestrel_platform::permissions::check(Permission::ScreenRecording)
        != kestrel_platform::PermissionState::Granted
    {
        kestrel_platform::permissions::request(Permission::ScreenRecording);
        toast::show(
            "capture",
            "Screen Recording permission needed",
            "Allow Kestrel in System Settings → Privacy & Security → Screen Recording, then try again.",
            6,
            cx,
        );
    } else {
        toast::show("capture", "Capture failed", msg, 5, cx);
    }
}

/// An area (or display) was chosen.
pub(crate) fn on_selected(img: CapturedImage, origin: Origin, purpose: Purpose, cx: &mut App) {
    match purpose {
        Purpose::Capture => route(img, Some(origin), cx),
        Purpose::Ocr => ocr_and_copy(img, cx),
    }
}

/// After-capture routing (settings: Open Annotator / Pin Floating / Silent Copy).
fn route(img: CapturedImage, origin: Option<Origin>, cx: &mut App) {
    let s = settings::get(cx);
    match s.after {
        AfterCapture::Annotate => annotator::open(img, origin, None, cx),
        AfterCapture::Pin => {
            pin::open(img.clone(), origin, cx);
            deliver_in_background(img, s.auto_blur, false, cx);
        }
        AfterCapture::SilentCopy => deliver_in_background(img, s.auto_blur, true, cx),
    }
}

/// Pin / Silent Copy: optional PII blur, then save + copy + feed, without UI.
fn deliver_in_background(img: CapturedImage, blur: bool, announce: bool, cx: &mut App) {
    cx.spawn(async move |cx| {
        let img = if blur {
            cx.background_executor()
                .spawn(async move { blur_pii(img) })
                .await
        } else {
            img
        };
        let (w, h) = (img.width, img.height);
        let copy = cx.update(|cx| settings::get(cx).auto_copy);
        let task = cx.update(|cx| persist(img, false, None, copy, cx));
        match task.await {
            Ok(saved) if announce => cx.update(|cx| {
                toast::show(
                    "copy",
                    if copy {
                        "Copied to clipboard"
                    } else {
                        "Screenshot saved"
                    },
                    format!(
                        "{} · {}",
                        geometry::size_label(w, h),
                        geometry::bytes_label(saved.bytes)
                    ),
                    3,
                    cx,
                )
            }),
            Ok(_) => {}
            Err(e) => cx.update(|cx| toast::show("capture", "Could not save screenshot", e, 5, cx)),
        }
    })
    .detach();
}

/// Run OCR with PII detection and pixelate what it finds (blocking; background only).
fn blur_pii(mut img: CapturedImage) -> CapturedImage {
    match ocr::recognize(&img, true) {
        Ok(r) => {
            let block = (kestrel_ui::theme::capture::PIXELATE_BLOCK * img.scale.max(1.)) as u32;
            for rect in r.pii_pixels(img.width, img.height) {
                annotate::pixelate(&mut img, rect, block);
            }
        }
        Err(e) => log::warn!("auto-blur skipped: {e}"),
    }
    img
}

/// Encode, write (new file or `prev`'s), optionally copy, and record in the feed.
pub(crate) fn persist(
    img: CapturedImage,
    annotated: bool,
    prev: Option<Saved>,
    copy: bool,
    cx: &mut App,
) -> Task<Result<Saved, String>> {
    let s = settings::get(cx);
    let format = s.format.image_format();
    let path = match &prev {
        Some(p) => p.path.clone(),
        None => s
            .output_dir()
            .join(store::file_name(SystemTime::now(), format.extension())),
    };
    let key = prev.as_ref().map_or_else(store::new_key, |p| p.key);
    let retina = s.retina;
    cx.spawn(async move |cx| {
        let work = cx.background_executor().spawn(async move {
            let img = if !retina && img.scale > 1. {
                let (w, h) = (
                    (img.width as f32 / img.scale).round() as u32,
                    (img.height as f32 / img.scale).round() as u32,
                );
                img.resized(w, h).map_err(|e| e.to_string())?
            } else {
                img
            };
            let encoded = img.encode(format).map_err(|e| e.to_string())?;
            let png = match (copy, format) {
                (false, _) => None,
                (true, ImageFormat::Png) => Some(encoded.clone()),
                (true, _) => Some(img.encode(ImageFormat::Png).map_err(|e| e.to_string())?),
            };
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            std::fs::write(&path, &encoded).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok::<_, String>((
                img.width,
                img.height,
                img.scale,
                encoded.len() as u64,
                png,
                path,
            ))
        });
        let (width, height, scale, bytes, png, path) = work.await?;
        cx.update(|cx| {
            if let Some(png) = png {
                // Marked as Kestrel's own: clipboard history skips it; the shot is
                // recorded in this module's feed instead.
                capture::copy_png(&png, true);
            }
            store::upsert(
                store::Shot {
                    key,
                    path: path.clone(),
                    width,
                    height,
                    scale,
                    bytes,
                    annotated,
                    at: store::now_secs(),
                },
                cx,
            );
        });
        cx.update(trim_soon);
        Ok(Saved { key, path, bytes })
    })
}

/// Give freed image buffers back to the OS shortly after a capture surface closes (the
/// allocator otherwise keeps tens of MB cached, ADR-0014 budget).
pub(crate) fn trim_soon(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(700))
            .await;
        capture::trim_memory();
    })
    .detach();
}

/// OCR flow: helper process → copy text → toast.
fn ocr_and_copy(img: CapturedImage, cx: &mut App) {
    toast::show("scan-text", "Recognizing text…", "", 30, cx);
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { ocr::recognize(&img, false) })
            .await;
        cx.update(|cx| show_ocr_result(result, cx));
    })
    .detach();
}

pub(crate) fn show_ocr_result(result: Result<ocr::OcrResult, String>, cx: &mut App) {
    match result {
        Ok(r) if !r.is_empty() => {
            let text = r.text();
            kestrel_platform::input::write_text(&text, false);
            let title = match (r.codes.len(), r.lines.len()) {
                (0, n) => format!("Copied {n} line{}", if n == 1 { "" } else { "s" }),
                (q, 0) => format!("Copied {q} QR code{}", if q == 1 { "" } else { "s" }),
                (q, n) => format!("Copied {q} QR + {n} lines"),
            };
            toast::show("scan-text", title, text, 6, cx);
        }
        Ok(_) => toast::show("scan-text", "No text found", "", 3, cx),
        Err(e) => toast::show("scan-text", "Text recognition failed", e, 5, cx),
    }
}

// ------------------------------------------------------------------ module

#[derive(Default)]
pub struct CaptureModule;

impl Module for CaptureModule {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Capture"
    }
    fn settings_label(&self) -> &'static str {
        "Screenshots"
    }
    fn icon(&self) -> &'static str {
        "capture"
    }

    fn activate(&self, cx: &mut App) {
        dev_open(cx);
    }

    fn card(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::card_view(window, cx)
    }

    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::pane_view(window, cx)
    }

    fn hotkeys(&self) -> Vec<Hotkey> {
        vec![
            Hotkey::new(
                HOTKEY_FULL,
                "Capture full screen",
                "cmd-shift-1",
                capture_full,
            ),
            Hotkey::new(
                HOTKEY_AREA,
                "Capture selected area",
                "cmd-shift-2",
                capture_area,
            ),
            Hotkey::new(
                HOTKEY_OCR,
                "Recognize text / QR",
                "ctrl-alt-cmd-o",
                recognize_area,
            ),
        ]
    }

    fn permissions(&self) -> &'static [Permission] {
        &[Permission::ScreenRecording]
    }

    fn commands(&self, _cx: &App) -> Vec<Command> {
        const KW: &[&str] = &["screenshot", "capture", "shottr", "snap"];
        const OCR_KW: &[&str] = &["ocr", "text", "qr", "scan", "recognize"];
        vec![
            Command::new(HOTKEY_AREA, "Capture area", "capture", |_, cx| {
                capture_area(cx)
            })
            .subtitle("Screenshots")
            .keywords(KW),
            Command::new(HOTKEY_FULL, "Capture full screen", "monitor", |_, cx| {
                capture_full(cx)
            })
            .subtitle("Screenshots")
            .keywords(KW),
            Command::new(HOTKEY_OCR, "Recognize text / QR", "scan-text", |_, cx| {
                recognize_area(cx)
            })
            .subtitle("Screenshots · Vision")
            .keywords(OCR_KW),
        ]
    }

    fn recent(&self, limit: usize, cx: &App) -> Vec<FeedItem> {
        store::recent(limit, cx)
            .iter()
            .map(store::Shot::feed_item)
            .collect()
    }

    fn open_item(&self, key: u64, _window: &mut Window, cx: &mut App) {
        let Some(shot) = store::get(key, cx) else {
            return;
        };
        match CapturedImage::load(&shot.path, shot.scale) {
            Ok(img) => annotator::open(
                img,
                None,
                Some(Saved {
                    key: shot.key,
                    path: shot.path,
                    bytes: shot.bytes,
                }),
                cx,
            ),
            Err(e) => toast::show("image", "Could not open screenshot", e.0, 4, cx),
        }
    }
}

/// Dev hooks for screenshots and manual QA (no effect unless `KESTREL_OPEN` is set):
/// `capture:full`, `capture:area`, `capture:ocr`, `capture:annotate=<png>`,
/// `capture:pin=<png>`.
fn dev_open(cx: &mut App) {
    let Ok(what) = std::env::var("KESTREL_OPEN") else {
        return;
    };
    let Some(rest) = what.strip_prefix("capture:") else {
        return;
    };
    let (cmd, arg) = rest.split_once('=').unwrap_or((rest, ""));
    let load = |p: &str| CapturedImage::load(std::path::Path::new(p), 2.0);
    match cmd {
        "full" => capture_full(cx),
        "area" => capture_area(cx),
        "ocr" => recognize_area(cx),
        "annotate" => match load(arg) {
            Ok(img) => annotator::open(img, None, None, cx),
            Err(e) => log::error!("KESTREL_OPEN annotate: {e}"),
        },
        "pin" => match load(arg) {
            Ok(img) => pin::open(img, None, cx),
            Err(e) => log::error!("KESTREL_OPEN pin: {e}"),
        },
        _ => log::warn!("KESTREL_OPEN: unknown capture hook {cmd}"),
    }
}
