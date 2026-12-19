//! Dictation state machine: fn/hotkey → capture → engine → paste (ADR-0016, ADR-0021,
//! ADR-0032).
//!
//! Idle costs nothing: no stream, no timers; the fn event tap only wakes on modifier
//! changes. The mic stream exists only while Listening. Audio lives in RAM and is dropped
//! right after transcription; the last 50 transcripts are kept in memory only.

use crate::dsp::{self, LevelMeter, Resampler};
use crate::engine::{EngineConfig, EngineResult, Session, clean};
use crate::hud::{self, BARS};
use crate::models::{self, Download, ModelSpec};
use crate::press::{Press, Release};
use crate::settings::{EngineKind, voice_settings};
use gpui::{AnyWindowHandle, App, AppContext, Global, SharedString, Task};
use kestrel_module_api::shell::{self, PasteMode};
use kestrel_platform::voice::{AudioFormat, AudioInput};
use kestrel_platform::{FnKeyEvent, FnKeyMonitor, Permission, PermissionState, permissions};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const HISTORY: usize = 50;
/// Longest clip kept (5 min ≈ 19 MB of f32); later audio is ignored.
const MAX_SAMPLES: usize = dsp::RATE as usize * 300;
const NOTICE_FOR: Duration = Duration::from_millis(1800);
/// whisper model is dropped this long after its last use.
const WHISPER_IDLE: Duration = Duration::from_secs(60);

// ------------------------------------------------------------------ recorder

/// Shared between the audio thread (push) and the UI (levels) for one dictation.
#[derive(Default)]
pub struct Recorder(Mutex<RecInner>);

#[derive(Default)]
struct RecInner {
    rate: u32,
    resampler: Option<Resampler>,
    mono: Vec<f32>,
    pcm: Vec<f32>,
    meter: LevelMeter,
    levels: [f32; BARS],
    got_audio: bool,
}

impl Recorder {
    /// Audio-thread entry: downmix, resample to 16 kHz, update the level bars.
    pub fn push(&self, data: &[f32], fmt: AudioFormat) {
        let Ok(mut g) = self.0.lock() else { return };
        let RecInner {
            rate,
            resampler,
            mono,
            pcm,
            meter,
            levels,
            got_audio,
        } = &mut *g;
        if resampler.is_none() || *rate != fmt.sample_rate {
            *rate = fmt.sample_rate;
            *resampler = Some(Resampler::new(fmt.sample_rate));
            pcm.reserve(dsp::RATE as usize * 30);
        }
        *got_audio = true;
        if pcm.len() >= MAX_SAMPLES {
            return;
        }
        mono.clear();
        dsp::downmix(data, fmt.channels, mono);
        let start = pcm.len();
        if let Some(r) = resampler.as_mut() {
            r.process(mono, pcm);
        }
        meter.push(&pcm[start..], |l| {
            levels.rotate_left(1);
            levels[BARS - 1] = l;
        });
    }

    fn take_pcm(&self) -> Vec<f32> {
        self.0
            .lock()
            .map(|mut g| std::mem::take(&mut g.pcm))
            .unwrap_or_default()
    }

    fn levels(&self) -> ([f32; BARS], bool) {
        self.0
            .lock()
            .map(|g| (g.levels, g.got_audio))
            .unwrap_or_default()
    }
}

// ------------------------------------------------------------------ state

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Hold fn; release transcribes.
    Fn,
    /// Toggle hotkey / Dictate button / command.
    Toggle,
    /// Dev hooks (`KESTREL_OPEN=voice-hud|voice-file:`): no mic, never pastes.
    Dev,
}

type SessionTask = Task<EngineResult<Box<dyn Session>>>;

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Listening {
        trigger: Trigger,
        started: Instant,
        input: Option<AudioInput>,
        recorder: Arc<Recorder>,
        session: Option<SessionTask>,
        engine: EngineKind,
    },
    Transcribing {
        _task: Option<Task<()>>,
    },
}

