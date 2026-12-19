//! OCR / QR in a short-lived helper process (ADR-0020): `kestrel --ocr-worker [--pii]
//! [--fast] [path]` reads an encoded image (stdin or `path`), runs Vision, prints one JSON
//! object and exits, so Vision's ~30 MB of model caches never live in the menu-bar app.

use kestrel_platform::capture::{self, CapturedImage, NormRect, OcrLevel, PixelRect};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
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
                // The fast helper inherits this worker's process group, so the app's
                // timeout kills both.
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

/// Start this executable as an OCR helper and wait for its JSON result.
///
/// `own_group`: put the helper in a new process group (the app's direct helper), so a
/// timeout kills it together with any fast-mode helper it started. A helper started by
/// a worker stays in its parent's group.
fn spawn_worker(bytes: &[u8], extra: &[&str], own_group: bool) -> Result<OcrResult, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG).args(extra);
    let out = run_helper(cmd, bytes.to_vec(), WORKER_TIMEOUT, own_group)?;
    serde_json::from_slice(&out).map_err(|_| "OCR helper stopped without a result".to_owned())
}

/// Run `cmd` with `input` on stdin and return its stdout, killing it (and its process
/// group, when `own_group`) after `timeout`. The child is always reaped, on every path.
fn run_helper(
    mut cmd: Command,
    input: Vec<u8>,
    timeout: Duration,
    own_group: bool,
) -> Result<Vec<u8>, String> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    if own_group {
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("starting OCR helper: {e}"))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    // The waiter feeds stdin, drains stdout and reaps the child, whatever happens.
    let waiter = std::thread::spawn(move || {
        let wrote = match child.stdin.take() {
            // EPIPE (helper exited early) is reported below; we still wait.
            Some(mut stdin) => stdin.write_all(&input).map_err(|e| e.to_string()),
            None => Ok(()),
        };
        let mut out = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_end(&mut out);
        }
        let status = child.wait();
        let _ = tx.send((wrote, out, status));
    });
    let result = match rx.recv_timeout(timeout) {
        Ok(r) => Ok(r),
        Err(_) => {
            // `child` belongs to the waiter thread, so kill by pid.
            capture::kill_helper(pid, own_group);
            Err(format!("OCR helper timed out after {}s", timeout.as_secs()))
        }
    };
    // After a kill the pipes close and the waiter returns promptly; join so the child is
    // reaped before we return.
    let _ = waiter.join();
    let (wrote, out, status) = result?;
    let status = status.map_err(|e| e.to_string())?;
    if out.is_empty() {
        return Err(match wrote {
            Err(e) => format!("sending image to OCR helper: {e}"),
            Ok(()) => format!("OCR helper exited without output ({status})"),
        });
    }
    Ok(out)
}

fn run_fast_in_child(image: &[u8], pii: bool) -> Result<OcrResult, String> {
    let mut args = vec!["--fast"];
    if pii {
        args.push("--pii");
    }
    spawn_worker(image, &args, false)
}

/// Run the helper on `image` (blocking: call from a background task).
pub fn recognize(image: &CapturedImage, pii: bool) -> Result<OcrResult, String> {
    let png = image
        .encode(capture::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let result = spawn_worker(&png, if pii { &["--pii"] } else { &[] }, true)?;
    match &result.error {
        Some(e) if result.is_empty() => Err(e.clone()),
        _ => Ok(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zombie children of this process (`ps` itself is reaped by `output()`).
    fn zombies() -> Vec<String> {
        let me = std::process::id().to_string();
        let out = Command::new("/bin/ps")
            .args(["-A", "-o", "ppid=,pid=,stat="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::split_whitespace)
            .filter_map(|mut f| Some((f.next()?.to_owned(), f.next()?.to_owned(), f.next()?)))
            .filter(|(ppid, _, stat)| *ppid == me && stat.starts_with('Z'))
            .map(|(_, pid, _)| pid)
            .collect()
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", script]);
        c
    }

    #[cfg(unix)]
    #[test]
    fn helper_is_always_reaped_and_killed_with_its_group() {
        // Exits without reading stdin: the write fails (EPIPE), the child is still reaped.
        let big = vec![0u8; 4 << 20];
        let err = run_helper(sh("exit 3"), big, WORKER_TIMEOUT, true).unwrap_err();
        assert!(err.contains("OCR helper"), "{err}");
        // Normal round trip.
        let out = run_helper(sh("cat"), b"{}".to_vec(), WORKER_TIMEOUT, true).unwrap();
        assert_eq!(out, b"{}");

        // A stuck helper with its own child: both die at the timeout.
        let marker = std::env::temp_dir().join(format!("kestrel-ocr-{}", std::process::id()));
        let script = format!("sleep 30 & echo $! > '{}'; wait", marker.display());
        let started = std::time::Instant::now();
        let err =
            run_helper(sh(&script), Vec::new(), Duration::from_millis(500), true).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let grandchild = std::fs::read_to_string(&marker).unwrap();
        let _ = std::fs::remove_file(&marker);
        let alive = || {
            Command::new("/bin/kill")
                .args(["-0", grandchild.trim()])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while alive() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(), "grandchild {grandchild} survived the group kill");
        assert!(zombies().is_empty(), "zombies: {:?}", zombies());
    }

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
