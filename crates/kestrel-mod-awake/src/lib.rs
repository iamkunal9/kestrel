//! Keep Awake (Amphetamine replacement): IOKit power assertions with timed, custom,
//! "until", app-triggered and download-triggered sessions (ADR-0017, ADR-0038).
//!
//! Zero cost while off: no timers, no observers. A session holds its own end timer and,
//! if enabled, an event-driven battery watch. The app trigger installs NSWorkspace
//! observers only while armed (plus a 10 s process scan only when CLI names are listed);
//! a download session stats its file every 5 s only while it runs.

mod dim;
mod lid;
mod triggers;
mod view;

pub use triggers::{AppSet, BatteryGuard, Download, DownloadWatch, Transition, is_cli, path_size};

use gpui::{AnyElement, App, AppContext, Global, Priority, Task, Window};
use kestrel_module_api::{Command, Module, settings, update_settings};
use kestrel_platform::{
    AppEvent, AppWatch, AwakeAssertion, AwakeMode, BatteryReading, DisplaySleep, PowerSourceWatch,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

pub const ID: &str = "awake";
const CLI_SCAN: Duration = Duration::from_secs(10);
const DOWNLOAD_POLL: Duration = Duration::from_secs(5);
const DOWNLOAD_STALL: Duration = Duration::from_secs(30);

/// Session length chosen by the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Minutes(u32),
    /// Until a local wall-clock time (today, or tomorrow if already past).
    Until {
        hour: u8,
        minute: u8,
    },
    Indefinite,
}

/// Seconds from `now` (local seconds since midnight) until `hour:minute`, 1 s – 24 h.
pub fn seconds_until(now_of_day: u32, hour: u8, minute: u8) -> u32 {
    let target = u32::from(hour) * 3600 + u32::from(minute) * 60;
    let day = 24 * 3600;
    match (target + day - now_of_day % day) % day {
        0 => day,
        s => s,
    }
}

/// Time from `now` until the next local `hour:minute`, using `local` (wall-clock hour
/// and minute of an instant) so a daylight-saving change in between is accounted for:
/// the plain 24 h estimate is corrected by the change in UTC offset it crosses. A time
/// skipped by the change (02:30 on a spring-forward night) resolves to just after it.
pub fn until_local(
    now: SystemTime,
    hour: u8,
    minute: u8,
    local: impl Fn(SystemTime) -> (u32, u32),
) -> Duration {
    let of_day = |t: SystemTime| {
        let (h, m) = local(t);
        let secs = t
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() % 60) as u32;
        h * 3600 + m * 60 + secs
    };
    let estimate = Duration::from_secs(u64::from(seconds_until(of_day(now), hour, minute)));
    let Some(at) = now.checked_add(estimate) else {
        return estimate;
    };
    // Wall-clock error at the estimate, wrapped to ±12 h (an offset change is < 12 h).
    let target = i64::from(hour) * 3600 + i64::from(minute) * 60;
    let mut delta = target - i64::from(of_day(at));
    if delta > 12 * 3600 {
        delta -= 24 * 3600;
    } else if delta < -12 * 3600 {
        delta += 24 * 3600;
    }
    let secs = estimate.as_secs() as i64 + delta;
    if delta == 0 || secs <= 0 {
        return estimate;
    }
    Duration::from_secs(secs as u64)
}

impl Preset {
    pub const QUICK: [Preset; 3] = [Preset::Minutes(15), Preset::Minutes(60), Preset::Indefinite];
    /// Choices offered under "Custom" (plus an "until" time).
    pub const CUSTOM: [Preset; 4] = [
        Preset::Minutes(30),
        Preset::Minutes(120),
        Preset::Minutes(240),
        Preset::Minutes(480),
    ];

    /// Length of a session started now (`None` = indefinite).
    pub fn duration(self) -> Option<Duration> {
        match self {
            Preset::Minutes(m) => Some(Duration::from_secs(u64::from(m) * 60)),
            Preset::Until { hour, minute } => Some(until_local(
                SystemTime::now(),
                hour,
                minute,
                kestrel_platform::local_hour_minute,
            )),
            Preset::Indefinite => None,
        }
    }

    pub fn short_label(self) -> String {
        match self {
            Preset::Minutes(m) => {
                kestrel_core::format::short_duration(Duration::from_secs(u64::from(m) * 60))
            }
            Preset::Until { hour, minute } => {
                kestrel_core::format::clock_12h(u32::from(hour), u32::from(minute))
            }
            Preset::Indefinite => "∞".into(),
        }
    }

    pub fn long_label(self) -> String {
        match self {
            Preset::Minutes(60) => "1 hour".into(),
            Preset::Minutes(m) if m % 60 == 0 => format!("{} hours", m / 60),
            Preset::Minutes(m) if m > 60 => format!("{}h {}m", m / 60, m % 60),
            Preset::Minutes(m) => format!("{m} min"),
            Preset::Until { .. } => format!("Until {}", self.short_label()),
            Preset::Indefinite => "Indefinite".into(),
        }
    }

    /// Canonical text form stored in settings.json (`"2h"`, `"1h30m"`, `"until 18:00"`).
    pub fn spec(self) -> String {
        match self {
            Preset::Minutes(m) => match (m / 60, m % 60) {
                (0, m) => format!("{m}m"),
                (h, 0) => format!("{h}h"),
                (h, m) => format!("{h}h{m}m"),
            },
            Preset::Until { hour, minute } => format!("until {hour:02}:{minute:02}"),
            Preset::Indefinite => "indefinite".into(),
        }
    }