pub struct Dictation {
    pub key: u64,
    pub text: String,
    pub at: SystemTime,
}

struct DownloadEntry {
    state: Arc<Download>,
    running: bool,
    error: Option<String>,
}

#[derive(Default)]
pub struct Voice {
    active: bool,
    phase: Phase,
    press: Press,
    epoch: u64,
    monitor: Option<FnKeyMonitor>,
    fn_task: Option<Task<()>>,
    hud: Option<AnyWindowHandle>,
    hud_gen: u64,
    /// Global Esc grabbed while the live HUD is up (the HUD has no cancel button).
    esc_grab: Option<u32>,
    notice_task: Option<Task<()>>,
    history: VecDeque<Dictation>,
    next_key: u64,
    downloads: Vec<(&'static str, DownloadEntry)>,
    download_ticker: Option<Task<()>>,
    unload_task: Option<Task<()>>,
    /// Last engine error, shown in the settings pane.
    pub last_error: Option<String>,
    demo_levels: bool,
}

impl Global for Voice {}

fn voice(cx: &mut App) -> &mut Voice {
    cx.default_global::<Voice>()
}

// ------------------------------------------------------------------ lifecycle

pub fn activate(cx: &mut App) {
    voice(cx).active = true;
    ensure_fn_monitor(cx);
}

pub fn suspend(cx: &mut App) {
    cancel(cx);
    let v = voice(cx);
    v.active = false;
    v.monitor = None;
    v.fn_task = None;
    v.unload_task = None;
    #[cfg(feature = "whisper")]
    crate::whisper::unload();
}

/// Run the fn event tap iff the module is on, "hold fn" is enabled and Accessibility is
/// granted. Cheap; called on activation, settings changes and when our UI renders (the
/// usual moment after the user granted Accessibility).
pub fn ensure_fn_monitor(cx: &mut App) {
    let want = cx.try_global::<Voice>().is_some_and(|v| v.active) && voice_settings(cx).hold_fn;
    let v = voice(cx);
    if !want {
        v.monitor = None;
        v.fn_task = None;
        return;
    }
    if v.monitor.is_some()
        || permissions::check(Permission::Accessibility) != PermissionState::Granted
    {
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    match FnKeyMonitor::start(tx) {
        Ok(m) => {
            let task = cx.spawn(async move |cx| {
                while let Ok(event) = rx.recv().await {
                    cx.update(|cx| on_fn(event, cx));
                }
            });
            let v = voice(cx);
            v.monitor = Some(m);
            v.fn_task = Some(task);
            log::info!("voice: hold-fn monitor running");
        }
        Err(e) => log::warn!("voice: {e}"),
    }
}

fn on_fn(event: FnKeyEvent, cx: &mut App) {
    let fn_listening = matches!(
        voice(cx).phase,
        Phase::Listening {
            trigger: Trigger::Fn,
            ..
        }
    );
    match event {
        FnKeyEvent::Down => {
            if matches!(voice(cx).phase, Phase::Idle) {
                voice(cx).press.down(Instant::now());
                start(Trigger::Fn, cx);
            }
        }
        FnKeyEvent::Up if fn_listening => match voice(cx).press.up(Instant::now()) {
            Release::Transcribe => stop(cx),
            Release::Tap => cancel(cx),
            Release::Unmatched => {}
        },
        FnKeyEvent::Up => {}
        FnKeyEvent::Cancel => cancel(cx),
        FnKeyEvent::Chord if fn_listening => {
            voice(cx).press.reset();
            cancel(cx);
        }
        FnKeyEvent::Chord => {}
    }
}

// ------------------------------------------------------------------ public actions

pub fn is_listening(cx: &App) -> bool {
    cx.try_global::<Voice>()
        .is_some_and(|v| matches!(v.phase, Phase::Listening { .. }))
}

pub fn is_busy(cx: &App) -> bool {
    cx.try_global::<Voice>()
        .is_some_and(|v| !matches!(v.phase, Phase::Idle))
}

/// "Listening 0:04" / "Transcribing" for the popover header badge.
pub fn status_text(cx: &App) -> Option<String> {
    match &cx.try_global::<Voice>()?.phase {
        Phase::Idle => None,
        Phase::Listening { started, .. } => {
            let s = started.elapsed().as_secs();
            Some(format!("Listening {}:{:02}", s / 60, s % 60))
        }
        Phase::Transcribing { .. } => Some("Transcribing".into()),
    }
}

/// Toggle hotkey / Dictate button: start, or stop and transcribe.
pub fn toggle(cx: &mut App) {
    match voice(cx).phase {
        Phase::Idle => start(Trigger::Toggle, cx),
        Phase::Listening { .. } => stop(cx),
        Phase::Transcribing { .. } => {}
    }
}

pub fn start(trigger: Trigger, cx: &mut App) {
    if !matches!(voice(cx).phase, Phase::Idle) {
        return;
    }
    if trigger != Trigger::Dev {
        match permissions::check(Permission::Microphone) {
            PermissionState::Granted => {}
            PermissionState::NotDetermined => {
                permissions::request(Permission::Microphone);
                return notice("Allow microphone access, then try again", cx);
            }
            PermissionState::Denied => {
                return notice("Microphone access is off (Settings › General)", cx);
            }
        }
    }
    // The app to paste into: the HUD never takes focus, so this stays frontmost.
    shell::remember_frontmost(cx);

    let recorder = Arc::new(Recorder::default());
    let input = if trigger == Trigger::Dev {
        None
    } else {
        let sink = recorder.clone();
        match AudioInput::start(Box::new(move |data, fmt| sink.push(data, fmt))) {
            Ok((input, fmt)) => {
                log::info!("voice: mic {} Hz × {}", fmt.sample_rate, fmt.channels);
                Some(input)
            }
            Err(e) => return notice(&e.to_string(), cx),
        }
    };

    let s = voice_settings(cx);
    let config = EngineConfig::from_settings(&s);
    let engine = config.kind;
    let session = cx.background_spawn(async move { config.transcriber().begin() });

    let v = voice(cx);
    v.epoch += 1;
    v.notice_task = None;
    v.unload_task = None;
    v.demo_levels = false;
    v.phase = Phase::Listening {
        trigger,
        started: Instant::now(),
        input,
        recorder,
        session: Some(session),
        engine,
    };
    open_hud(None, cx);
    cx.refresh_windows();
}

/// Stop listening and transcribe what was captured.
pub fn stop(cx: &mut App) {
    let v = voice(cx);
    let Phase::Listening {
        trigger,
        started: _,
        input,
        recorder,
        session,
        engine,
    } = std::mem::take(&mut v.phase)
    else {
        return;
    };
    drop(input); // mic off now
    let pcm = recorder.take_pcm();
    let epoch = v.epoch;
    let task = cx.spawn(async move |cx| {
        let session = match session {
            Some(t) => t.await,
            None => Err("no engine".into()),
        };
        let result = cx
            .background_spawn(async move { transcribe(pcm, session) })
            .await;
        cx.update(|cx| finished(epoch, trigger, engine, result, cx));
    });
    voice(cx).phase = Phase::Transcribing { _task: Some(task) };
    cx.refresh_windows();
}

fn transcribe(
    pcm: Vec<f32>,
    session: EngineResult<Box<dyn Session>>,
) -> EngineResult<Option<String>> {
    let audio = pcm.len() as f32 / dsp::RATE as f32;
    let Some(range) = dsp::speech_range(&pcm) else {
        log::info!("voice: no speech in {audio:.1} s");
        return Ok(None);
    };
    let started = Instant::now();
    let text = session?.finish(&pcm[range])?;
    log::info!(
        "voice: transcribed {audio:.1} s of audio in {:.0?}",
        started.elapsed()
    );
    Ok(Some(clean(&text)))
}

fn finished(
    epoch: u64,
    trigger: Trigger,
    engine: EngineKind,
    result: EngineResult<Option<String>>,
    cx: &mut App,
) {
    let v = voice(cx);
    if v.epoch != epoch {
        return; // cancelled meanwhile
    }
    v.phase = Phase::Idle;
    if engine == EngineKind::Whisper {
        schedule_unload(cx);
    }
    match result {
        Ok(Some(text)) if !text.is_empty() => {
            push_history(text.clone(), cx);
            close_hud(cx);
            if trigger == Trigger::Dev {
                log::info!("voice: transcript {text:?}");
            } else {
                insert(text, cx);
            }
        }
        Ok(_) => notice("No speech detected", cx),
        Err(e) => {
            log::warn!("voice: {e}");
            voice(cx).last_error = Some(e.clone());
            notice(&e, cx);
        }
    }
    cx.refresh_windows();
}

/// Paste at the cursor, or leave it on the clipboard when we may not post keystrokes.
fn insert(text: String, cx: &mut App) {
    if permissions::check(Permission::Accessibility) != PermissionState::Granted {
        kestrel_platform::input::write_text(&text, false);
        return notice("Copied. Allow Accessibility to paste at the cursor", cx);
    }
    let mode = if voice_settings(cx).restore_clipboard {
        PasteMode::Restore
    } else {
        PasteMode::Keep
    };
    shell::paste_text(text, mode, cx);
}

/// Esc / tap / chord / HUD Esc: discard everything silently.
pub fn cancel(cx: &mut App) {
    let v = voice(cx);
    if matches!(v.phase, Phase::Idle) && v.hud.is_none() {
        return;
    }
    v.epoch += 1;
    v.phase = Phase::Idle; // drops stream, buffer, session
    v.press.reset();
    close_hud(cx);
    cx.refresh_windows();
}

fn push_history(text: String, cx: &mut App) {
    let v = voice(cx);
    v.next_key += 1;
    v.history.push_front(Dictation {
        key: v.next_key,
        text,
        at: SystemTime::now(),
    });
    v.history.truncate(HISTORY);
    v.last_error = None;
}

pub fn with_history<R>(cx: &App, f: impl FnOnce(&VecDeque<Dictation>) -> R) -> R {
    match cx.try_global::<Voice>() {
        Some(v) => f(&v.history),
        None => f(&VecDeque::new()),
    }
}

/// Feed item chosen: paste that transcript again.
pub fn paste_again(key: u64, cx: &mut App) {
    let text = with_history(cx, |h| {
        h.iter().find(|d| d.key == key).map(|d| d.text.clone())
    });
    if let Some(text) = text {
        insert(text, cx);
    }
}

pub fn copy_last(cx: &mut App) {
    if let Some(text) = with_history(cx, |h| h.front().map(|d| d.text.clone())) {
        kestrel_platform::input::write_text(&text, false);
    }
}

// ------------------------------------------------------------------ HUD plumbing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudPhase {
    Idle,
    Listening,
    Transcribing,
}

pub struct HudSnapshot {
    pub phase: HudPhase,
    pub levels: [f32; BARS],
    /// First audio buffer arrived (the mic takes ~0.2–0.4 s to start).
    pub live: bool,
}

pub fn hud_snapshot(cx: &App) -> HudSnapshot {
    let idle = HudSnapshot {
        phase: HudPhase::Idle,
        levels: [0.0; BARS],
        live: false,
    };
    let Some(v) = cx.try_global::<Voice>() else {
        return idle;
    };
    match &v.phase {
        Phase::Idle => idle,
        Phase::Listening {
            started, recorder, ..
        } => {
            let elapsed = started.elapsed();
            let (mut levels, mut live) = recorder.levels();
            if v.demo_levels {
                let t = elapsed.as_secs_f32();
                for (i, l) in levels.iter_mut().enumerate() {
                    *l = 0.5 + 0.45 * (t * 7.0 + i as f32 * 1.3).sin();
                }
                live = true;
            }
            HudSnapshot {
                phase: HudPhase::Listening,
                levels,
                live,
            }
        }
        Phase::Transcribing { .. } => {
            // A slow travelling wave while waiting for the engine.
            let t = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs_f32() % 100.0)
                .unwrap_or_default();
            let mut levels = [0.0; BARS];
            for (i, l) in levels.iter_mut().enumerate() {
                *l = 0.2 + 0.2 * (t * 5.0 - i as f32 * 0.9).sin();
            }
            HudSnapshot {
                phase: HudPhase::Transcribing,
                levels,
                live: false,
            }
        }
    }
}

