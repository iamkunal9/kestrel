//! Local speech engine: the vendored tstt C library (ADR-0068). Models are memory-mapped,
//! so loading takes milliseconds; the model stays loaded between dictations and is freed
//! by the module's idle timer (60 s). A fresh load runs one short silent pass so the
//! weights are paged in while the user is still speaking.

use crate::engine::{EngineResult, Session, Transcriber};
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[allow(non_camel_case_types)]
type tstt_model = c_void;

unsafe extern "C" {
    fn tstt_load(path: *const c_char) -> *mut tstt_model;
    fn tstt_free(m: *mut tstt_model);
    fn tstt_set_threads(m: *mut tstt_model, n: c_int) -> c_int;
    fn tstt_set_language(m: *mut tstt_model, lang: *const c_char) -> c_int;
    fn tstt_transcribe(
        m: *mut tstt_model,
        audio: *const f32,
        n: c_int,
        out: *mut c_char,
        cap: usize,
    ) -> c_int;
    fn tstt_transcribe_chunked(
        m: *mut tstt_model,
        audio: *const f32,
        n: c_int,
        max_chunk_s: f32,
        out: *mut c_char,
        cap: usize,
    ) -> c_int;
}

/// Clips longer than this go through tstt's pause-aware chunker (Cohere models take at
/// most ~35 s per call; attention cost grows with the square of the length).
const CHUNK_OVER_S: usize = 30;
/// Worker threads; tstt's workers sleep when idle, and results do not depend on it.
const MAX_THREADS: usize = 4;

/// An owned model handle. tstt models are not safe for concurrent transcription, so it
/// only lives behind `MODEL`'s mutex.
struct Model(*mut tstt_model);

// SAFETY: the handle is only used while holding `MODEL`'s lock (one thread at a time).
unsafe impl Send for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: a non-null pointer from tstt_load, freed exactly once.
        unsafe { tstt_free(self.0) };
    }
}

impl Model {
    fn load(path: &Path) -> EngineResult<Self> {
        let c = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| "model path contains a NUL byte")?;
        // SAFETY: a valid C string; tstt validates the whole file and returns NULL on error.
        let m = unsafe { tstt_load(c.as_ptr()) };
        if m.is_null() {
            return Err("the speech model file is damaged; delete and download it again".into());
        }
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAX_THREADS);
        // SAFETY: valid model.
        unsafe { tstt_set_threads(m, threads as c_int) };
        Ok(Self(m))
    }

    /// `lang`: two-letter code or "auto"; models without language support ignore it.
    fn transcribe(&self, pcm: &[f32], lang: &str) -> EngineResult<String> {
        let lang = CString::new(lang).unwrap_or_else(|_| c"auto".into());
        // SAFETY: valid model and C string. An unsupported code returns -1; fall back to
        // detection rather than failing the dictation.
        unsafe {
            if tstt_set_language(self.0, lang.as_ptr()) != 0 {
                tstt_set_language(self.0, c"auto".as_ptr());
            }
        }
        let n = c_int::try_from(pcm.len()).map_err(|_| "clip is too long")?;
        // Generous: ~32 bytes per second of audio, plus room for short clips.
        let mut out = vec![0u8; 4096 + pcm.len() / 500];
        // SAFETY: `pcm` holds `n` samples; `out` is writable for its full length and tstt
        // NUL-terminates within `cap`.
        let len = unsafe {
            if pcm.len() > CHUNK_OVER_S * crate::dsp::RATE as usize {
                tstt_transcribe_chunked(
                    self.0,
                    pcm.as_ptr(),
                    n,
                    0.0,
                    out.as_mut_ptr().cast(),
                    out.len(),
                )
            } else {
                tstt_transcribe(self.0, pcm.as_ptr(), n, out.as_mut_ptr().cast(), out.len())
            }
        };
        let len = usize::try_from(len).map_err(|_| "the local speech engine failed")?;
        out.truncate(len.min(out.len()));
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
}

struct Loaded {
    path: PathBuf,
    model: Model,
}

static MODEL: Mutex<Option<Loaded>> = Mutex::new(None);

fn ensure_loaded(path: &Path) -> EngineResult<()> {
    let mut slot = MODEL.lock().map_err(|_| "speech engine: lock poisoned")?;
    if slot.as_ref().is_some_and(|l| l.path == path) {
        return Ok(());
    }
    *slot = None;
    if !path.exists() {
        return Err("download a speech model in Settings › Voice".into());
    }
    let started = std::time::Instant::now();
    let model = Model::load(path)?;
    // Page the weights in now (the user is still speaking) instead of on release.
    let _ = model.transcribe(&[0.0; crate::dsp::RATE as usize / 2], "auto");
    log::info!(
        "local speech: loaded and warmed {} in {:.1?}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        started.elapsed()
    );
    *slot = Some(Loaded {
        path: path.to_owned(),
        model,
    });
    Ok(())
}

/// Free the model (idle timer, module suspend).
pub fn unload() {
    if let Ok(mut slot) = MODEL.lock()
        && slot.take().is_some()
    {
        log::info!("local speech: model unloaded");
    }
}

pub struct Local {
    pub model: PathBuf,
    pub language: Option<String>,
}

struct LocalSession {
    lang: String,
}

/// "en_US" / "pt-BR" → "en" / "pt"; no setting → automatic detection.
fn lang_code(language: Option<&str>) -> String {
    language
        .and_then(|l| l.split(['_', '-']).next())
        .filter(|c| c.len() == 2)
        .map_or_else(|| "auto".to_owned(), str::to_ascii_lowercase)
}

impl Transcriber for Local {
    fn begin(&self) -> EngineResult<Box<dyn Session>> {
        ensure_loaded(&self.model)?;
        Ok(Box::new(LocalSession {
            lang: lang_code(self.language.as_deref()),
        }))
    }
}

impl Session for LocalSession {
    fn finish(self: Box<Self>, pcm: &[f32]) -> EngineResult<String> {
        let slot = MODEL.lock().map_err(|_| "speech engine: lock poisoned")?;
        let loaded = slot.as_ref().ok_or("speech engine: model was unloaded")?;
        loaded.model.transcribe(pcm, &self.lang)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes() {
        assert_eq!(lang_code(None), "auto");
        assert_eq!(lang_code(Some("en_US")), "en");
        assert_eq!(lang_code(Some("pt-BR")), "pt");
        assert_eq!(lang_code(Some("ES")), "es");
        assert_eq!(lang_code(Some("yue")), "auto");
    }

    #[test]
    fn rejects_files_that_are_not_models() {
        // Links the vendored library and exercises its validation without a download.
        let p = std::env::temp_dir().join(format!("kestrel-not-a-model-{}", std::process::id()));
        std::fs::write(&p, b"not a model").unwrap();
        assert!(Model::load(&p).is_err());
        std::fs::remove_file(&p).unwrap();
        assert!(Model::load(Path::new("/nonexistent/model.tstt")).is_err());
    }
}