    /// Parse a human duration: `30m`, `2h`, `1h30m`, `1.5h`, `90` (minutes), `2 hours`,
    /// `until 18:00`, `5:30pm`, `5pm`, `indefinite`/`∞`. Durations are 1 min – 7 days.
    pub fn parse(text: &str) -> Option<Preset> {
        let t = text.trim().to_ascii_lowercase();
        if matches!(
            t.as_str(),
            "∞" | "inf" | "indefinite" | "indefinitely" | "forever"
        ) {
            return Some(Preset::Indefinite);
        }
        let (until, rest) = match t.strip_prefix("until") {
            Some(r) => (true, r.trim()),
            None => (false, t.as_str()),
        };
        let clockish = rest.contains(':') || rest.ends_with("am") || rest.ends_with("pm");
        if until || clockish {
            return parse_clock(rest).map(|(hour, minute)| Preset::Until { hour, minute });
        }
        parse_minutes(rest).map(Preset::Minutes)
    }
}

fn parse_clock(s: &str) -> Option<(u8, u8)> {
    let s = s.replace(' ', "");
    let (body, pm) = match (s.strip_suffix("pm"), s.strip_suffix("am")) {
        (Some(b), _) => (b, Some(true)),
        (_, Some(b)) => (b, Some(false)),
        _ => (s.as_str(), None),
    };
    let (h, m) = body.split_once(':').unwrap_or((body, "0"));
    let (mut h, m): (u8, u8) = (h.parse().ok()?, m.parse().ok()?);
    if m > 59 {
        return None;
    }
    match pm {
        Some(pm) if (1..=12).contains(&h) => h = h % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None if h > 23 => return None,
        None => {}
    }
    Some((h, m))
}

fn parse_minutes(s: &str) -> Option<u32> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return None;
    }
    let mut total = 0f64;
    let mut rest = s.as_str();
    while !rest.is_empty() {
        let n_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let n: f64 = rest[..n_end].parse().ok()?;
        rest = &rest[n_end..];
        let u_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let factor = match &rest[..u_end] {
            "" | "m" | "min" | "mins" | "minute" | "minutes" => 1.0,
            "h" | "hr" | "hrs" | "hour" | "hours" => 60.0,
            _ => return None,
        };
        rest = &rest[u_end..];
        total += n * factor;
    }
    let mins = total.round();
    (1.0..=7.0 * 24.0 * 60.0)
        .contains(&mins)
        .then_some(mins as u32)
}

/// The screen and keyboard light while a session runs and nobody is at the Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenAway {
    /// Very dark but awake and unlocked, so apps driven by agents keep working.
    Dim,
    /// Display off after the Mac's own delay; may lock the Mac.
    Off,
    /// Leave the screen alone.
    On,
}

impl WhenAway {
    pub const ALL: [WhenAway; 3] = [WhenAway::Dim, WhenAway::Off, WhenAway::On];

    pub fn label(self) -> &'static str {
        match self {
            WhenAway::Dim => "Dim",
            WhenAway::Off => "Off",
            WhenAway::On => "On",
        }
    }
}

/// Persisted under `modules.awake` in settings.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AwakeSettings {
    pub default_preset: Preset,
    /// What the screen does while nobody is at the Mac (ADR-0078). `None` until chosen;
    /// read it with [`AwakeSettings::when_away`].
    pub when_away: Option<WhenAway>,
    /// Up to 0.1.4: the only choice was "off when idle" or "on". Still written, so an
    /// older Kestrel reads something close.
    pub allow_display_sleep: bool,
    /// Custom session in `Preset::spec` form, e.g. `"2h"` or `"until 18:00"`.
    pub custom: String,
    pub battery_guard: bool,
    pub battery_threshold: u8,
    /// "While a watched app is running" is armed.
    pub app_trigger: bool,
    /// Bundle ids (`com.apple.dt.Xcode`) or CLI process names (`cargo`).
    pub watched_apps: Vec<String>,
    /// Restore a manual session that was still running when Kestrel quit, crashed or
    /// relaunched for an update (ADR-0065).
    pub resume_after_restart: bool,
    /// Keep a MacBook awake with the lid closed (`pmset disablesleep`, ADR-0066).
    pub closed_lid: bool,
    /// The running manual session, kept so it can be restored at launch.
    pub active: Option<SavedSession>,
}

/// A manual session as saved in settings.json.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    pub preset: Preset,
    /// Wall-clock end (Unix seconds); `None` = indefinite.
    pub ends_at: Option<u64>,
}

impl SavedSession {
    /// What is left of the session at `now` (Unix seconds): `None` if it already ended,
    /// `Some(None)` for an indefinite one.
    pub fn remaining(&self, now: u64) -> Option<Option<Duration>> {
        match self.ends_at {
            None => Some(None),
            Some(end) if end > now => Some(Some(Duration::from_secs(end - now))),
            Some(_) => None,
        }
    }
}

impl Default for AwakeSettings {
    fn default() -> Self {
        Self {
            default_preset: Preset::Minutes(60),
            when_away: None,
            allow_display_sleep: false,
            custom: "2h".into(),
            battery_guard: true,
            battery_threshold: 15,
            app_trigger: false,
            watched_apps: vec![
                "cargo".into(),
                "com.apple.dt.Xcode".into(),
                "com.docker.docker".into(),
            ],
            resume_after_restart: true,
            closed_lid: false,
            active: None,
        }
    }
}

impl AwakeSettings {
    /// Someone who had turned "screen off when idle" on keeps it; everyone else dims.
    pub fn when_away(&self) -> WhenAway {
        self.when_away.unwrap_or(if self.allow_display_sleep {
            WhenAway::Off
        } else {
            WhenAway::Dim
        })
    }

