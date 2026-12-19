//! Local whisper.cpp engine via whisper-rs (optional `whisper` feature, ADR-0021,
//! ADR-0032). The model stays loaded between dictations and is dropped by the module's
//! idle timer (60 s), returning the process to its idle footprint.

use crate::engine::{EngineResult, Session, Transcriber};
use std::path::PathBuf;
use std::sync::Mutex;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

struct Loaded {
    path: PathBuf,
    metal: bool,
    ctx: WhisperContext,
}

static MODEL: Mutex<Option<Loaded>> = Mutex::new(None);

pub struct Whisper {
    pub model: PathBuf,
    pub metal: bool,
    pub language: Option<String>,
}

struct WhisperSession {
    language: Option<String>,
}

fn ensure_loaded(path: &PathBuf, metal: bool) -> EngineResult<()> {
    let mut slot = MODEL.lock().map_err(|_| "whisper: lock poisoned")?;
    if slot
        .as_ref()
        .is_some_and(|l| &l.path == path && l.metal == metal)
    {
        return Ok(());
    }
    *slot = None;
    if !path.exists() {
        return Err("download a whisper model in Settings › Voice".into());
    }
    let mut params = WhisperContextParameters::default();
    params.use_gpu(metal).flash_attn(metal);
    let started = std::time::Instant::now();
    let ctx = WhisperContext::new_with_params(path, params).map_err(|e| format!("whisper: {e}"))?;
    log::info!(
        "whisper: loaded {} in {:.1?}",
        path.display(),
        started.elapsed()
    );
    *slot = Some(Loaded {
        path: path.clone(),
        metal,
        ctx,
    });
    Ok(())
}

/// Free the model (idle timer, module suspend).
pub fn unload() {
    if let Ok(mut slot) = MODEL.lock()
        && slot.take().is_some()
    {
        log::info!("whisper: model unloaded");
    }
}

impl Transcriber for Whisper {
    fn begin(&self) -> EngineResult<Box<dyn Session>> {
        ensure_loaded(&self.model, self.metal)?;
        Ok(Box::new(WhisperSession {
            language: self.language.clone(),
        }))
    }
}

impl Session for WhisperSession {
    fn finish(self: Box<Self>, pcm: &[f32]) -> EngineResult<String> {
        let slot = MODEL.lock().map_err(|_| "whisper: lock poisoned")?;
        let loaded = slot.as_ref().ok_or("whisper: model was unloaded")?;
        let mut state = loaded
            .ctx
            .create_state()
            .map_err(|e| format!("whisper: {e}"))?;
        let lang = self
            .language
            .as_deref()
            .map(|l| l.split(['_', '-']).next().unwrap_or(l).to_owned());
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some(lang.as_deref().unwrap_or("auto")));
        params.set_no_context(true);
        params.set_single_segment(pcm.len() < 30 * crate::dsp::RATE as usize);
        params.set_suppress_blank(true);
        params.set_no_speech_thold(0.6);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        state
            .full(params, pcm)
            .map_err(|e| format!("whisper: {e}"))?;
        let mut text = String::new();
        for seg in state.as_iter() {
            if let Ok(s) = seg.to_str_lossy() {
                text.push_str(&s);
            }
        }
        Ok(text)
    }
}
