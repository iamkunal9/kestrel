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
use kestrel_module_api::{Command, Hotkey, Module, Permission, Tile};
use kestrel_platform::PlatformError;
use kestrel_platform::capture::{self, CapturedImage, ImageFormat};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::task::Poll;
use std::time::{Duration, SystemTime};

pub const ID: &str = "capture";

/// A ScreenCaptureKit call that has not answered by now never will (pending TCC prompt,
/// `replayd` hang, display removed): give up so the capture hotkeys keep working.
/// QA/screenshot hooks driven by environment variables (`KESTREL_OPEN=capture:…`,
/// `KESTREL_CAPTURE_*`): compiled in for debug builds and the `dev-hooks` feature only,
/// never for release bundles (ADR-0061).
pub(crate) const DEV_HOOKS: bool = cfg!(any(debug_assertions, feature = "dev-hooks"));

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);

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
    let pending = capture_async(id, cx);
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

/// One display, at native resolution, as a future that fails after `CAPTURE_TIMEOUT`.
pub(crate) fn capture_async(
    display: u32,
    cx: &App,
) -> impl Future<Output = Result<CapturedImage, PlatformError>> + 'static {
    let (tx, rx) = async_channel::bounded(1);
    capture::capture_display(display, move |r| {
        // A late result (after the timeout dropped the receiver) is simply discarded.
        let _ = tx.try_send(r);
    });
    let timer = cx.background_executor().timer(CAPTURE_TIMEOUT);
    first(
        async move {
            rx.recv()
                .await
                .unwrap_or_else(|_| Err(PlatformError("capture was cancelled".into())))
        },
        async move {
            timer.await;
            Err(PlatformError("screen capture did not respond".into()))
        },
    )
}

/// Whichever future finishes first; the other is dropped.
pub(crate) async fn first<T>(a: impl Future<Output = T>, b: impl Future<Output = T>) -> T {
    let (mut a, mut b) = (pin!(a), pin!(b));
    std::future::poll_fn(move |cx| match a.as_mut().poll(cx) {
        Poll::Ready(v) => Poll::Ready(v),
        Poll::Pending => b.as_mut().poll(cx),
    })
    .await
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
        let (img, blur_failed) = if blur {
            cx.background_executor()
                .spawn(async move { blur_pii(img) })
                .await
        } else {
            (img, None)
        };
        let (w, h) = (img.width, img.height);
        // Auto-blur fails closed for the clipboard: an image whose sensitive text could
        // not be scanned is saved (as captured) but not copied, and the user is told.
        let copy = blur_failed.is_none() && cx.update(|cx| settings::get(cx).auto_copy);
        if let Some(e) = &blur_failed {
            let e = e.clone();
            cx.update(|cx| {
                toast::show(
                    "capture",
                    "Sensitive-text blur could not run",
                    format!("The screenshot is not blurred and was not copied. {e}"),
                    6,
                    cx,
                )
            });
        }
        let announce = announce && blur_failed.is_none();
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
/// Returns the image and, if the scan failed, why (the image is then unblurred).
fn blur_pii(mut img: CapturedImage) -> (CapturedImage, Option<String>) {
    match ocr::recognize(&img, true) {
        Ok(r) => {
            let block = (kestrel_ui::theme::capture::PIXELATE_BLOCK * img.scale.max(1.)) as u32;
            for rect in r.pii_pixels(img.width, img.height) {
                annotate::pixelate(&mut img, rect, block);
            }
            (img, None)
        }
        Err(e) => {
            log::warn!("auto-blur skipped: {e}");
            (img, Some(e))
        }
    }
}

/// Encode, write (new file or `prev`'s), optionally copy, and record in the feed.
///
/// The file is written to a temp name and renamed into place, so a failed re-save never
/// truncates the previous good file. If a user-chosen folder cannot be written, the shot
/// goes to [`fallback_dir`] instead (and a toast says so); shots kept only in Kestrel's
/// own folder never fall back to a visible one. A re-save keeps the file's original
/// encoding, so the bytes always match the extension. The clipboard copy happens even
/// when saving fails.
pub(crate) fn persist(
    img: CapturedImage,
    annotated: bool,
    prev: Option<Saved>,
    copy: bool,
    cx: &mut App,
) -> Task<Result<Saved, String>> {
    let s = settings::get(cx);
    let format = match &prev {
        Some(p) => format_of(&p.path),
        None => s.format.image_format(),
    };
    let dir = s.output_dir();
    let fallback = fallback_dir(
        prev.as_ref().map(|p| p.path.as_path()),
        &dir,
        &store::owned_dir(),
    );
    let name = store::file_name(SystemTime::now(), format.extension());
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
            let written = save_file(
                &encoded,
                prev.as_ref().map(|p| p.path.as_path()),
                &dir,
                &name,
                fallback.as_deref(),
            );
            Ok::<_, String>((
                img.width,
                img.height,
                img.scale,
                encoded.len() as u64,
                png,
                written,
            ))
        });
        let (width, height, scale, bytes, png, written) = work.await?;
        cx.update(|cx| {
            if let Some(png) = png {
                // Marked as Kestrel's own: clipboard history skips it; the shot is
                // recorded in this module's feed instead.
                capture::copy_png(&png, true);
            }
            if let Ok((path, _)) = &written {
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
            }
        });
        let (path, fallback) = written?;
        if let Some(why) = &fallback {
            let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
            cx.update(|cx| {
                toast::show(
                    "capture",
                    format!("Saved to {} instead", folder.display()),
                    why.clone(),
                    6,
                    cx,
                )
            });
        }
        Ok(Saved { key, path, bytes })
    })
}