    /// The custom choice; malformed hand-edited values fall back to 2 hours.
    pub fn custom_preset(&self) -> Preset {
        Preset::parse(&self.custom).unwrap_or(Preset::Minutes(120))
    }
}

pub fn awake_settings(cx: &App) -> AwakeSettings {
    settings(cx).module(ID)
}

pub fn set_awake_settings(cx: &mut App, f: impl FnOnce(&mut AwakeSettings)) {
    let mut s = awake_settings(cx);
    f(&mut s);
    update_settings(cx, |all| all.set_module(ID, &s));
    sync_app_trigger(cx);
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Record (or clear) the running manual session in settings.json; skips the write when
/// nothing changed.
fn save_active(active: Option<SavedSession>, cx: &mut App) {
    let mut s = awake_settings(cx);
    if s.active == active {
        return;
    }
    s.active = active;
    update_settings(cx, |all| all.set_module(ID, &s));
}

pub(crate) fn set_notice(text: String, cx: &mut App) {
    cx.default_global::<AwakeState>().notice = Some(text);
    cx.refresh_windows();
}

/// Turn closed-lid mode on or off; a running session restarts with the same reason and
/// end time so the change applies at once.
pub(crate) fn set_closed_lid(on: bool, cx: &mut App) {
    set_awake_settings(cx, |s| s.closed_lid = on);
    let Some(st) = status(cx) else {
        return;
    };
    let left = match st.ends_at {
        None => None,
        Some(t) => match t.duration_since(SystemTime::now()) {
            Ok(d) => Some(d),
            Err(_) => return,
        },
    };
    begin(st.reason, left, cx);
}

/// Choose what the screen does while nobody is there; a running session follows at once.
pub(crate) fn set_when_away(choice: WhenAway, cx: &mut App) {
    set_awake_settings(cx, |s| {
        s.when_away = Some(choice);
        s.allow_display_sleep = choice == WhenAway::Off;
    });
    dim::undim(cx);
    let Some(s) = cx.default_global::<AwakeState>().session.as_mut() else {
        return;
    };
    s._dim = None;
    s.wants_display = choice != WhenAway::Off;
    if !s.wants_display {
        s.display = None;
    } else if s.display.is_none() {
        match AwakeAssertion::acquire(AwakeMode::DisplayOnly, ASSERTION_NAME) {
            Ok(a) => s.display = Some(a),
            Err(e) => {
                log::warn!("keep awake: {e}");
                set_notice(e.to_string(), cx);
            }
        }
    }
    let task = dim::start(cx);
    if let Some(s) = cx.default_global::<AwakeState>().session.as_mut() {
        s._dim = task;
    }
}

/// One line under the choice: what will happen, in the Mac's own terms.
pub(crate) fn when_away_note(choice: WhenAway, delays: Option<DisplaySleep>) -> String {
    match choice {
        WhenAway::Dim if !kestrel_platform::dim::supported() => {
            "This Mac has no built-in screen to dim, so the screen stays on".into()
        }
        WhenAway::Dim if !kestrel_platform::dim::can_tell_agents_apart() => {
            "Nearly dark but unlocked, so agents can use your apps. Allow Accessibility so their clicks don't light it up"
                .into()
        }
        WhenAway::Dim => {
            "Nearly dark, keyboard light off, but unlocked: agents can use your apps, and so can anyone who sits down"
                .into()
        }
        WhenAway::Off => display_sleep_note(delays),
        WhenAway::On => "The screen stays at your brightness for the whole session".into(),
    }
}

/// When the screen turns off, in the Mac's own terms (`None` = not known yet).
pub(crate) fn display_sleep_note(delays: Option<DisplaySleep>) -> String {
    let after = |m: u32, source: &str| match m {
        0 => format!("never {source}"),
        m => format!("after {m} min {source}"),
    };
    let Some(d) = delays else {
        return "Screen and keyboard light follow your Mac's own display setting".into();
    };
    match (d.on_battery, d.on_power) {
        (None | Some(0), None | Some(0)) => {
            "Your Mac is set to never turn the display off; change that in System Settings".into()
        }
        (Some(b), Some(p)) => format!(
            "Screen and keyboard light turn off {}, {}",
            after(b, "on battery"),
            after(p, "on power")
        ),
        (Some(m), None) | (None, Some(m)) => {
            format!("Screen and keyboard light turn off after {m} min")
        }
    }
}

/// Restore the session saved at quit, if the setting allows and it has not ended.
fn resume_saved(cx: &mut App) {
    let prefs = awake_settings(cx);
    let Some(saved) = prefs.active else {
        return;
    };
    if status(cx).is_some() {
        return;
    }
    match (prefs.resume_after_restart, saved.remaining(unix_now())) {
        (true, Some(left)) => {
            log::info!("keep awake: resuming {}", saved.preset.long_label());
            begin(Reason::Manual(saved.preset), left, cx);
        }
        _ => save_active(None, cx),
    }
}

/// Why a session is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    Manual(Preset),
    /// A watched app/process (bundle id or CLI name) is running.
    App(String),
    /// A file or folder is still growing.
    Download(PathBuf),
}

struct Session {
    reason: Reason,
    ends_at: Option<SystemTime>,
    _assertion: AwakeAssertion,
    /// Display hold, separate so it can be let go while the lid is closed (ADR-0067).
    display: Option<AwakeAssertion>,
    wants_display: bool,
    /// The screen is dimmed right now; dropping the session restores it (ADR-0078).
    dimmed: Option<kestrel_platform::dim::Dimmed>,
    lid_closed: bool,
    _dim: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _battery: Option<PowerSourceWatch>,
    _wake: Option<kestrel_platform::WakeWatch>,
    /// Closed-lid hold; dropping the session re-enables sleep.
    _lid: Option<lid::Slot>,
}

