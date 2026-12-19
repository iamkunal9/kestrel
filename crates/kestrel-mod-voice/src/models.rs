//! whisper.cpp model catalogue and downloader (ADR-0021, ADR-0032): revision-pinned
//! Hugging Face URLs, real sizes, HTTP Range resume into `<file>.part`, SHA-256 verify,
//! atomic rename into `data_dir()/models`.

use kestrel_platform::voice;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

pub struct ModelSpec {
    /// Settings id and UI name suffix ("tiny.en-q5_1").
    pub id: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub note: &'static str,
}

const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

/// Sizes and hashes from the Hugging Face API (`docs/research/05-voice.md` §4).
pub const CATALOG: [ModelSpec; 3] = [
    ModelSpec {
        id: "tiny.en-q5_1",
        file: "ggml-tiny.en-q5_1.bin",
        bytes: 32_166_155,
        sha256: "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b",
        note: "~140 ms latency",
    },
    ModelSpec {
        id: "base.en-q8_0",
        file: "ggml-base.en-q8_0.bin",
        bytes: 81_781_811,
        sha256: "a4d4a0768075e13cfd7e19df3ae2dbc4a68d37d36a7dad45e8410c9a34f8c87e",
        note: "Balanced accuracy",
    },
    ModelSpec {
        id: "large-v3-turbo-q5_0",
        file: "ggml-large-v3-turbo-q5_0.bin",
        bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        note: "Multilingual",
    },
];

/// Bytes per Range request: bounds RAM while downloading.
const CHUNK: u64 = 16 * 1024 * 1024;

pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|m| m.id == id)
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
    format!(
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{}",
        spec.file
    )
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
    /// Bytes safely in the `.part` file.
    pub done: AtomicU64,
    /// Bytes of the in-flight chunk.
    pub chunk: AtomicU64,
    pub cancel: AtomicBool,
}

impl Download {
    pub fn received(&self) -> u64 {
        self.done.load(Ordering::Relaxed) + self.chunk.load(Ordering::Relaxed)
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Next byte range to request, or `None` when the file is complete.
pub fn next_range(have: u64, total: u64) -> Option<(u64, u64)> {
    (have < total).then(|| (have, (have + CHUNK).min(total) - 1))
}

/// Blocking download with resume and verification. Run on a background thread.
pub fn download(spec: &ModelSpec, state: &Download) -> Result<(), String> {
    download_to(&dir(), spec, state)
}

fn download_to(dir: &std::path::Path, spec: &ModelSpec, state: &Download) -> Result<(), String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = part_in(dir, spec);
    loop {
        let have = std::fs::metadata(&part).map_or(0, |m| m.len());
        state.done.store(have, Ordering::Relaxed);
        state.chunk.store(0, Ordering::Relaxed);
        let Some((start, end)) = next_range(have, spec.bytes) else {
            break;
        };
        let req = voice::HttpRequest {
            method: "GET",
            url: url(spec),
            headers: vec![("Range".into(), format!("bytes={start}-{end}"))],
            body: Vec::new(),
            timeout: Duration::from_secs(120),
        };
        let resp = voice::http_send(&req, Some(&state.chunk), Some(&state.cancel))
            .map_err(|e| e.to_string())?;
        let body = match resp.status {
            206 => resp.body,
            // A server that ignores Range sends the whole file; keep only what we need.
            200 => resp.body.get(start as usize..).unwrap_or_default().to_vec(),
            s => return Err(format!("download failed: HTTP {s}")),
        };
        if body.is_empty() {
            return Err("download failed: empty response".into());
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)
            .map_err(|e| e.to_string())?;
        let keep = body.len().min((spec.bytes - start) as usize);
        f.write_all(&body[..keep]).map_err(|e| e.to_string())?;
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
        assert_eq!(size_label(CATALOG[0].bytes), "32.2 MB");
        assert_eq!(size_label(CATALOG[1].bytes), "81.8 MB");
        assert_eq!(size_label(CATALOG[2].bytes), "574 MB");
        assert!(CATALOG.iter().all(|m| m.sha256.len() == 64));
        assert!(url(&CATALOG[0]).ends_with(&format!("{REVISION}/ggml-tiny.en-q5_1.bin")));
    }

    /// Downloads tiny.en (32 MB) into a temp dir, interrupting once to exercise resume,
    /// then (with `--features whisper`) transcribes /tmp/t.wav. Network; run with
    /// `--ignored`. Deletes the model afterwards.
    #[test]
    #[ignore]
    fn downloads_resumes_and_verifies_tiny() {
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
        };
        let first = voice::http_send(&req, None, None).unwrap();
        assert_eq!(first.status, 206);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(part_in(&dir, spec), &first.body).unwrap();
        let started = std::time::Instant::now();
        download_to(&dir, spec, &state).unwrap();
        let file = dir.join(spec.file);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), spec.bytes);
        eprintln!("downloaded + verified in {:.1?}", started.elapsed());
        #[cfg(feature = "whisper")]
        if let Ok(bytes) = std::fs::read("/tmp/t.wav") {
            use crate::engine::Transcriber;
            let pcm: Vec<f32> = bytes[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
                .collect();
            for metal in [true, true] {
                let t = std::time::Instant::now();
                let w = crate::whisper::Whisper {
                    model: file.clone(),
                    metal,
                    language: None,
                };
                let text = w.begin().unwrap().finish(&pcm).unwrap();
                eprintln!("whisper (metal={metal}) in {:.0?}: {text:?}", t.elapsed());
            }
            crate::whisper::unload();
        }
        std::fs::remove_dir_all(&dir).unwrap();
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
