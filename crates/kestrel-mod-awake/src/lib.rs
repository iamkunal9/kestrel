//! Keep Awake (Amphetamine replacement): IOKit power assertions with 15m / 1h / ∞ sessions.
//!
//! Zero cost while off: no timers, no observers. A timed session holds one GPUI timer
//! task that ends the session; dropping the session releases the assertion.

mod view;

use gpui::{AnyElement, App, Global, Task, Window};
use kestrel_module_api::{Command, Module, settings, update_settings};
use kestrel_platform::{AwakeAssertion, AwakeMode};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};

pub const ID: &str = "awake";

/// Session length chosen by the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Minutes(u32),
    Indefinite,
}

impl Preset {
    pub const QUICK: [Preset; 3] = [Preset::Minutes(15), Preset::Minutes(60), Preset::Indefinite];

    pub fn duration(self) -> Option<Duration> {
        match self {
            Preset::Minutes(m) => Some(Duration::from_secs(u64::from(m) * 60)),
            Preset::Indefinite => None,
        }
    }

    pub fn short_label(self) -> String {
        match self {
            Preset::Minutes(m) => {
                kestrel_core::format::short_duration(Duration::from_secs(u64::from(m) * 60))
            }
            Preset::Indefinite => "∞".into(),
        }
    }

    pub fn long_label(self) -> String {
        match self {
            Preset::Minutes(60) => "1 hour".into(),
            Preset::Minutes(m) if m % 60 == 0 => format!("{} hours", m / 60),
            Preset::Minutes(m) => format!("{m} min"),
            Preset::Indefinite => "Indefinite".into(),
        }
    }
}

/// Persisted under `modules.awake` in settings.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AwakeSettings {
    pub default_preset: Preset,
    pub allow_display_sleep: bool,
}

impl Default for AwakeSettings {
    fn default() -> Self {
        Self {
            default_preset: Preset::Minutes(60),
            allow_display_sleep: false,
        }
    }
}

pub fn awake_settings(cx: &App) -> AwakeSettings {
    settings(cx).module(ID)
}

pub fn set_awake_settings(cx: &mut App, f: impl FnOnce(&mut AwakeSettings)) {
    let mut s = awake_settings(cx);
    f(&mut s);
    update_settings(cx, |all| all.set_module(ID, &s));
}

struct Session {
    preset: Preset,
    ends_at: Option<SystemTime>,
    _assertion: AwakeAssertion,
    _timer: Option<Task<()>>,
}

#[derive(Default)]
struct AwakeState {
    session: Option<Session>,
    last_error: Option<String>,
}

impl Global for AwakeState {}

/// Public read-only view of the current session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub preset: Preset,
    pub ends_at: Option<SystemTime>,
}

pub fn status(cx: &App) -> Option<Status> {
    cx.try_global::<AwakeState>()?
        .session
        .as_ref()
        .map(|s| Status {
            preset: s.preset,
            ends_at: s.ends_at,
        })
}

/// Start (or replace) a session.
pub fn start(preset: Preset, cx: &mut App) {
    stop(cx);
    let mode = if awake_settings(cx).allow_display_sleep {
        AwakeMode::SystemOnly
    } else {
        AwakeMode::SystemAndDisplay
    };
    let assertion = match AwakeAssertion::acquire(mode, "Kestrel Keep Awake") {
        Ok(a) => a,
        Err(err) => {
            log::error!("keep awake: {err}");
            cx.default_global::<AwakeState>().last_error = Some(err.to_string());
            cx.refresh_windows();
            return;
        }
    };
    let timer = preset.duration().map(|d| {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(d).await;
            cx.update(stop);
        })
    });
    let ends_at = preset.duration().map(|d| SystemTime::now() + d);
    let state = cx.default_global::<AwakeState>();
    state.last_error = None;
    state.session = Some(Session {
        preset,
        ends_at,
        _assertion: assertion,
        _timer: timer,
    });
    cx.refresh_windows();
}

/// End the current session, if any (releases the assertion, cancels the timer).
pub fn stop(cx: &mut App) {
    if cx
        .try_global::<AwakeState>()
        .is_some_and(|s| s.session.is_some())
    {
        cx.global_mut::<AwakeState>().session = None;
        cx.refresh_windows();
    }
}

/// Clicking the active preset ends the session; any other preset starts it.
pub fn toggle(preset: Preset, cx: &mut App) {
    if status(cx).is_some_and(|s| s.preset == preset) {
        stop(cx)
    } else {
        start(preset, cx)
    }
}

/// "until 2:05 PM" / "On" / "Off".
pub fn status_text(cx: &App) -> String {
    match status(cx) {
        None => "Off".into(),
        Some(Status { ends_at: None, .. }) => "On".into(),
        Some(Status {
            ends_at: Some(at), ..
        }) => {
            let (h, m) = kestrel_platform::local_hour_minute(at);
            format!("until {}", kestrel_core::format::clock_12h(h, m))
        }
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

    fn suspend(&self, cx: &mut App) {
        stop(cx);
    }

    fn card(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::card_view(window, cx)
    }

    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        view::pane_view(window, cx)
    }

    fn status(&self, cx: &App) -> Option<gpui::SharedString> {
        status(cx).map(|_| format!("Awake · {}", status_text(cx)).into())
    }

    fn commands(&self, cx: &App) -> Vec<Command> {
        const KW: &[&str] = &["awake", "caffeinate", "sleep", "amphetamine"];
        let mut cmds: Vec<Command> = Preset::QUICK
            .into_iter()
            .map(|p| {
                let (id, title) = match p {
                    Preset::Minutes(15) => ("awake.start_15m", "Keep awake for 15 minutes"),
                    Preset::Minutes(_) => ("awake.start_1h", "Keep awake for 1 hour"),
                    Preset::Indefinite => ("awake.start_indefinite", "Keep awake indefinitely"),
                };
                Command::new(id, title, "coffee", move |_, cx| start(p, cx))
                    .subtitle("Keep Awake")
                    .keywords(KW)
            })
            .collect();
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
    }

    #[test]
    fn settings_round_trip_through_json() {
        let s = AwakeSettings {
            default_preset: Preset::Indefinite,
            allow_display_sleep: true,
        };
        let mut all = kestrel_core::Settings::default();
        all.set_module(ID, &s);
        assert_eq!(all.module::<AwakeSettings>(ID), s);
        assert_eq!(
            kestrel_core::Settings::default().module::<AwakeSettings>(ID),
            AwakeSettings::default()
        );
    }
}