struct AppTrigger {
    set: AppSet,
    _watch: AppWatch,
    _tasks: Vec<Task<()>>,
}

#[derive(Default)]
struct AwakeState {
    session: Option<Session>,
    app_trigger: Option<AppTrigger>,
    /// Shown in the settings pane: errors and why the last session ended.
    notice: Option<String>,
    /// Last battery reading for rendering (`None` until read): refreshed off the main
    /// thread when the pane opens and on every power-source event (ADR-0050).
    battery: Option<Option<BatteryReading>>,
    /// The Mac's display-sleep delays, read when the pane opens.
    display_sleep: Option<DisplaySleep>,
}

impl Global for AwakeState {}

/// Public read-only view of the current session.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub reason: Reason,
    pub ends_at: Option<SystemTime>,
}

pub fn status(cx: &App) -> Option<Status> {
    cx.try_global::<AwakeState>()?
        .session
        .as_ref()
        .map(|s| Status {
            reason: s.reason.clone(),
            ends_at: s.ends_at,
        })
}

pub fn notice(cx: &App) -> Option<String> {
    cx.try_global::<AwakeState>()?.notice.clone()
}

fn manual_preset(cx: &App) -> Option<Preset> {
    match status(cx)?.reason {
        Reason::Manual(p) => Some(p),
        _ => None,
    }
}

/// Start (or replace) a manual session.
pub fn start(preset: Preset, cx: &mut App) {
    begin(Reason::Manual(preset), preset.duration(), cx);
}

fn begin(reason: Reason, duration: Option<Duration>, cx: &mut App) {
    end(None, cx);
    let prefs = awake_settings(cx);
    let wants_display = prefs.when_away() != WhenAway::Off;
    let acquired = AwakeAssertion::acquire(AwakeMode::SystemOnly, ASSERTION_NAME).and_then(|a| {
        let display = wants_display
            .then(|| AwakeAssertion::acquire(AwakeMode::DisplayOnly, ASSERTION_NAME))
            .transpose()?;
        Ok((a, display))
    });
    let (assertion, display) = match acquired {
        Ok(a) => a,
        Err(err) => {
            log::error!("keep awake: {err}");
            cx.default_global::<AwakeState>().notice = Some(err.to_string());
            cx.refresh_windows();
            return;
        }
    };
    let mut tasks = Vec::new();
    // GPUI timers run on the uptime clock, which stops while the Mac sleeps. Track the
    // wall-clock end instead: re-arm on every wake, ending at once if it already passed
    // (review H5).
    let mut wake = None;
    if let Some(d) = duration {
        let ends_at = SystemTime::now() + d;
        let (wake_tx, wake_rx) = async_channel::unbounded();
        wake = Some(kestrel_platform::WakeWatch::start(wake_tx));
        tasks.push(cx.spawn(async move |cx| {
            let arm = |rem: Duration, cx: &mut gpui::AsyncApp| {
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(rem).await;
                    cx.update(|cx| end(None, cx));
                })
            };
            let mut _timer = arm(d, cx);
            while wake_rx.recv().await.is_ok() {
                match ends_at.duration_since(SystemTime::now()) {
                    Ok(rem) => _timer = arm(rem, cx),
                    Err(_) => {
                        cx.update(|cx| end(None, cx));
                        break;
                    }
                }
            }
        }));
    }
    if let Reason::Download(path) = &reason {
        tasks.push(watch_download(path.clone(), cx));
    }
    let lid_slot = prefs.closed_lid.then(|| {
        let (slot, lid_tasks) = lid::start(cx);
        tasks.extend(lid_tasks);
        slot
    });
    let battery = prefs
        .battery_guard
        .then(|| battery_guard(prefs.battery_threshold, &mut tasks, cx))
        .flatten();
    let ends_at = duration.map(|d| SystemTime::now() + d);
    if let Reason::Manual(preset) = reason {
        save_active(
            Some(SavedSession {
                preset,
                ends_at: ends_at.and_then(|t| {
                    t.duration_since(SystemTime::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_secs())
                }),
            }),
            cx,
        );
    }
    let state = cx.default_global::<AwakeState>();
    state.notice = None;
    state.session = Some(Session {
        reason,
        ends_at,
        _assertion: assertion,
        display,
        wants_display,
        dimmed: None,
        lid_closed: false,
        _dim: None,
        _tasks: tasks,
        _battery: battery,
        _wake: wake,
        _lid: lid_slot,
    });
    let dimming = dim::start(cx);
    if let Some(s) = cx.default_global::<AwakeState>().session.as_mut() {
        s._dim = dimming;
    }
    kestrel_platform::set_status_item_active(true);
    cx.refresh_windows();
}

const ASSERTION_NAME: &str = "Kestrel Keep Awake";

/// Closed-lid mode saw the lid move. Closed with no external display: turn the display off
/// if that is the user's choice (ADR-0067), otherwise keep it awake with the backlight and
/// keyboard light off, so agents can still use the screen (ADR-0078). Opened: undo it.
pub(crate) fn lid_moved(closed: bool, cx: &mut App) {
    let Some(s) = cx.default_global::<AwakeState>().session.as_mut() else {
        return;
    };
    if closed && kestrel_platform::lid::external_display_active() {
        return; // a monitor is in use: leave it alone
    }
    s.lid_closed = closed;
    if closed && s.wants_display {
        log::info!("closed lid: lid closed, screen dark but awake");
        dim::lid_closed(cx);
    } else if closed {
        log::info!("closed lid: lid closed, turning the display off");
        cx.background_spawn(async {
            if let Err(e) = kestrel_platform::lid::sleep_displays_now() {
                log::warn!("closed lid: {e}");
            }
        })
        .detach();
    } else {
        log::info!("closed lid: lid opened");
        dim::undim(cx);
    }
}