/// The encoding a re-saved file must keep: JPEG for `.jpg`/`.jpeg`, otherwise PNG.
fn format_of(path: &Path) -> ImageFormat {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg") => {
            ImageFormat::Jpeg
        }
        _ => ImageFormat::Png,
    }
}

/// Where a shot goes if its folder cannot be written: `~/Desktop`, or
/// `~/Pictures/Kestrel` when the Desktop itself failed. `None` for shots kept in
/// Kestrel's own folder (`owned`): those must not silently become visible files.
fn fallback_dir(prev: Option<&Path>, dir: &Path, owned: &Path) -> Option<PathBuf> {
    let target = prev.and_then(Path::parent).unwrap_or(dir);
    if target == owned {
        return None;
    }
    let desktop = settings::expand_home("~/Desktop");
    Some(if target == desktop {
        settings::expand_home("~/Pictures/Kestrel")
    } else {
        desktop
    })
}

/// Write `bytes` atomically: over `prev` (re-save of an annotated shot) or as a new,
/// non-colliding file in `dir`. On failure, try `fallback`. Returns the path written
/// and, for a fallback, why the first choice failed.
fn save_file(
    bytes: &[u8],
    prev: Option<&Path>,
    dir: &Path,
    name: &str,
    fallback: Option<&Path>,
) -> Result<(PathBuf, Option<String>), String> {
    let first = match prev {
        Some(p) => write_atomic(p, bytes).map(|()| p.to_path_buf()),
        None => write_new(dir, name, bytes),
    };
    let err = match first {
        Ok(path) => return Ok((path, None)),
        Err(e) => e,
    };
    log::warn!("saving screenshot: {err}");
    let Some(fallback) = fallback else {
        return Err(err);
    };
    let fallback_name = prev
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_owned());
    write_new(fallback, &fallback_name, bytes)
        .map(|path| (path, Some(err.clone())))
        .map_err(|e2| format!("{err}; {e2}"))
}

/// Temp file + fsync + rename: readers never see a partial image and a failed write
/// leaves the old file intact.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let result = std::fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(fail)
}

/// Write a new file named `name` in `dir`, adding " 2", " 3", … before the extension if
/// that name is taken (two captures in the same second).
fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for n in 1..1000 {
        let path = dir.join(store::numbered(name, n));
        // Reserve the name atomically, then replace it with the finished file.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                return write_atomic(&path, bytes)
                    .inspect_err(|_| {
                        let _ = std::fs::remove_file(&path);
                    })
                    .map(|()| path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!("{}: too many files named {name}", dir.display()))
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
        store::init(cx);
        dev_open(cx);
    }

    fn panel_opened(&self, window: &Window, cx: &mut App) {
        store::note_popover(window, cx);
    }

    fn tiles(&self, _: &App) -> Vec<Tile> {
        let tile = |id, icon, label, run| Tile {
            id,
            icon,
            label,
            live: false,
            run,
        };
        vec![
            tile("capture-area", "crop", "Area", capture_area as fn(&mut App)),
            tile("capture-full", "monitor", "Screen", capture_full),
            tile("capture-ocr", "scan-text", "Text", recognize_area),
        ]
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
        let path = shot.path.clone();
        let read = cx
            .background_executor()
            .spawn(async move { CapturedImage::load(&path, shot.scale) });
        cx.spawn(async move |cx| {
            let result = read.await;
            cx.update(|cx| match result {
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
            })
        })
        .detach();
    }
}

