//! Dictation state machine: fn/hotkey → capture → engine → paste (ADR-0016, ADR-0021,
//! ADR-0032, ADR-0041, ADR-0042).
//!
//! Idle costs nothing: no stream, no timers; the fn event tap (own thread) only wakes on
//! modifier changes. The mic stream exists only while Listening and is opened and closed
//! off the main thread. Audio lives in RAM and is dropped right after a successful
//! transcription; after a failure the clip is kept for up to `RETRY_FOR` so the user can
//! retry. The last 50 transcripts are kept in memory only.

use crate::dsp::{self, LevelMeter, Resampler};
use crate::engine::{
    EngineConfig, EngineResult, KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE, Session, clean,
};
use crate::hud::{self, BARS};
use crate::models::{self, Download, ModelSpec};
use crate::press::{Press, Release};
use crate::settings::{EngineKind, voice_settings};
use gpui::{AnyWindowHandle, App, AppContext, Global, SharedString, Task};
use kestrel_module_api::shell::{self, PasteMode};
use kestrel_platform::voice::{self as pvoice, AudioFormat, AudioInput, SpeechEngine};
use kestrel_platform::{
    FnKeyEvent, FnKeyMonitor, Permission, PermissionState, PlatformError, permissions,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const HISTORY: usize = 50;
/// Hard stop for any dictation, whatever the trigger (a missed fn-up must not leave the
/// mic open; ADR-0041).
const MAX_LISTEN: Duration = Duration::from_secs(300);
/// Longest clip kept (5 min ≈ 19 MB of f32).
const MAX_SAMPLES: usize = dsp::RATE as usize * 300;
/// Room for the last audio buffer that crosses `MAX_SAMPLES` (callbacks are ~10 ms).
const SLACK: usize = dsp::RATE as usize;
/// While a hold-fn dictation runs, re-check the real fn state this often.
const FN_POLL: Duration = Duration::from_secs(1);
const NOTICE_FOR: Duration = Duration::from_millis(1800);
/// An error notice with a Retry button stays up a little longer.
const RETRY_NOTICE_FOR: Duration = Duration::from_secs(6);
/// A failed clip is kept in RAM this long for Retry (ADR-0042).
const RETRY_FOR: Duration = Duration::from_secs(60);
/// whisper model is dropped this long after its last use.
const WHISPER_IDLE: Duration = Duration::from_secs(60);

// ------------------------------------------------------------------ recorder

/// Shared between the audio thread (push) and the UI (levels) for one dictation.
///
/// Real-time rules (M12): the PCM buffer is reserved for the longest clip up front, so
/// the callback never reallocates (19 MB of untouched virtual memory costs nothing); the
/// callback only `try_lock`s and skips a buffer rather than wait; levels are atomics the
/// HUD reads without locking.
pub struct Recorder {
    inner: Mutex<RecInner>,
    levels: [AtomicU32; BARS],
    got_audio: AtomicBool,
}

struct RecInner {
    rate: u32,
    resampler: Option<Resampler>,
    mono: Vec<f32>,
    pcm: Vec<f32>,
    meter: LevelMeter,
    /// Set once the PCM was taken: late callbacks are ignored (and never allocate).
    closed: bool,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RecInner {
                rate: 0,
                resampler: None,
                mono: Vec::with_capacity(16 * 1024),
                pcm: Vec::with_capacity(MAX_SAMPLES + SLACK),
                meter: LevelMeter::default(),
                closed: false,
            }),
            levels: Default::default(),
            got_audio: AtomicBool::new(false),
        }
    }

    /// Audio-thread entry: downmix, resample to 16 kHz, update the level bars.
    pub fn push(&self, data: &[f32], fmt: AudioFormat) {
        self.got_audio.store(true, Ordering::Relaxed);
        // Never block the audio thread: the only other locker is `take_pcm`.
        let Ok(mut g) = self.inner.try_lock() else {
            return;
        };
        let RecInner {
            rate,
            resampler,
            mono,
            pcm,
            meter,
            closed,
        } = &mut *g;
        if *closed || pcm.len() >= MAX_SAMPLES {
            return;
        }
        if resampler.is_none() || *rate != fmt.sample_rate {
            *rate = fmt.sample_rate;
            *resampler = Some(Resampler::new(fmt.sample_rate));
        }
        mono.clear();
        dsp::downmix(data, fmt.channels, mono);
        let start = pcm.len();
        if let Some(r) = resampler.as_mut() {
            // Feed only what still fits, so `pcm` never grows past its reservation.
            let room_in = ((MAX_SAMPLES + SLACK - start) as f64 * f64::from(fmt.sample_rate)
                / f64::from(dsp::RATE)) as usize;
            r.process(&mono[..mono.len().min(room_in)], pcm);
        }
        pcm.truncate(MAX_SAMPLES + SLACK);
        let levels = &self.levels;
        meter.push(&pcm[start..], |l| {
            for i in 0..BARS - 1 {
                levels[i].store(levels[i + 1].load(Ordering::Relaxed), Ordering::Relaxed);
            }
            levels[BARS - 1].store(l.to_bits(), Ordering::Relaxed);
        });
    }

    fn take_pcm(&self) -> Vec<f32> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        let mut pcm = std::mem::take(&mut g.pcm);
        pcm.truncate(MAX_SAMPLES);
        pcm
    }

    fn levels(&self) -> ([f32; BARS], bool) {
        (
            std::array::from_fn(|i| f32::from_bits(self.levels[i].load(Ordering::Relaxed))),
            self.got_audio.load(Ordering::Relaxed),
        )
    }
}