/// Event-driven battery watch for the session's lifetime (none on desktops).
fn battery_guard(
    threshold: u8,
    tasks: &mut Vec<Task<()>>,
    cx: &mut App,
) -> Option<PowerSourceWatch> {
    let first = kestrel_platform::battery()?;
    let mut guard = BatteryGuard::new(threshold, first.on_battery, first.percent);
    let (tx, rx) = async_channel::unbounded();
    let watch = PowerSourceWatch::start(tx)
        .map_err(|e| log::warn!("battery guard: {e}"))
        .ok()?;
    tasks.push(cx.spawn(async move |cx| {
        while rx.recv().await.is_ok() {
            let reading = cx
                .background_spawn(async { kestrel_platform::battery() })
                .await;
            cx.update(|cx| set_battery(reading, cx));
            let Some(b) = reading else {
                continue;
            };
            if guard.observe(b.on_battery, b.percent) {
                let why = format!("Ended: battery dropped below {threshold}%");
                cx.update(|cx| end(Some(why), cx));
                break;
            }
        }
    }));
    Some(watch)
}

/// 5 s stat poll while a download session runs; ends after 30 s without growth.
fn watch_download(path: PathBuf, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        let mut w = DownloadWatch::new(DOWNLOAD_STALL, Instant::now());
        loop {
            // A folder walk (up to thousands of entries) must not stall the UI.
            let p = path.clone();
            let size = cx
                .background_executor()
                .spawn_with_priority(Priority::Low, async move { path_size(&p) })
                .await;
            let why = match w.observe(size, Instant::now()) {
                Download::Active => None,
                Download::Stalled => Some("Ended: download stopped growing"),
                Download::Gone => Some("Ended: download finished (file moved)"),
            };
            if let Some(why) = why {
                cx.update(|cx| end(Some(why.into()), cx));
                break;
            }
            cx.background_executor().timer(DOWNLOAD_POLL).await;
        }
    })
}

/// Pick a file or folder, then keep awake until it stops growing.
pub fn start_download_picker(cx: &mut App) {
    cx.activate(true);
    let downloads = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads"));
    let rx = kestrel_platform::files::choose_path("Watch", downloads.as_deref(), true, true);
    cx.spawn(async move |cx| {
        if let Ok(Some(path)) = rx.recv().await {
            cx.update(|cx| begin(Reason::Download(path), None, cx));
        }
    })
    .detach();
}

fn end(why: Option<String>, cx: &mut App) {
    let Some(state) = cx.try_global::<AwakeState>() else {
        return;
    };
    if state.session.is_none() {
        return;
    }
    let state = cx.global_mut::<AwakeState>();
    state.session = None;
    if why.is_some() {
        state.notice = why;
    }
    // Ended on purpose (Stop, timer, battery, trigger): nothing to restore next launch.
    save_active(None, cx);
    kestrel_platform::set_status_item_active(false);
    cx.refresh_windows();
}

/// End the current session, if any (releases the assertion, cancels its watchers).
pub fn stop(cx: &mut App) {
    end(None, cx);
}

/// Clicking the active preset ends the session; any other preset starts it.
pub fn toggle(preset: Preset, cx: &mut App) {
    if manual_preset(cx) == Some(preset) {
        stop(cx)
    } else {
        start(preset, cx)
    }
}

// ---- "while a watched app is running"

fn on_transition(t: Transition, cx: &mut App) {
    match t {
        Transition::Start(name) => {
            // Never override a session the user started by hand.
            if status(cx).is_none() {
                begin(Reason::App(name), None, cx);
            }
        }
        Transition::Stop => {
            if matches!(
                status(cx),
                Some(Status {
                    reason: Reason::App(_),
                    ..
                })
            ) {
                end(None, cx);
            }
        }
        Transition::None => {}
    }
}

fn with_trigger(cx: &mut App, f: impl FnOnce(&mut AppSet) -> Transition) {
    let Some(trigger) = cx.default_global::<AwakeState>().app_trigger.as_mut() else {
        return;
    };
    let t = f(&mut trigger.set);
    on_transition(t, cx);
    cx.refresh_windows();
}

/// Arm or disarm the app trigger to match settings (called on every settings change).
fn sync_app_trigger(cx: &mut App) {
    let prefs = awake_settings(cx);
    let enabled = settings(cx).is_enabled(ID);
    let want = enabled && prefs.app_trigger && !prefs.watched_apps.is_empty();
    let state = cx.default_global::<AwakeState>();
    let current = state
        .app_trigger
        .as_ref()
        .map(|t| t.set.watched() == prefs.watched_apps.as_slice());
    match (want, current) {
        (false, None) | (true, Some(true)) => return,
        _ => {}
    }
    // Disarm (and end a session it started) before re-arming with the new list.
    state.app_trigger = None;
    on_transition(Transition::Stop, cx);
    if !want {
        cx.refresh_windows();
        return;
    }

    let mut set = AppSet::new(&prefs.watched_apps);
    let (tx, rx) = async_channel::unbounded();
    let watch = AppWatch::start(tx);
    let mut tasks = vec![cx.spawn(async move |cx| {
        while let Ok(ev) = rx.recv().await {
            cx.update(|cx| {
                with_trigger(cx, |set| match &ev {
                    AppEvent::Launched(id) => set.launched(id),
                    AppEvent::Terminated(id) => set.terminated(id),
                })
            });
        }
    })];
    // CLI tools have no launch notification: scan process names, only while armed.
    if set.has_cli() {
        tasks.push(cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(CLI_SCAN).await;
                // proc_listallpids + a name per pid: off the main thread.
                let names = cx
                    .background_executor()
                    .spawn_with_priority(Priority::Low, async {
                        kestrel_platform::files::process_names()
                    })
                    .await;
                cx.update(|cx| {
                    with_trigger(cx, |set| set.processes(names.iter().map(String::as_str)))
                });
            }
        }));
    }
    let mut running = kestrel_platform::input::running_bundle_ids();
    if set.has_cli() {
        running.extend(kestrel_platform::files::process_names());
    }
    let first = set.reset(running.iter().map(String::as_str));
    warm_display_names(prefs.watched_apps.clone(), cx);
    cx.default_global::<AwakeState>().app_trigger = Some(AppTrigger {
        set,
        _watch: watch,
        _tasks: tasks,
    });
    on_transition(first, cx);
    cx.refresh_windows();
}