fn open_hud(notice: Option<SharedString>, cx: &mut App) {
    close_hud(cx);
    if notice.is_none() {
        let grab = shell::grab_hotkey("escape", cancel, cx);
        voice(cx).esc_grab = grab;
    }
    let gen_now = voice(cx).hud_gen;
    let Some(opening) = hud::open(notice, cx) else {
        return;
    };
    cx.spawn(async move |cx| {
        let handle = match opening.await {
            Ok(h) => h,
            Err(e) => return log::warn!("voice: opening HUD: {e:#}"),
        };
        cx.update(|cx| {
            if voice(cx).hud_gen == gen_now {
                voice(cx).hud = Some(handle);
            } else {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        });
    })
    .detach();
}

fn close_hud(cx: &mut App) {
    if let Some(id) = voice(cx).esc_grab.take() {
        shell::release_hotkey(id, cx);
    }
    let v = voice(cx);
    v.hud_gen += 1;
    v.notice_task = None;
    if let Some(handle) = v.hud.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// A short message pill under the menu bar that closes itself.
pub fn notice(text: &str, cx: &mut App) {
    let first_line: String = text
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    open_hud(Some(first_line.into()), cx);
    let gen_now = voice(cx).hud_gen;
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(NOTICE_FOR).await;
        cx.update(|cx| {
            if voice(cx).hud_gen == gen_now && matches!(voice(cx).phase, Phase::Idle) {
                close_hud(cx);
            }
        });
    });
    voice(cx).notice_task = Some(task);
}

