//! Local speech model catalogue and downloader (ADR-0021, ADR-0032, ADR-0068): pinned
//! release URLs, real sizes, HTTP Range resume into `<file>.part`, SHA-256 verify,
//! atomic rename into `data_dir()/models`.

use kestrel_platform::voice;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

pub struct ModelSpec {
    /// Settings id ("parakeet-en-q8").
    pub id: &'static str,
    /// Shown in Settings.
    pub name: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub note: &'static str,
}

/// tstt's converted int8 models, release v0.3.0 (ADR-0068); hashes from its SHA256SUMS,
/// checked against the files. Weights: NVIDIA (CC-BY-4.0), Cohere (Apache-2.0).
#[cfg(test)]
const RELEASE: &str = "https://github.com/spelabs-ai/tstt/releases/download/v0.3.0";

pub const CATALOG: [ModelSpec; 2] = [
    ModelSpec {
        id: "parakeet-en-q8",
        name: "Parakeet · English",
        file: "parakeet-tdt-ctc-110m.q8.tstt",
        url: "https://github.com/spelabs-ai/tstt/releases/download/v0.3.0/accurate.q8.tstt",
        bytes: 116_518_407,
        sha256: "2a817b96d9c9e134d413fbab0d6815bc95dd320a9bafb75f8d03434f04bfbc70",
        note: "NVIDIA Parakeet 110M · fastest, punctuated",
    },
    ModelSpec {
        id: "cohere-nano-q8",
        name: "Cohere Nano · 14 languages",
        file: "cohere-transcribe-2-nano.q8.tstt",
        url: "https://github.com/spelabs-ai/tstt/releases/download/v0.3.0/cohere_nano.q8.tstt",
        bytes: 445_565_308,
        sha256: "f0a4de440b240bf4703122749826814f3f21194d1568dac0f14887fcc48762fe",
        note: "Cohere Transcribe 2 Nano · detects the language",
    },
];

/// Bytes per Range request. The body streams straight into `.part`, so this bounds only
/// how much one request covers, not RAM.
const CHUNK: u64 = 16 * 1024 * 1024;
/// A request fails when no bytes arrive for this long (no total deadline: slow links
/// must be able to finish; ADR-0042).
const IDLE: Duration = Duration::from_secs(30);
/// Failed attempts per chunk (without progress) before giving up.
const RETRIES: u32 = 3;
const BACKOFF: Duration = Duration::from_secs(2);
/// `.part` write buffer: a few hundred writes per 16 MB chunk instead of thousands.
const WRITE_BUFFER: usize = 256 * 1024;

pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|m| m.id == id)
}

/// The configured model, or the default when the id is unknown (e.g. an old whisper id).
pub fn spec_or_default(id: &str) -> &'static ModelSpec {
    spec(id).unwrap_or(&CATALOG[0])
}

pub fn dir() -> PathBuf {
    kestrel_platform::data_dir().join("models")
}

pub fn path(spec: &ModelSpec) -> PathBuf {
    dir().join(spec.file)
}

fn part_path(spec: &ModelSpec) -> PathBuf {
    part_in(&dir(), spec)
}

fn part_in(dir: &std::path::Path, spec: &ModelSpec) -> PathBuf {
    dir.join(format!("{}.part", spec.file))
}

pub fn url(spec: &ModelSpec) -> String {
    spec.url.to_owned()
}

pub fn installed(spec: &ModelSpec) -> bool {
    std::fs::metadata(path(spec)).is_ok_and(|m| m.len() == spec.bytes)
}

/// Bytes already on disk from an interrupted download.
pub fn partial_bytes(spec: &ModelSpec) -> u64 {
    std::fs::metadata(part_path(spec)).map_or(0, |m| m.len())
}

pub fn delete(spec: &ModelSpec) {
    let _ = std::fs::remove_file(path(spec));
    let _ = std::fs::remove_file(part_path(spec));
}