/// Dev hooks for screenshots and manual QA (no effect unless `KESTREL_OPEN` is set):
/// `capture:full`, `capture:area`, `capture:ocr`, `capture:annotate=<png>`,
/// `capture:pin=<png>`.
fn dev_open(cx: &mut App) {
    if !DEV_HOOKS {
        return;
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Waker};

    fn block_on<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    #[test]
    fn a_capture_that_never_answers_loses_to_the_timeout() {
        // The SCK completion never fires: the sender stays alive, nothing is sent.
        let (_tx, rx) = async_channel::bounded::<Result<u32, String>>(1);
        let got = block_on(first(
            async move { rx.recv().await.unwrap_or(Err("closed".into())) },
            std::future::ready(Err("timed out".to_string())),
        ));
        assert_eq!(got, Err("timed out".into()));
        assert_eq!(
            block_on(first(std::future::ready(1), std::future::pending())),
            1
        );
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kestrel-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn saves_never_overwrite_and_resaves_are_atomic() {
        let dir = tmp("collide");
        let a = write_new(&dir, "Shot.png", b"one").unwrap();
        let b = write_new(&dir, "Shot.png", b"two").unwrap();
        let c = write_new(&dir, "Shot.png", b"three").unwrap();
        assert_eq!(a.file_name().unwrap(), "Shot.png");
        assert_eq!(b.file_name().unwrap(), "Shot-2.png");
        assert_eq!(c.file_name().unwrap(), "Shot-3.png");
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        // Re-save in place; no temp files are left behind.
        let (path, fallback) = save_file(b"new", Some(&a), &dir, "ignored.png", None).unwrap();
        assert_eq!((path.as_path(), fallback), (a.as_path(), None));
        assert_eq!(std::fs::read(&a).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_atomic_write_keeps_the_old_file() {
        let dir = tmp("atomic");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        std::fs::write(&file, b"good").unwrap();
        // The target is a directory now: rename fails, the original content is intact.
        let blocked = dir.join("sub");
        std::fs::create_dir_all(blocked.join("x")).unwrap();
        assert!(write_atomic(&blocked, b"bad").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"good");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "temp file left behind"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resaves_keep_their_encoding() {
        assert_eq!(format_of(Path::new("/a/Kestrel x.png")), ImageFormat::Png);
        assert_eq!(format_of(Path::new("/a/Kestrel x.jpg")), ImageFormat::Jpeg);
        assert_eq!(format_of(Path::new("/a/x.JPEG")), ImageFormat::Jpeg);
        assert_eq!(format_of(Path::new("/a/noext")), ImageFormat::Png);
    }

    #[test]
    fn private_shots_never_fall_back_to_a_visible_folder() {
        let owned = Path::new("/data/Kestrel/Shots");
        let desktop = settings::expand_home("~/Desktop");
        let user = Path::new("/Volumes/Gone/Shots");
        assert_eq!(fallback_dir(None, owned, owned), None);
        assert_eq!(
            fallback_dir(Some(&owned.join("Kestrel a.png")), user, owned),
            None
        );
        assert_eq!(fallback_dir(None, user, owned), Some(desktop.clone()));
        assert_eq!(
            fallback_dir(None, &desktop, owned),
            Some(settings::expand_home("~/Pictures/Kestrel"))
        );
        // A failed private save reports the error instead of writing elsewhere.
        let dir = tmp("private");
        std::fs::create_dir_all(&dir).unwrap();
        let blocked = dir.join("file");
        std::fs::write(&blocked, b"x").unwrap();
        assert!(save_file(b"img", None, &blocked, "Kestrel a.png", None).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