fn schedule_unload(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(WHISPER_IDLE).await;
        #[cfg(feature = "whisper")]
        crate::whisper::unload();
        let _ = cx;
    });
    voice(cx).unload_task = Some(task);
}

// ------------------------------------------------------------------ model downloads

pub enum DownloadView {
    None,
    Running { received: u64 },
    Failed(String),
}

pub fn download_view(id: &str, cx: &App) -> DownloadView {
    let Some((_, e)) = cx
        .try_global::<Voice>()
        .and_then(|v| v.downloads.iter().find(|(i, _)| *i == id))
    else {
        return DownloadView::None;
    };
    match (&e.error, e.running) {
        (_, true) => DownloadView::Running {
            received: e.state.received(),
        },
        (Some(err), false) => DownloadView::Failed(err.clone()),
        (None, false) => DownloadView::None,
    }
}

pub fn start_download(spec: &'static ModelSpec, cx: &mut App) {
    let state = Arc::new(Download::default());
    let v = voice(cx);
    v.downloads.retain(|(id, _)| *id != spec.id);
    v.downloads.push((
        spec.id,
        DownloadEntry {
            state: state.clone(),
            running: true,
            error: None,
        },
    ));
    // A plain thread: a multi-minute blocking download must not occupy GPUI's pool.
    let (tx, rx) = async_channel::bounded(1);
    let worker = state.clone();
    std::thread::Builder::new()
        .name("kestrel-model-download".into())
        .spawn(move || {
            let _ = tx.send_blocking(models::download(spec, &worker));
        })
        .ok();
    cx.spawn(async move |cx| {
        let result = rx
            .recv()
            .await
            .unwrap_or(Err("download thread failed".into()));
        cx.update(|cx| {
            let v = voice(cx);
            let cancelled = state.cancel.load(std::sync::atomic::Ordering::Relaxed);
            if let Some((_, e)) = v.downloads.iter_mut().find(|(i, _)| *i == spec.id) {
                e.running = false;
                e.error = result.err().filter(|_| !cancelled);
            }
            v.downloads.retain(|(_, e)| e.running || e.error.is_some());
            cx.refresh_windows();
        });
    })
    .detach();
    ensure_download_ticker(cx);
}

