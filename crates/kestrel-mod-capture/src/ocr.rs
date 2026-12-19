//! OCR / QR in a short-lived helper process (ADR-0020): `kestrel --ocr-worker [--pii]
//! [--fast] [path]` reads an encoded image (stdin or `path`), runs Vision, prints one JSON
//! object and exits, so Vision's ~30 MB of model caches never live in the menu-bar app.

use kestrel_platform::capture::{self, CapturedImage, NormRect, OcrLevel, PixelRect};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::geometry::norm_to_pixels;

pub const FLAG: &str = "--ocr-worker";
/// Accurate recognition can stall for 25–57 s in unsigned builds (research 04); after
/// this long the worker falls back to fast recognition.
const ACCURATE_TIMEOUT: Duration = Duration::from_secs(8);
/// Hard limit for the whole helper run, enforced by the app.
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);

/// Normalized box (x, y, w, h), top-left origin.
pub type BoxN = [f32; 4];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    pub conf: f32,
    pub bbox: BoxN,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Code {
    pub payload: String,
    pub bbox: BoxN,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    /// "accurate" or "fast".
    pub level: String,
    pub lines: Vec<Line>,
    pub codes: Vec<Code>,
    /// Boxes to auto-blur (only with `--pii`).
    pub pii: Vec<BoxN>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl OcrResult {
    /// Text to put on the clipboard: QR payloads first, then the recognized lines.
    pub fn text(&self) -> String {
        self.codes
            .iter()
            .map(|c| c.payload.as_str())
            .chain(self.lines.iter().map(|l| l.text.as_str()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.codes.is_empty()
    }

    /// PII boxes in pixels of a `w`×`h` image, grown a little to cover glyph edges.
    pub fn pii_pixels(&self, w: u32, h: u32) -> Vec<PixelRect> {
        let inflate = 3.0 * (w as f32 / 1000.).clamp(1., 3.);
        self.pii
            .iter()
            .map(|b| norm_to_pixels(unbox(*b), w, h, inflate))
            .filter(|r| r.w > 0 && r.h > 0)
            .collect()
    }
}

fn boxed(n: NormRect) -> BoxN {
    [n.x, n.y, n.w, n.h]
}

fn unbox(b: BoxN) -> NormRect {
    NormRect {
        x: b[0],
        y: b[1],
        w: b[2],
        h: b[3],
    }
}

/// Call first thing in `main`: runs the worker and returns its exit code when the process
/// was started with `--ocr-worker`, otherwise `None` (normal app launch).
pub fn worker_main_if_requested() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(FLAG) {
        return None;
    }
    let rest: Vec<String> = args.collect();
    let fast = rest.iter().any(|a| a == "--fast");
    let pii = rest.iter().any(|a| a == "--pii");
    let input = match rest.iter().find(|a| !a.starts_with("--")) {
        Some(path) => std::fs::read(path),
        None => {
            let mut buf = Vec::new();
            std::io::stdin().read_to_end(&mut buf).map(|_| buf)
        }
    };
    let result = match input {
        Ok(bytes) if !bytes.is_empty() => run(Arc::new(bytes), fast, pii),
        Ok(_) => error_result("no image on stdin"),
        Err(e) => error_result(&e.to_string()),
    };
    let ok = result.error.is_none();
    let json = serde_json::to_string(&result).unwrap_or_else(|_| "{}".into());
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{json}");
    let _ = out.flush();
    Some(if ok { 0 } else { 1 })
}

fn error_result(msg: &str) -> OcrResult {
    OcrResult {
        error: Some(msg.to_owned()),
        ..Default::default()
    }
}

fn spans_for(pii: bool) -> impl Fn(&str) -> Vec<std::ops::Range<usize>> {
    move |text: &str| {
        if pii {
            crate::pii::find(text)
        } else {
            Vec::new()
        }
    }
}

fn run(image: Arc<Vec<u8>>, fast: bool, pii: bool) -> OcrResult {
    let codes = capture::detect_barcodes(&image)
        .map(|v| {
            v.into_iter()
                .map(|c| Code {
                    payload: c.payload,
                    bbox: boxed(c.bbox),
                })
                .collect()
        })
        .unwrap_or_default();

    let fast = fast || accurate_recently_stalled();
    let level = if fast { "fast" } else { "accurate" };
    let text = if fast {
        capture::recognize_text(&image, OcrLevel::Fast, &spans_for(pii))
    } else {
        let (tx, rx) = std::sync::mpsc::channel();
        let img = image.clone();
        std::thread::spawn(move || {
            let _ = tx.send(capture::recognize_text(
                &img,
                OcrLevel::Accurate,
                &spans_for(pii),
            ));
        });
        match rx.recv_timeout(ACCURATE_TIMEOUT) {
            Ok(Ok(lines)) => Ok(lines),
            other => {
                let why = match other {
                    Ok(Err(e)) => e.to_string(),
                    _ => "timed out".into(),
                };
                eprintln!("ocr-worker: accurate recognition failed ({why}); retrying fast");
                // A stalled accurate request keeps Vision busy in this process (fast waits
                // behind it), so run fast in a fresh helper and remember the stall.
                mark_accurate_stalled();
                return run_fast_in_child(&image, pii).unwrap_or_else(|e| error_result(&e));
            }
        }
    };

    match text {
        Ok(lines) => OcrResult {
            level: level.into(),
            pii: lines
                .iter()
                .flat_map(|l| l.spans.iter().map(|s| boxed(*s)))
                .collect(),
            lines: lines
                .into_iter()
                .map(|l| Line {
                    text: l.text,
                    conf: l.confidence,
                    bbox: boxed(l.bbox),
                })
                .collect(),
            codes,
            error: None,
        },
        Err(e) => OcrResult {
            level: level.into(),
            codes,
            error: Some(e.to_string()),
            ..Default::default()
        },
    }
}

/// Marker file: accurate recognition stalled recently (unsigned builds, research 04), so
/// go straight to fast mode for a day instead of paying the timeout every time.
fn stall_marker() -> std::path::PathBuf {
    kestrel_platform::data_dir().join("ocr-accurate-stalled")
}

fn accurate_recently_stalled() -> bool {
    std::fs::metadata(stall_marker())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(24 * 3600))
}

fn mark_accurate_stalled() {
    let path = stall_marker();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, b"");
}