/// Whether the app trigger is armed, and which watched app is running (if any).
pub fn app_trigger_state(cx: &App) -> Option<Option<String>> {
    let t = cx.try_global::<AwakeState>()?.app_trigger.as_ref()?;
    Some(t.set.active().map(str::to_owned))
}

type NameCache = std::sync::Mutex<Option<std::collections::HashMap<String, String>>>;
/// Bundle id → display name. A Launch Services lookup costs up to ~3 ms cold and the
/// name is read on every render of the card, pane and status text (ADR-0050).
static NAMES: NameCache = std::sync::Mutex::new(None);

fn lookup_name(entry: &str) -> String {
    kestrel_platform::files::app_name(entry)
        .unwrap_or_else(|| entry.rsplit('.').next().unwrap_or(entry).to_owned())
}

/// "Xcode" for `com.apple.dt.Xcode`; CLI names as-is. Cached per process.
pub fn display_name(entry: &str) -> String {
    if is_cli(entry) {
        return entry.to_owned();
    }
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    names
        .get_or_insert_default()
        .entry(entry.to_owned())
        .or_insert_with(|| lookup_name(entry))
        .clone()
}

/// Resolve watched apps' names off the main thread so renders hit the cache.
fn warm_display_names(entries: Vec<String>, cx: &mut App) {
    cx.background_executor()
        .spawn_with_priority(Priority::Low, async move {
            for e in entries.iter().filter(|e| !is_cli(e)) {
                let cached = NAMES
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(|m| m.contains_key(e));
                if !cached {
                    let name = lookup_name(e);
                    NAMES
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_or_insert_default()
                        .insert(e.clone(), name);
                }
            }
        })
        .detach();
}

/// Cached battery reading for rendering: `None` = not read yet, `Some(None)` = no battery.
pub fn battery_for_ui(cx: &App) -> Option<Option<BatteryReading>> {
    cx.try_global::<AwakeState>().and_then(|s| s.battery)
}

fn set_battery(reading: Option<BatteryReading>, cx: &mut App) {
    let state = cx.default_global::<AwakeState>();
    if state.battery != Some(reading) {
        state.battery = Some(reading);
        cx.refresh_windows();
    }
}

/// Read the battery off the main thread and re-render if it changed (pane open).
pub fn refresh_battery(cx: &mut App) {
    cx.spawn(async move |cx| {
        let reading = cx
            .background_spawn(async { kestrel_platform::battery() })
            .await;
        cx.update(|cx| set_battery(reading, cx));
    })
    .detach();
}

pub(crate) fn display_sleep_for_ui(cx: &App) -> Option<DisplaySleep> {
    cx.try_global::<AwakeState>().and_then(|s| s.display_sleep)
}