/// "32.2 MB" (decimal, like Finder and Hugging Face).
pub fn size_label(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 100.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// Live progress shared with the UI.
#[derive(Default)]
pub struct Download {
    /// Bytes in the `.part` file, updated as they are appended.
    pub done: AtomicU64,
    pub cancel: AtomicBool,
}

impl Download {
    pub fn received(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Next byte range to request, or `None` when the file is complete.
pub fn next_range(have: u64, total: u64) -> Option<(u64, u64)> {
    (have < total).then(|| (have, (have + CHUNK).min(total) - 1))
}

/// One ranged GET whose body is handed over as it arrives (`on_data(status, bytes)`;
/// return false to stop). Real network in the app, a script in tests.
pub trait Transport {
    fn get(
        &self,
        url: &str,
        range: (u64, u64),
        cancel: &AtomicBool,
        on_data: &mut dyn FnMut(u16, &[u8]) -> bool,
    ) -> Result<u16, String>;
}

/// NSURLSession streaming with an idle timeout.
struct Net;

impl Transport for Net {
    fn get(
        &self,
        url: &str,
        (start, end): (u64, u64),
        cancel: &AtomicBool,
        on_data: &mut dyn FnMut(u16, &[u8]) -> bool,
    ) -> Result<u16, String> {
        let req = voice::HttpRequest {
            method: "GET",
            url: url.to_owned(),
            headers: vec![("Range".into(), format!("bytes={start}-{end}"))],
            body: Vec::new(),
            timeout: IDLE,
            follow_redirects: true,
        };
        voice::http_stream(&req, IDLE, Some(cancel), on_data).map_err(|e| e.to_string())
    }
}

/// Retry policy, a parameter so tests need not sleep.
#[derive(Clone, Copy)]
pub struct Policy {
    pub retries: u32,
    pub backoff: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            retries: RETRIES,
            backoff: BACKOFF,
        }
    }
}

/// Outcome of one request for one chunk.
#[derive(Debug, PartialEq)]
enum Attempt {
    /// Bytes appended to `.part` (may be short of the chunk; the next pass resumes).
    Progress(u64),
    /// Worth another try (network error, stall, 5xx).
    Retry(String),
    /// Give up now (cancelled, 4xx, server ignores Range, disk error).
    Fatal(String),
}

/// Blocking download with resume and verification. Run on a background thread.
pub fn download(spec: &ModelSpec, state: &Download) -> Result<(), String> {
    download_to(&dir(), spec, state, &Net, Policy::default())
}

/// Fetch `start..=end` (clamped to the file) and append it to `file` as it arrives.
fn fetch_chunk(
    t: &dyn Transport,
    url: &str,
    (start, end): (u64, u64),
    total: u64,
    file: &mut dyn std::io::Write,
    state: &Download,
) -> Attempt {
    let mut written = 0u64;
    let mut io_err = None;
    let result = t.get(url, (start, end), &state.cancel, &mut |status, bytes| {
        // 206 is the expected answer. A 200 carries the whole file: usable only when we
        // want it from the start, otherwise it would corrupt the resume.
        let limit = match status {
            206 => end + 1 - start,
            200 if start == 0 => total,
            _ => return false,
        };
        let room = limit.saturating_sub(written) as usize;
        let take = room.min(bytes.len());
        if let Err(e) = file.write_all(&bytes[..take]) {
            io_err = Some(e.to_string());
            return false;
        }
        written += take as u64;
        state.done.store(start + written, Ordering::Relaxed);
        take == bytes.len()
    });
    if let Some(e) = io_err {
        return Attempt::Fatal(format!("writing the model failed: {e}"));
    }
    if state.cancel.load(Ordering::Relaxed) {
        return Attempt::Fatal("cancelled".into());
    }
    match result {
        Ok(200) if start > 0 => {
            Attempt::Fatal("the server ignored the Range request; cannot resume".into())
        }
        Ok(200 | 206) if written > 0 => Attempt::Progress(written),
        Ok(200 | 206) => Attempt::Retry("empty response".into()),
        Ok(s @ (408 | 429 | 500..=599)) => Attempt::Retry(format!("HTTP {s}")),
        Ok(s) => Attempt::Fatal(format!("download failed: HTTP {s}")),
        Err(e) if written > 0 => {
            log::info!("voice: download interrupted after {written} B: {e}");
            Attempt::Progress(written)
        }
        Err(e) => Attempt::Retry(e),
    }
}

/// Sleep `d`, waking early (false) when cancelled.
fn backoff(d: Duration, cancel: &AtomicBool) -> bool {
    let until = std::time::Instant::now() + d;
    while std::time::Instant::now() < until {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(d));
    }
    !cancel.load(Ordering::Relaxed)
}