pub fn cancel_download(id: &str, cx: &mut App) {
    if let Some((_, e)) = voice(cx).downloads.iter().find(|(i, _)| *i == id) {
        e.state
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Repaint settings at 4 Hz only while a download runs.
fn ensure_download_ticker(cx: &mut App) {
    if voice(cx).download_ticker.is_some() {
        return;
    }
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let more = cx.update(|cx| {
                cx.refresh_windows();
                let v = voice(cx);
                let running = v.downloads.iter().any(|(_, e)| e.running);
                if !running {
                    v.download_ticker = None;
                }
                running
            });
            if !more {
                break;
            }
        }
    });
    voice(cx).download_ticker = Some(task);
}

// ------------------------------------------------------------------ dev hooks

/// `KESTREL_OPEN=voice-hud[:transcribing]` shows the HUD with synthetic levels;
/// `KESTREL_OPEN=voice-file:/path.wav` runs a 16-bit PCM WAV through the real pipeline
/// (resampler → gate → engine) and logs transcript and latency without pasting.
pub fn dev_hook(cx: &mut App) {
    let Ok(what) = std::env::var("KESTREL_OPEN") else {
        return;
    };
    if let Some(path) = what.strip_prefix("voice-file:") {
        let Some((data, fmt)) = std::fs::read(path).ok().and_then(|b| read_wav(&b)) else {
            return log::warn!("voice-file: cannot read 16-bit PCM WAV {path}");
        };
        start(Trigger::Dev, cx);
        if let Phase::Listening { recorder, .. } = &voice(cx).phase {
            for chunk in data.chunks(1024 * usize::from(fmt.channels)) {
                recorder.push(chunk, fmt);
            }
        }
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            cx.update(stop);
        })
        .detach();
    } else if let Some(rest) = what.strip_prefix("voice-hud") {
        start(Trigger::Dev, cx);
        voice(cx).demo_levels = true;
        if rest == ":transcribing" {
            let v = voice(cx);
            v.phase = Phase::Transcribing { _task: None };
        }
    }
}