fn refresh_display_sleep(cx: &mut App) {
    cx.spawn(async move |cx| {
        let delays = cx
            .background_spawn(async { kestrel_platform::display_sleep() })
            .await;
        cx.update(|cx| {
            let state = cx.default_global::<AwakeState>();
            if state.display_sleep != delays {
                state.display_sleep = delays;
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// The settings pane opened: refresh what it shows from the OS, off the main thread.
pub(crate) fn pane_opened(cx: &mut App) {
    refresh_battery(cx);
    refresh_display_sleep(cx);
    lid::refresh(cx);
    warm_display_names(awake_settings(cx).watched_apps, cx);
}

/// Pick an `.app` and add its bundle id to the watched list (arming the trigger).
pub fn add_watched_app(cx: &mut App) {
    cx.activate(true);
    let rx = kestrel_platform::files::choose_path(
        "Watch",
        Some(std::path::Path::new("/Applications")),
        true,
        false,
    );
    cx.spawn(async move |cx| {
        let Ok(Some(path)) = rx.recv().await else {
            return;
        };
        let Some(id) = kestrel_platform::files::bundle_id_at(&path) else {
            log::warn!("no bundle id at {}", path.display());
            return;
        };
        cx.update(|cx| {
            set_awake_settings(cx, |s| {
                if !s.watched_apps.contains(&id) {
                    s.watched_apps.push(id);
                }
                s.app_trigger = true;
            })
        });
    })
    .detach();
}

/// "until 2:05 PM" / "On" / "while Xcode runs" / "Off".
pub fn status_text(cx: &App) -> String {
    match status(cx) {
        None => "Off".into(),
        Some(Status {
            ends_at: Some(at), ..
        }) => {
            let (h, m) = kestrel_platform::local_hour_minute(at);
            format!("until {}", kestrel_core::format::clock_12h(h, m))
        }
        Some(Status {
            reason: Reason::App(name),
            ..
        }) => format!("while {} runs", display_name(&name)),
        Some(Status {
            reason: Reason::Download(path),
            ..
        }) => format!(
            "while {} grows",
            path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned()
            )
        ),
        Some(_) => "On".into(),
    }
}

#[derive(Default)]
pub struct AwakeModule;

impl Module for AwakeModule {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Awake"
    }
    fn settings_label(&self) -> &'static str {
        "Keep Awake"
    }
    fn icon(&self) -> &'static str {
        "coffee"
    }

    fn activate(&self, cx: &mut App) {
        lid::clean_up_stale();
        lid::refresh(cx);
        if kestrel_platform::dim::restore_leftover() {
            log::info!("dim: restored brightness left by an earlier run");
        }
        // Updates, logouts and shutdowns skip `quit_requested`: undim there too.
        cx.on_app_quit(|cx| {
            dim::undim(cx);
            async {}
        })
        .detach();
        resume_saved(cx);
        sync_app_trigger(cx);
        refresh_battery(cx);
    }

    fn quit_requested(&self, cx: &mut App) {
        // Quitting on purpose ends the session for good; crashes, update relaunches
        // and logouts keep it for `resume_saved` (ADR-0066).
        stop(cx);
    }

    fn suspend(&self, cx: &mut App) {
        stop(cx);
        if let Some(s) = cx.try_global::<AwakeState>()
            && s.app_trigger.is_some()
        {
            cx.global_mut::<AwakeState>().app_trigger = None;
        }
    }

    fn card(&self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        Some(view::card_view(cx))
    }

    fn card_height(&self, cx: &App) -> f32 {
        view::card_height(match status(cx) {
            None => 0,
            Some(_) => 1 + usize::from(lid::in_panel(cx)),
        })
    }

    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::pane_view(window, cx)
    }

    fn status(&self, cx: &App) -> Option<gpui::SharedString> {
        status(cx).map(|_| format!("Awake · {}", status_text(cx)).into())
    }

    fn commands(&self, cx: &App) -> Vec<Command> {
        const KW: &[&str] = &["awake", "caffeinate", "sleep", "amphetamine"];
        let presets: [(&'static str, Preset); 7] = [
            ("awake.start_15m", Preset::Minutes(15)),
            ("awake.start_30m", Preset::Minutes(30)),
            ("awake.start_1h", Preset::Minutes(60)),
            ("awake.start_2h", Preset::Minutes(120)),
            ("awake.start_4h", Preset::Minutes(240)),
            ("awake.start_8h", Preset::Minutes(480)),
            ("awake.start_indefinite", Preset::Indefinite),
        ];
        let mut cmds: Vec<Command> = presets
            .into_iter()
            .map(|(id, p)| {
                let title = match p {
                    Preset::Indefinite => "Keep awake indefinitely".to_owned(),
                    p => format!(
                        "Keep awake for {}",
                        p.long_label().replace(" min", " minutes")
                    ),
                };
                Command::new(id, title, "coffee", move |_, cx| start(p, cx))
                    .subtitle(format!("Keep Awake · {}", p.spec()))
                    .keywords(KW)
            })
            .collect();
        let custom = awake_settings(cx).custom_preset();
        if let Preset::Until { .. } = custom {
            cmds.push(
                Command::new(
                    "awake.start_custom",
                    format!("Keep awake {}", custom.long_label().to_lowercase()),
                    "coffee",
                    move |_, cx| start(custom, cx),
                )
                .subtitle("Keep Awake · custom")
                .keywords(KW),
            );
        }
        cmds.push(
            Command::new(
                "awake.download",
                "Keep awake while a file downloads…",
                "coffee",
                |_, cx| start_download_picker(cx),
            )
            .subtitle("Ends 30 s after it stops growing")
            .keywords(&["awake", "download", "file", "amphetamine"]),
        );
        let armed = app_trigger_state(cx).is_some();
        cmds.push(
            Command::new(
                "awake.app_trigger",
                if armed {
                    "Stop keeping awake while watched apps run"
                } else {
                    "Keep awake while watched apps run"
                },
                "coffee",
                move |_, cx| set_awake_settings(cx, |s| s.app_trigger = !armed),
            )
            .subtitle("Keep Awake trigger")
            .keywords(&["awake", "app", "running", "trigger", "amphetamine"]),
        );
        if status(cx).is_some() {
            cmds.push(
                Command::new("awake.stop", "End keep-awake session", "power", |_, cx| {
                    stop(cx)
                })
                .subtitle(status_text(cx))
                .keywords(KW),
            );
        }
        cmds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_labels() {
        assert_eq!(Preset::Minutes(15).short_label(), "15m");
        assert_eq!(Preset::Minutes(60).short_label(), "1h");
        assert_eq!(Preset::Indefinite.short_label(), "∞");
        assert_eq!(Preset::Minutes(60).long_label(), "1 hour");
        assert_eq!(Preset::Minutes(120).long_label(), "2 hours");
        assert_eq!(Preset::Minutes(15).long_label(), "15 min");
        assert_eq!(Preset::Minutes(90).long_label(), "1h 30m");
        let until = Preset::Until {
            hour: 18,
            minute: 5,
        };
        assert_eq!(until.short_label(), "6:05 PM");
        assert_eq!(until.long_label(), "Until 6:05 PM");
    }

    #[test]
    fn custom_duration_parsing() {
        let m = |s| Preset::parse(s);
        assert_eq!(m("30m"), Some(Preset::Minutes(30)));
        assert_eq!(m("2h"), Some(Preset::Minutes(120)));
        assert_eq!(m(" 1h30m "), Some(Preset::Minutes(90)));
        assert_eq!(m("1h 30 min"), Some(Preset::Minutes(90)));
        assert_eq!(m("1.5h"), Some(Preset::Minutes(90)));
        assert_eq!(m("90"), Some(Preset::Minutes(90)));
        assert_eq!(m("8 hours"), Some(Preset::Minutes(480)));
        assert_eq!(m("∞"), Some(Preset::Indefinite));
        assert_eq!(m("Indefinite"), Some(Preset::Indefinite));
        let until = |hour, minute| Some(Preset::Until { hour, minute });
        assert_eq!(m("until 18:00"), until(18, 0));
        assert_eq!(m("until 7"), until(7, 0));
        assert_eq!(m("5:30pm"), until(17, 30));
        assert_eq!(m("5 PM"), until(17, 0));
        assert_eq!(m("12am"), until(0, 0));
        assert_eq!(m("12:15pm"), until(12, 15));
        for bad in [
            "", "0m", "abc", "2x", "25:00", "13pm", "until", "8d", "10:60",
        ] {
            assert_eq!(m(bad), None, "{bad:?} should not parse");
        }
        assert_eq!(m(&format!("{}m", 7 * 24 * 60 + 1)), None, "over a week");
    }

    #[test]
    fn spec_round_trips() {
        for p in [
            Preset::Minutes(30),
            Preset::Minutes(90),
            Preset::Minutes(480),
            Preset::Until { hour: 9, minute: 5 },
            Preset::Indefinite,
        ] {
            assert_eq!(Preset::parse(&p.spec()), Some(p), "{}", p.spec());
        }
    }

    #[test]
    fn until_wraps_to_tomorrow() {
        assert_eq!(seconds_until(17 * 3600, 18, 0), 3600);
        assert_eq!(seconds_until(18 * 3600 + 30, 18, 0), 24 * 3600 - 30);
        assert_eq!(seconds_until(18 * 3600, 18, 0), 24 * 3600);
        assert_eq!(seconds_until(23 * 3600, 1, 0), 2 * 3600);
    }

    #[test]
    fn until_crosses_daylight_saving_changes() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 * 86_400);
        let switch = t0 + Duration::from_secs(4 * 3600);
        // Local = UTC + `before` until `switch`, then UTC + `after` (hours).
        let zone = |before: i64, after: i64| {
            move |t: SystemTime| {
                let utc = t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() as i64;
                let off = if t < switch { before } else { after };
                let l = (utc + off * 3600).rem_euclid(86_400);
                ((l / 3600) as u32, (l % 3600 / 60) as u32)
            }
        };
        // No change: 22:00 → 08:00 is 10 h.
        let same = zone(22, 22);
        assert_eq!(until_local(t0, 8, 0, same), Duration::from_secs(10 * 3600));
        // Clocks go back an hour overnight: 22:00 → 08:00 is 11 h of real time.
        let back = zone(22, 21);
        let d = until_local(t0, 8, 0, back);
        assert_eq!(d, Duration::from_secs(11 * 3600));
        assert_eq!(back(t0 + d), (8, 0));
        // Clocks go forward: 9 h.
        let fwd = zone(22, 23);
        let d = until_local(t0, 8, 0, fwd);
        assert_eq!(d, Duration::from_secs(9 * 3600));
        assert_eq!(fwd(t0 + d), (8, 0));
    }

    #[test]
    fn saved_session_remaining() {
        let indefinite = SavedSession {
            preset: Preset::Indefinite,
            ends_at: None,
        };
        assert_eq!(indefinite.remaining(1_000), Some(None));
        let timed = SavedSession {
            preset: Preset::Minutes(60),
            ends_at: Some(1_000),
        };
        assert_eq!(timed.remaining(400), Some(Some(Duration::from_secs(600))));
        assert_eq!(timed.remaining(1_000), None);
        assert_eq!(timed.remaining(2_000), None);
    }

    #[test]
    fn screen_choice_carries_over_from_older_settings() {
        let read = |json: &str| -> AwakeSettings { serde_json::from_str(json).unwrap() };
        assert_eq!(read("{}").when_away(), WhenAway::Dim);
        assert_eq!(
            read(r#"{"allow_display_sleep":false}"#).when_away(),
            WhenAway::Dim
        );
        assert_eq!(
            read(r#"{"allow_display_sleep":true}"#).when_away(),
            WhenAway::Off
        );
        assert_eq!(
            read(r#"{"allow_display_sleep":true,"when_away":"dim"}"#).when_away(),
            WhenAway::Dim
        );
    }

    #[test]
    fn display_sleep_note_uses_the_macs_own_delays() {
        let note = |b, p| {
            display_sleep_note(Some(DisplaySleep {
                on_battery: b,
                on_power: p,
            }))
        };
        assert_eq!(
            note(Some(2), Some(10)),
            "Screen and keyboard light turn off after 2 min on battery, after 10 min on power"
        );
        assert!(note(Some(2), Some(0)).ends_with("never on power"));
        assert!(note(None, Some(5)).ends_with("after 5 min"));
        assert!(note(Some(0), Some(0)).contains("never turn the display off"));
        assert!(note(None, Some(0)).contains("never turn the display off"));
    }

    #[test]
    fn settings_round_trip_through_json() {
        let s = AwakeSettings {
            default_preset: Preset::Until {
                hour: 18,
                minute: 0,
            },
            allow_display_sleep: true,
            custom: "until 18:00".into(),
            app_trigger: true,
            ..Default::default()
        };
        let mut all = kestrel_core::Settings::default();
        all.set_module(ID, &s);
        assert_eq!(all.module::<AwakeSettings>(ID), s);
        assert_eq!(
            kestrel_core::Settings::default().module::<AwakeSettings>(ID),
            AwakeSettings::default()
        );
        let bad = AwakeSettings {
            custom: "soon".into(),
            ..Default::default()
        };
        assert_eq!(bad.custom_preset(), Preset::Minutes(120));
    }
}