fn download_to(
    dir: &std::path::Path,
    spec: &ModelSpec,
    state: &Download,
    transport: &dyn Transport,
    policy: Policy,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = part_in(dir, spec);
    let url = url(spec);
    let mut failures = 0u32;
    let mut last_range = None;
    loop {
        let have = std::fs::metadata(&part).map_or(0, |m| m.len());
        state.done.store(have, Ordering::Relaxed);
        let Some(range) = next_range(have, spec.bytes) else {
            break;
        };
        if last_range.is_some_and(|(s, _)| s != range.0) {
            failures = 0; // a new chunk gets its own retries
        }
        last_range = Some(range);
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)
            .map_err(|e| e.to_string())?;
        // NSURLSession hands over ~16–64 KB pieces: batch them into fewer writes.
        let mut f = std::io::BufWriter::with_capacity(WRITE_BUFFER, f);
        let attempt = fetch_chunk(transport, &url, range, spec.bytes, &mut f, state);
        // Flush before the next pass reads the `.part` length (and keep the bytes of a
        // cancelled or failed chunk for resume).
        if let Err(e) = std::io::Write::flush(&mut f) {
            return Err(format!("writing the model failed: {e}"));
        }
        drop(f);
        match attempt {
            Attempt::Progress(_) => {}
            Attempt::Fatal(e) => return Err(e),
            Attempt::Retry(e) => {
                failures += 1;
                if failures > policy.retries {
                    return Err(format!("download failed: {e}"));
                }
                log::info!("voice: download retry {failures}/{}: {e}", policy.retries);
                if !backoff(policy.backoff * 2u32.pow(failures - 1), &state.cancel) {
                    return Err("cancelled".into());
                }
            }
        }
    }
    let digest = voice::sha256_file(&part).map_err(|e| e.to_string())?;
    if hex(&digest) != spec.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err("checksum mismatch; the download was discarded".into());
    }
    std::fs::rename(&part, dir.join(spec.file)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_real_sizes() {
        assert_eq!(size_label(CATALOG[0].bytes), "117 MB");
        assert_eq!(size_label(CATALOG[1].bytes), "446 MB");
        assert!(CATALOG.iter().all(|m| m.sha256.len() == 64));
        assert!(CATALOG.iter().all(|m| m.url.starts_with(RELEASE)));
        assert_eq!(
            spec("parakeet-en-q8").map(|m| m.file),
            Some(CATALOG[0].file)
        );
    }

    /// Downloads Parakeet (117 MB) from the pinned release into a temp dir, interrupting
    /// once to exercise Range resume across GitHub's redirect, then (with
    /// `--features local`) transcribes /tmp/t.wav. Network; run with `--ignored`.
    /// Deletes the model afterwards.
    #[test]
    #[ignore]
    fn downloads_resumes_and_verifies_parakeet() {
        let dir = std::env::temp_dir().join(format!("kestrel-models-{}", std::process::id()));
        let spec = &CATALOG[0];
        // Seed a partial file with the first real chunk to prove Range resume.
        let state = Download::default();
        let req = voice::HttpRequest {
            method: "GET",
            url: url(spec),
            headers: vec![("Range".into(), "bytes=0-999999".into())],
            body: Vec::new(),
            timeout: Duration::from_secs(60),
            follow_redirects: true,
        };
        let first = voice::http_send(&req, None, None).unwrap();
        assert_eq!(first.status, 206);
        assert_eq!(first.body.len(), 1_000_000);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(part_in(&dir, spec), &first.body).unwrap();
        let started = std::time::Instant::now();
        download_to(&dir, spec, &state, &Net, Policy::default()).unwrap();
        let file = dir.join(spec.file);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), spec.bytes);
        eprintln!("downloaded + verified in {:.1?}", started.elapsed());
        #[cfg(feature = "local")]
        if let Ok(bytes) = std::fs::read("/tmp/t.wav") {
            use crate::engine::Transcriber;
            let pcm: Vec<f32> = bytes[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
                .collect();
            for run in 0..2 {
                let t = std::time::Instant::now();
                let e = crate::local::Local {
                    model: file.clone(),
                    language: None,
                };
                let text = e.begin().unwrap().finish(&pcm).unwrap();
                eprintln!("local run {run} in {:.0?}: {text:?}", t.elapsed());
            }
            crate::local::unload();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What the fake server does for one request.
    #[derive(Clone, Copy, Debug)]
    enum Step {
        /// Serve the range (206) in pieces of `piece` bytes.
        Ok {
            piece: usize,
        },
        /// Send `n` bytes of the range, then fail like a dropped connection.
        DropAfter(usize),
        /// Fail before any byte (DNS, refused, stall).
        Error,
        /// Ignore Range: 200 with the whole file.
        Whole,
        Status(u16),
    }

    struct Fake {
        data: Vec<u8>,
        script: std::sync::Mutex<std::collections::VecDeque<Step>>,
        requests: std::sync::Mutex<Vec<(u64, u64)>>,
    }

    impl Fake {
        fn new(data: Vec<u8>, script: &[Step]) -> Self {
            Self {
                data,
                script: std::sync::Mutex::new(script.iter().copied().collect()),
                requests: Default::default(),
            }
        }
    }

    impl Transport for Fake {
        fn get(
            &self,
            _url: &str,
            (start, end): (u64, u64),
            _cancel: &AtomicBool,
            on_data: &mut dyn FnMut(u16, &[u8]) -> bool,
        ) -> Result<u16, String> {
            self.requests.lock().unwrap().push((start, end));
            let step = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Step::Ok { piece: 7 });
            let range = &self.data[start as usize..=end as usize];
            match step {
                Step::Ok { piece } => {
                    for p in range.chunks(piece) {
                        if !on_data(206, p) {
                            break;
                        }
                    }
                    Ok(206)
                }
                Step::DropAfter(n) => {
                    on_data(206, &range[..n.min(range.len())]);
                    Err("connection lost".into())
                }
                Step::Error => Err("timed out".into()),
                Step::Whole => {
                    for p in self.data.chunks(5) {
                        if !on_data(200, p) {
                            return Ok(200);
                        }
                    }
                    Ok(200)
                }
                Step::Status(s) => {
                    on_data(s, b"<html>error page</html>");
                    Ok(s)
                }
            }
        }
    }

    fn fake_spec(data: &[u8]) -> &'static ModelSpec {
        Box::leak(Box::new(ModelSpec {
            id: "test",
            name: "Test",
            file: "test.bin",
            url: "https://example.invalid/test.bin",
            bytes: data.len() as u64,
            sha256: Box::leak(hex(&voice::sha256(data)).into_boxed_str()),
            note: "",
        }))
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("kestrel-dl-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const FAST: Policy = Policy {
        retries: 3,
        backoff: Duration::ZERO,
    };

    fn payload(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn run(
        data: &[u8],
        script: &[Step],
        seed: &[u8],
    ) -> (Result<(), String>, Fake, std::path::PathBuf) {
        let dir = temp_dir("run");
        let spec = fake_spec(data);
        std::fs::create_dir_all(&dir).unwrap();
        if !seed.is_empty() {
            std::fs::write(part_in(&dir, spec), seed).unwrap();
        }
        let fake = Fake::new(data.to_vec(), script);
        let state = Download::default();
        let r = download_to(&dir, spec, &state, &fake, FAST);
        if r.is_ok() {
            assert_eq!(std::fs::read(dir.join(spec.file)).unwrap(), data);
            assert_eq!(state.received(), data.len() as u64);
        }
        (r, fake, dir)
    }

    #[test]
    fn streams_pieces_into_part_and_verifies() {
        let data = payload(1000);
        let (r, fake, dir) = run(&data, &[Step::Ok { piece: 3 }], &[]);
        r.unwrap();
        assert_eq!(fake.requests.lock().unwrap().as_slice(), &[(0, 999)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dropped_connection_keeps_bytes_and_resumes_from_them() {
        let data = payload(1000);
        let (r, fake, dir) = run(&data, &[Step::DropAfter(400), Step::Ok { piece: 64 }], &[]);
        r.unwrap();
        assert_eq!(
            fake.requests.lock().unwrap().as_slice(),
            &[(0, 999), (400, 999)],
            "second request starts where the first stopped"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retries_three_times_then_gives_up() {
        let data = payload(100);
        let (r, fake, dir) = run(&data, &[Step::Error, Step::Error, Step::Status(503)], &[]);
        r.unwrap();
        assert_eq!(fake.requests.lock().unwrap().len(), 4);
        std::fs::remove_dir_all(&dir).unwrap();

        let all_fail = [Step::Error; 4];
        let (r, fake, dir) = run(&data, &all_fail, &[]);
        assert!(r.unwrap_err().contains("timed out"));
        assert_eq!(fake.requests.lock().unwrap().len(), 4, "1 try + 3 retries");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_200_when_resuming_but_accepts_it_from_zero() {
        let data = payload(300);
        let (r, fake, dir) = run(&data, &[Step::Whole], &data[..100]);
        assert!(r.unwrap_err().contains("Range"));
        assert_eq!(fake.requests.lock().unwrap().len(), 1, "not retried");
        assert_eq!(
            std::fs::metadata(dir.join("test.bin.part")).unwrap().len(),
            100,
            "nothing appended to the partial file"
        );
        std::fs::remove_dir_all(&dir).unwrap();

        let (r, _, dir) = run(&data, &[Step::Whole], &[]);
        r.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn client_errors_are_fatal_and_never_written() {
        let data = payload(50);
        let (r, fake, dir) = run(&data, &[Step::Status(404)], &[]);
        assert!(r.unwrap_err().contains("404"));
        assert_eq!(fake.requests.lock().unwrap().len(), 1);
        assert_eq!(
            std::fs::metadata(dir.join("test.bin.part")).map_or(0, |m| m.len()),
            0
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_download_is_discarded() {
        let data = payload(64);
        let mut bad = data.clone();
        bad[0] ^= 0xff;
        let dir = temp_dir("corrupt");
        let spec = fake_spec(&data);
        let fake = Fake::new(bad, &[]);
        let r = download_to(&dir, spec, &Download::default(), &fake, FAST);
        assert!(r.unwrap_err().contains("checksum"));
        assert!(!part_in(&dir, spec).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ranges_resume_and_finish() {
        assert_eq!(next_range(0, 10), Some((0, 9)));
        assert_eq!(next_range(0, CHUNK * 2 + 5), Some((0, CHUNK - 1)));
        assert_eq!(
            next_range(CHUNK * 2, CHUNK * 2 + 5),
            Some((CHUNK * 2, CHUNK * 2 + 4))
        );
        assert_eq!(next_range(10, 10), None);
    }
}