/// Minimal RIFF reader for the dev hook: 16-bit PCM only.
fn read_wav(b: &[u8]) -> Option<(Vec<f32>, AudioFormat)> {
    let mut i = 12;
    let mut fmt = None;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = b.get(i + 8..(i + 8 + len).min(b.len()))?;
        if id == b"fmt " && body.len() >= 16 {
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if bits != 16 {
                return None;
            }
            fmt = Some(AudioFormat {
                sample_rate: rate,
                channels,
            });
        } else if id == b"data" {
            let pcm = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
                .collect();
            return Some((pcm, fmt?));
        }
        i += 8 + len + (len & 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_resamples_and_meters() {
        let r = Recorder::default();
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let loud: Vec<f32> = (0..48_000 * 2)
            .map(|i| 0.5 * ((i / 2) as f32 * 0.05).sin())
            .collect();
        for chunk in loud.chunks(960) {
            r.push(chunk, fmt);
        }
        let (levels, live) = r.levels();
        assert!(live);
        assert!(levels.iter().all(|l| *l > 0.5), "{levels:?}");
        let pcm = r.take_pcm();
        assert!((pcm.len() as i64 - 16_000).abs() <= 2);
        assert!(r.take_pcm().is_empty());
    }

    #[test]
    fn reads_wav_from_cloud_encoder() {
        let wav = crate::cloud::wav(&[0.5, -0.5]);
        let (pcm, fmt) = read_wav(&wav).unwrap();
        assert_eq!(fmt.sample_rate, 16_000);
        assert_eq!(fmt.channels, 1);
        assert!((pcm[0] - 0.5).abs() < 1e-3 && (pcm[1] + 0.5).abs() < 1e-3);
    }
}