// ------------------------------------------------------------------ watchdog

#[derive(Debug, PartialEq, Eq)]
enum Watch {
    Continue,
    /// fn is no longer held although the tap never reported the release.
    Released,
    /// `MAX_LISTEN` reached.
    TimeUp,
}

/// Decides when a dictation must end without an event (ADR-0041). The fn state is trusted
/// as "released" only after it has been seen held once, so a keyboard whose fn bit never
/// shows in the session flags cannot cut every dictation short.
#[derive(Default)]
struct Watchdog {
    seen_held: bool,
}

impl Watchdog {
    fn tick(&mut self, trigger: Trigger, elapsed: Duration, fn_held: bool) -> Watch {
        if elapsed >= MAX_LISTEN {
            return Watch::TimeUp;
        }
        if trigger != Trigger::Fn {
            return Watch::Continue;
        }
        if fn_held {
            self.seen_held = true;
            Watch::Continue
        } else if self.seen_held {
            Watch::Released
        } else {
            Watch::Continue
        }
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
type Transcript = (Vec<f32>, EngineResult<Option<String>>);

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Listening {
        trigger: Trigger,
        started: Instant,
        /// `None` until the mic finished opening on a background thread.
        input: Option<AudioInput>,
        recorder: Arc<Recorder>,
        session: Option<SessionTask>,
        config: EngineConfig,
    },
    Transcribing {
        _task: Option<Task<()>>,
    },
}

/// The clip of the last failed transcription, kept for Retry (ADR-0042).
struct RetryClip {
    pcm: Vec<f32>,
    trigger: Trigger,
    _expiry: Task<()>,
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
    /// Starts the fn monitor once cached permission states arrive (launch has no window
    /// to re-render; review 2026-12-19).
    perm_watch: Option<gpui::Subscription>,
    phase: Phase,
    press: Press,
    epoch: u64,
    monitor: Option<FnKeyMonitor>,
    /// `FnKeyMonitor::start` is running on a background thread.
    tap_starting: bool,
    /// The last start failed with these cached (Input Monitoring, Accessibility) grants:
    /// no retry until they change or the user toggles a setting.
    tap_failed: Option<(bool, bool)>,
    /// Starts the tap, then forwards its events.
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
    retry: Option<RetryClip>,
    /// Cached OS answers for the settings pane (H6): filled off the main thread.
    speech: Option<SpeechEngine>,
    /// Model files on disk, by catalogue id; refreshed off the main thread when the pane
    /// opens and after downloads or deletes, so rendering never stats (ADR-0050).
    disk: Vec<(&'static str, ModelDisk)>,
    disk_refresh: Option<Task<()>>,
    has_key: Option<KeyState>,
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
    let sub = kestrel_module_api::permissions::on_permissions_changed(cx, on_permissions);
    voice(cx).perm_watch = Some(sub);
    ensure_fn_monitor(cx);
    refresh_speech(cx);
    refresh_disk(cx);
}

pub fn suspend(cx: &mut App) {
    cancel(cx);
    let v = voice(cx);
    v.active = false;
    v.perm_watch = None;
    v.monitor = None;
    v.fn_task = None;
    v.tap_starting = false;
    v.unload_task = None;
    v.retry = None;
    #[cfg(feature = "whisper")]
    crate::whisper::unload();
}

/// Run the fn event tap iff the module is on, "hold fn" is enabled and Input Monitoring
/// or Accessibility is granted. Called on activation, settings toggles and whenever a
/// permission refresh lands; never from `render` (perf review 2026-12-19, ADR-0050).
pub fn ensure_fn_monitor(cx: &mut App) {
    let want = cx.try_global::<Voice>().is_some_and(|v| v.active) && voice_settings(cx).hold_fn;
    // Cached states: a live TCC check costs ~10 ms of IPC on the main thread.
    let grants = tap_grants(cx);
    let v = voice(cx);
    if !want {
        v.monitor = None;
        v.fn_task = None;
        v.tap_starting = false;
        return;
    }
    // A running tap whose grant was revoked, or an active fallback now that listen-only
    // access exists, is stopped and started again with what is granted now (ADR-0058).
    if let Some(m) = &v.monitor {
        if monitor_fits(m.listen_only(), grants) {
            return;
        }
        log::info!("voice: fn monitor grants changed; restarting it");
        v.monitor = None;
        v.fn_task = None;
    }
    // A tap that failed stays failed until a permission change or a settings toggle
    // clears the latch, so a refused tap is not retried in a loop.
    if v.monitor.is_some() || v.tap_starting || v.tap_failed.is_some() {
        return;
    }
    v.tap_starting = true;
    if grants == (false, false) {
        voice(cx).tap_starting = false;
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    // The tap thread's permission checks and handshake block for one or two TCC
    // round-trips: wait for them off the main thread.
    let start = cx.background_spawn(async move { FnKeyMonitor::start(tx) });
    let task = cx.spawn(async move |cx| {
        let result = start.await;
        let ok = cx.update(|cx| {
            voice(cx).tap_starting = false;
            // Suspended or "hold fn" turned off meanwhile: dropping `result` stops the tap.
            let hold_fn = voice_settings(cx).hold_fn;
            let v = voice(cx);
            let still_wanted = v.active && v.monitor.is_none() && hold_fn;
            match result {
                Ok(m) if still_wanted => {
                    log::info!(
                        "voice: hold-fn monitor running ({})",
                        if m.listen_only() {
                            "listen-only"
                        } else {
                            "active fallback"
                        }
                    );
                    voice(cx).monitor = Some(m);
                    true
                }
                Ok(_) => false,
                Err(e) => {
                    log::warn!("voice: {e}");
                    voice(cx).tap_failed = Some(grants);
                    false
                }
            }
        });
        if ok {
            while let Ok(event) = rx.recv().await {
                cx.update(|cx| on_fn(event, cx));
            }
            // The channel closed while this task is still the current one: the tap shut
            // itself down (permission revoked). Drop the dead monitor and wait for a
            // permission change before starting another (ADR-0058).
            cx.update(|cx| {
                let grants = tap_grants(cx);
                let v = voice(cx);
                if v.monitor.take().is_some() {
                    log::warn!("voice: hold-fn monitor stopped (permission revoked?)");
                    v.tap_failed = Some(grants);
                }
            });
        }
    });
    voice(cx).fn_task = Some(task);
}

/// Whether a running tap still matches the (Input Monitoring, Accessibility) grants: a
/// listen-only tap needs Input Monitoring; the active fallback needs Accessibility and is
/// replaced by a listen-only tap as soon as Input Monitoring is granted.
fn monitor_fits(listen_only: bool, (input_monitoring, accessibility): (bool, bool)) -> bool {
    if listen_only {
        input_monitoring
    } else {
        accessibility && !input_monitoring
    }
}

/// Cached (Input Monitoring, Accessibility) grants: either one lets the tap run.
fn tap_grants(cx: &App) -> (bool, bool) {
    use kestrel_module_api::permissions::granted;
    (
        granted(Permission::InputMonitoring, cx),
        granted(Permission::Accessibility, cx),
    )
}

/// A permission refresh landed: retry a failed tap only if the grants changed.
fn on_permissions(cx: &mut App) {
    let grants = tap_grants(cx);
    let v = voice(cx);
    if v.tap_failed.is_some_and(|g| g != grants) {
        v.tap_failed = None;
    }
    ensure_fn_monitor(cx);
}

/// The user toggled a voice setting: forget a failed tap start and try again.
pub fn retry_fn_monitor(cx: &mut App) {
    voice(cx).tap_failed = None;
    ensure_fn_monitor(cx);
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

// ------------------------------------------------------------------ cached OS state (H6)

/// Which Apple recognizer exists; `None` until the background check finished.
pub fn speech_engine(cx: &App) -> Option<SpeechEngine> {
    cx.try_global::<Voice>().and_then(|v| v.speech)
}

/// Query the speech engine off the main thread (it builds an SFSpeechRecognizer).
pub fn refresh_speech(cx: &mut App) {
    if voice(cx).speech.is_some() {
        return;
    }
    cx.spawn(async move |cx| {
        let engine = cx.background_spawn(async { pvoice::speech_engine() }).await;
        cx.update(|cx| {
            voice(cx).speech = Some(engine);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// The Keychain's cloud API key as seen from the configured base URL (ADR-0059).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Missing,
    /// A key bound to the configured provider's origin.
    Ready,
    /// A key saved for another origin (or unbound, from an older build).
    OtherProvider,
}

/// State of the cloud API key; `None` until checked.
pub fn has_key(cx: &App) -> Option<KeyState> {
    cx.try_global::<Voice>().and_then(|v| v.has_key)
}

/// Re-read the Keychain off the main thread (it may block on a system prompt). Call again
/// after the base URL changes.
pub fn refresh_key(cx: &mut App) {
    let origin = crate::cloud::origin(&voice_settings(cx).cloud_base_url).ok();
    cx.spawn(async move |cx| {
        let has = cx
            .background_spawn(async move {
                use crate::cloud::StoredKey;
                let stored = pvoice::secret_get(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT);
                match crate::cloud::stored_key(stored.as_deref(), origin.as_deref().unwrap_or("")) {
                    StoredKey::Missing => KeyState::Missing,
                    StoredKey::Ready(_) if origin.is_some() => KeyState::Ready,
                    _ => KeyState::OtherProvider,
                }
            })
            .await;
        cx.update(|cx| {
            voice(cx).has_key = Some(has);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// What is on disk for one model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModelDisk {
    pub installed: bool,
    /// Bytes of an interrupted download.
    pub partial: u64,
}

/// Cached disk state of model `id` (all-false until the first refresh lands).
pub fn model_disk(id: &str, cx: &App) -> ModelDisk {
    cx.try_global::<Voice>()
        .and_then(|v| v.disk.iter().find(|(i, _)| *i == id).map(|(_, d)| *d))
        .unwrap_or_default()
}

/// Re-stat the model files and re-read the Globe key state on a background thread.
pub fn refresh_disk(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        let disk = cx
            .background_spawn(async {
                crate::globe::refresh();
                models::CATALOG
                    .iter()
                    .map(|spec| {
                        let d = ModelDisk {
                            installed: models::installed(spec),
                            partial: models::partial_bytes(spec),
                        };
                        (spec.id, d)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        cx.update(|cx| {
            let v = voice(cx);
            v.disk = disk;
            v.disk_refresh = None;
            cx.refresh_windows();
        });
    });
    voice(cx).disk_refresh = Some(task);
}

/// Delete a model (and its `.part`) off the main thread, then refresh the pane.
pub fn delete_model(spec: &'static ModelSpec, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_spawn(async move { models::delete(spec) })
            .await;
        cx.update(refresh_disk);
    })
    .detach();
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

/// A failed clip is waiting for Retry.
pub fn can_retry(cx: &App) -> bool {
    cx.try_global::<Voice>()
        .is_some_and(|v| v.retry.is_some() && matches!(v.phase, Phase::Idle))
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

    let recorder = Arc::new(Recorder::new());
    let config = EngineConfig::from_settings(&voice_settings(cx));
    let begin = config.clone();
    let session = cx.background_spawn(async move { begin.transcriber().begin() });

    let v = voice(cx);
    v.epoch += 1;
    let epoch = v.epoch;
    v.notice_task = None;
    v.unload_task = None;
    v.retry = None; // a new dictation replaces the kept clip
    v.demo_levels = false;
    v.phase = Phase::Listening {
        trigger,
        started: Instant::now(),
        input: None,
        recorder: recorder.clone(),
        session: Some(session),
        config,
    };
    if trigger != Trigger::Dev {
        open_mic(epoch, recorder, cx);
        spawn_watchdog(epoch, trigger, cx);
    }
    open_hud(None, false, cx);
    cx.refresh_windows();
}

/// Open the mic on a background thread (device open takes ~0.2 s, longer for
/// Bluetooth) and install it if this dictation is still listening (C2).
fn open_mic(epoch: u64, recorder: Arc<Recorder>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let opened = cx
            .background_spawn(async move {
                AudioInput::start(Box::new(move |data, fmt| recorder.push(data, fmt)))
            })
            .await;
        cx.update(|cx| mic_ready(epoch, opened, cx));
    })
    .detach();
}

fn mic_ready(epoch: u64, opened: Result<(AudioInput, AudioFormat), PlatformError>, cx: &mut App) {
    let v = voice(cx);
    let current = v.epoch == epoch;
    match opened {
        Ok((input, fmt)) => {
            if current && let Phase::Listening { input: slot, .. } = &mut v.phase {
                log::info!("voice: mic {} Hz × {}", fmt.sample_rate, fmt.channels);
                *slot = Some(input);
            } else {
                // Stopped or cancelled before the mic was ready.
                release_mic(input, cx);
            }
        }
        Err(e) if current && matches!(v.phase, Phase::Listening { .. }) => {
            v.epoch += 1;
            v.phase = Phase::Idle;
            v.press.reset();
            close_hud(cx);
            notice(&e.to_string(), cx);
            cx.refresh_windows();
        }
        Err(e) => log::info!("voice: mic failed after the dictation ended: {e}"),
    }
}

/// Stop the stream off the main thread (CoreAudio teardown can take a while).
fn release_mic(input: AudioInput, cx: &mut App) {
    cx.background_spawn(async move { drop(input) }).detach();
}

/// Ends a dictation whose end event never came (ADR-0041): fn released while the tap
/// was blind, or a 5-minute hard stop for every trigger.
fn spawn_watchdog(epoch: u64, trigger: Trigger, cx: &mut App) {
    let tick = if trigger == Trigger::Fn {
        FN_POLL
    } else {
        MAX_LISTEN
    };
    cx.spawn(async move |cx| {
        let mut dog = Watchdog::default();
        loop {
            cx.background_executor().timer(tick).await;
            let verdict = cx.update(|cx| {
                let v = voice(cx);
                let Phase::Listening { started, .. } = &v.phase else {
                    return None;
                };
                if v.epoch != epoch {
                    return None;
                }
                let elapsed = started.elapsed();
                let held = trigger == Trigger::Fn && kestrel_platform::fn_key_held();
                Some(dog.tick(trigger, elapsed, held))
            });
            match verdict {
                None => break,
                Some(Watch::Continue) => {}
                Some(Watch::Released) => {
                    log::info!("voice: fn released without an event; stopping");
                    cx.update(|cx| on_fn(FnKeyEvent::Up, cx));
                    break;
                }
                Some(Watch::TimeUp) => {
                    log::info!(
                        "voice: dictation reached {} s; stopping",
                        MAX_LISTEN.as_secs()
                    );
                    cx.update(stop);
                    break;
                }
            }
        }
    })
    .detach();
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
        config,
    } = std::mem::take(&mut v.phase)
    else {
        return;
    };
    let pcm = recorder.take_pcm();
    let epoch = v.epoch;
    if let Some(input) = input {
        release_mic(input, cx); // mic off now
    }
    let task = cx.spawn(async move |cx| {
        let session = match session {
            Some(t) => t.await,
            None => Err("no engine".into()),
        };
        let (pcm, result) = cx
            .background_spawn(async move { transcribe(pcm, session) })
            .await;
        cx.update(|cx| finished(epoch, trigger, config, pcm, result, cx));
    });
    voice(cx).phase = Phase::Transcribing { _task: Some(task) };
    cx.refresh_windows();
}

/// Transcribe the clip with a fresh engine session; on failure the clip comes back for
/// Retry.
fn transcribe(pcm: Vec<f32>, session: EngineResult<Box<dyn Session>>) -> Transcript {
    let audio = pcm.len() as f32 / dsp::RATE as f32;
    let Some(range) = dsp::speech_range(&pcm) else {
        log::info!("voice: no speech in {audio:.1} s");
        return (pcm, Ok(None));
    };
    let started = Instant::now();
    let result = session.and_then(|s| s.finish(&pcm[range]));
    if result.is_ok() {
        log::info!(
            "voice: transcribed {audio:.1} s of audio in {:.0?}",
            started.elapsed()
        );
    }
    (pcm, result.map(|t| Some(clean(&t))))
}

/// Run the last failed clip through a new session of the engine configured *now*: after
/// the user switched provider, engine or key, Retry never reuses the failed attempt's
/// endpoint, and the cloud key is checked against the current origin (ADR-0059).
pub fn retry(cx: &mut App) {
    if !matches!(voice(cx).phase, Phase::Idle) {
        return;
    }
    let Some(RetryClip { pcm, trigger, .. }) = voice(cx).retry.take() else {
        return;
    };
    let config = EngineConfig::from_settings(&voice_settings(cx));
    let v = voice(cx);
    v.epoch += 1;
    let epoch = v.epoch;
    v.unload_task = None;
    let begin = config.clone();
    let task = cx.spawn(async move |cx| {
        let (pcm, result) = cx
            .background_spawn(async move { transcribe(pcm, begin.transcriber().begin()) })
            .await;
        cx.update(|cx| finished(epoch, trigger, config, pcm, result, cx));
    });
    voice(cx).phase = Phase::Transcribing { _task: Some(task) };
    open_hud(None, false, cx);
    cx.refresh_windows();
}

fn finished(
    epoch: u64,
    trigger: Trigger,
    config: EngineConfig,
    pcm: Vec<f32>,
    result: EngineResult<Option<String>>,
    cx: &mut App,
) {
    let v = voice(cx);
    if v.epoch != epoch {
        return; // cancelled meanwhile
    }
    v.phase = Phase::Idle;
    if config.kind == EngineKind::Whisper {
        schedule_unload(cx);
    }
    match result {
        Ok(Some(text)) if !text.is_empty() => {
            drop(pcm);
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
            keep_for_retry(pcm, trigger, cx);
            notice_with(&e, true, cx);
        }
    }
    cx.refresh_windows();
}

fn keep_for_retry(pcm: Vec<f32>, trigger: Trigger, cx: &mut App) {
    let expiry = cx.spawn(async move |cx| {
        cx.background_executor().timer(RETRY_FOR).await;
        cx.update(|cx| {
            voice(cx).retry = None;
            cx.refresh_windows();
        });
    });
    voice(cx).retry = Some(RetryClip {
        pcm,
        trigger,
        _expiry: expiry,
    });
}

/// Paste at the cursor, or leave it on the clipboard when we may not post keystrokes.
fn insert(text: String, cx: &mut App) {
    if permissions::check(Permission::Accessibility) != PermissionState::Granted {
        // Marked like the paste path: an automatic copy of a transcript must not become
        // durable clipboard history (ours or another manager's). Copy Last stays a plain
        // copy: the user asked for it explicitly.
        kestrel_platform::input::write_text(&text, true);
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
    let old = std::mem::take(&mut v.phase); // drops buffer and session
    v.press.reset();
    if let Phase::Listening {
        input: Some(input), ..
    } = old
    {
        release_mic(input, cx);
    }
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

#[derive(Clone, Copy, Debug, PartialEq)]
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
                // Stepped at the meter's 20 Hz, like real levels.
                let t = meter_steps(elapsed.as_secs_f32());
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
            // A slow travelling wave while waiting for the engine, stepped at 20 Hz so
            // the HUD redraws no faster than while listening. Wrap before converting:
            // epoch seconds as f32 have a 128 s resolution, which froze the wave.
            let t = meter_steps(
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| (d.as_millis() % 100_000) as f32 / 1000.0)
                    .unwrap_or_default(),
            );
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

/// `t` seconds rounded down to the level meter's period (`LevelMeter::WINDOW`).
fn meter_steps(t: f32) -> f32 {
    let period = dsp::LevelMeter::WINDOW as f32 / dsp::RATE as f32;
    (t / period).floor() * period
}

/// `retry` adds a clickable Retry button to a notice.
fn open_hud(notice: Option<SharedString>, retry: bool, cx: &mut App) {
    close_hud(cx);
    if notice.is_none() {
        let grab = shell::grab_hotkey("escape", cancel, cx);
        voice(cx).esc_grab = grab;
    }
    let gen_now = voice(cx).hud_gen;
    let Some(opening) = hud::open(notice, retry, cx) else {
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
    notice_with(text, false, cx);
}

/// A notice, optionally with a Retry button for the clip kept after a failure.
fn notice_with(text: &str, retry: bool, cx: &mut App) {
    let first_line: String = text
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    open_hud(Some(first_line.into()), retry, cx);
    let gen_now = voice(cx).hud_gen;
    let task = cx.spawn(async move |cx| {
        let shown = if retry { RETRY_NOTICE_FOR } else { NOTICE_FOR };
        cx.background_executor().timer(shown).await;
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
    let v = voice(cx);
    // A cancelled download keeps `running` until its thread exits; starting another one
    // meanwhile would append to the same `.part` from two threads (L7).
    if v.downloads
        .iter()
        .any(|(id, e)| *id == spec.id && e.running)
    {
        return;
    }
    let state = Arc::new(Download::default());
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
            refresh_disk(cx);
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

/// `KESTREL_OPEN=voice-hud[:transcribing|:quiet]` shows the HUD with synthetic (or flat)
/// levels;
/// `KESTREL_OPEN=voice-file:/path.wav` runs a 16-bit PCM WAV through the real pipeline
/// (resampler → gate → engine) and logs transcript and latency without pasting.
#[cfg(any(debug_assertions, test, feature = "dev-hooks"))]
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
        // `:quiet` keeps the bars flat, like silence (HUD idle-cost measurements).
        voice(cx).demo_levels = rest != ":quiet";
        if rest == ":transcribing" {
            voice(cx).phase = Phase::Transcribing { _task: None };
        }
    }
}

/// Minimal RIFF reader for the dev hook: 16-bit PCM only.
#[cfg(any(debug_assertions, test, feature = "dev-hooks"))]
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
    fn running_tap_is_replaced_when_its_grant_changes() {
        // Listen-only tap: fine while Input Monitoring holds, whatever Accessibility does.
        assert!(monitor_fits(true, (true, false)));
        assert!(monitor_fits(true, (true, true)));
        assert!(
            !monitor_fits(true, (false, true)),
            "Input Monitoring revoked"
        );
        // Active fallback: needs Accessibility; upgraded once Input Monitoring arrives.
        assert!(monitor_fits(false, (false, true)));
        assert!(
            !monitor_fits(false, (false, false)),
            "Accessibility revoked"
        );
        assert!(
            !monitor_fits(false, (true, true)),
            "listen-only now possible"
        );
    }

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
    fn recorder_never_grows_past_its_reservation() {
        let r = Recorder::new();
        let cap = r.inner.lock().unwrap().pcm.capacity();
        assert!(cap >= MAX_SAMPLES + SLACK);
        // Pretend 5 minutes were already captured, minus a few samples.
        r.inner.lock().unwrap().pcm.resize(MAX_SAMPLES - 10, 0.0);
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let buf = vec![0.25f32; 4800]; // 100 ms
        for _ in 0..20 {
            r.push(&buf, fmt);
        }
        {
            let g = r.inner.lock().unwrap();
            assert_eq!(g.pcm.capacity(), cap, "no reallocation on the audio thread");
            assert!(g.pcm.len() >= MAX_SAMPLES && g.pcm.len() <= MAX_SAMPLES + SLACK);
        }
        assert_eq!(r.take_pcm().len(), MAX_SAMPLES);
        // Late callbacks after the take are ignored and allocate nothing.
        r.push(&buf, fmt);
        let g = r.inner.lock().unwrap();
        assert_eq!((g.pcm.len(), g.pcm.capacity()), (0, 0));
    }

    #[test]
    fn recorder_skips_a_buffer_instead_of_blocking() {
        let r = Recorder::new();
        let fmt = AudioFormat {
            sample_rate: 16_000,
            channels: 1,
        };
        let held = r.inner.lock().unwrap();
        r.push(&[0.5; 160], fmt); // returns at once
        drop(held);
        assert!(r.levels().1, "the stream still counts as live");
        assert!(r.take_pcm().is_empty());
    }

    #[test]
    fn watchdog_releases_a_missed_fn_up() {
        let mut d = Watchdog::default();
        let s = Duration::from_secs;
        assert_eq!(d.tick(Trigger::Fn, s(1), true), Watch::Continue);
        assert_eq!(d.tick(Trigger::Fn, s(2), true), Watch::Continue);
        assert_eq!(d.tick(Trigger::Fn, s(3), false), Watch::Released);
    }

    #[test]
    fn watchdog_needs_to_see_fn_held_once() {
        // If the session flags never show fn, the poll must not end every dictation.
        let mut d = Watchdog::default();
        for i in 1..10 {
            assert_eq!(
                d.tick(Trigger::Fn, Duration::from_secs(i), false),
                Watch::Continue
            );
        }
    }

    #[test]
    fn watchdog_hard_stops_every_trigger() {
        for trigger in [Trigger::Fn, Trigger::Toggle] {
            let mut d = Watchdog::default();
            assert_eq!(
                d.tick(trigger, MAX_LISTEN - Duration::from_secs(1), true),
                Watch::Continue
            );
            assert_eq!(d.tick(trigger, MAX_LISTEN, true), Watch::TimeUp);
        }
        // Toggle ignores the fn state entirely.
        let mut d = Watchdog::default();
        d.tick(Trigger::Toggle, Duration::from_secs(1), true);
        assert_eq!(
            d.tick(Trigger::Toggle, Duration::from_secs(2), false),
            Watch::Continue
        );
    }

    #[test]
    fn failed_transcription_returns_the_clip() {
        // 1 s of a loud tone so the speech gate keeps it.
        let pcm: Vec<f32> = (0..16_000).map(|i| 0.5 * (i as f32 * 0.1).sin()).collect();
        let (back, result) = transcribe(pcm.clone(), Err("network down".into()));
        assert_eq!(result, Err("network down".to_owned()));
        assert_eq!(back, pcm, "kept for Retry");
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