fn spawn_worker(bytes: &[u8], extra: &[&str]) -> Result<OcrResult, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg(FLAG)
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("starting OCR helper: {e}"))?;
    // Watchdog: never leave a stuck helper behind.
    let finished = Arc::new(AtomicBool::new(false));
    let pid = child.id();
    {
        let finished = finished.clone();
        std::thread::spawn(move || {
            std::thread::sleep(WORKER_TIMEOUT);
            if !finished.load(Ordering::SeqCst) {
                let _ = Command::new("/bin/kill")
                    .arg("-9")
                    .arg(pid.to_string())
                    .status();
            }
        });
    }
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(bytes)
            .map_err(|e| format!("sending image to OCR helper: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string());
    finished.store(true, Ordering::SeqCst);
    serde_json::from_slice(&out?.stdout)
        .map_err(|_| "OCR helper stopped without a result".to_owned())
}

fn run_fast_in_child(image: &[u8], pii: bool) -> Result<OcrResult, String> {
    let mut args = vec!["--fast"];
    if pii {
        args.push("--pii");
    }
    spawn_worker(image, &args)
}

/// Run the helper on `image` (blocking: call from a background task).
pub fn recognize(image: &CapturedImage, pii: bool) -> Result<OcrResult, String> {
    let png = image
        .encode(capture::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let result = spawn_worker(&png, if pii { &["--pii"] } else { &[] })?;
    match &result.error {
        Some(e) if result.is_empty() => Err(e.clone()),
        _ => Ok(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_json_shape_and_text() {
        let r = OcrResult {
            level: "fast".into(),
            lines: vec![Line {
                text: "hello".into(),
                conf: 1.,
                bbox: [0., 0., 0.5, 0.1],
            }],
            codes: vec![Code {
                payload: "https://kestrel.dev".into(),
                bbox: [0.5, 0.5, 0.2, 0.2],
            }],
            pii: vec![[0.25, 0.5, 0.5, 0.1]],
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains("error"));
        let back: OcrResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
        assert_eq!(r.text(), "https://kestrel.dev\nhello");
        let px = r.pii_pixels(200, 100);
        assert_eq!(
            px,
            vec![PixelRect {
                x: 47,
                y: 47,
                w: 106,
                h: 16
            }]
        );
    }
}
