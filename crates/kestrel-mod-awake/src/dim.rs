//! Dim the screen while nobody is at the Mac, without putting the display to sleep
//! (ADR-0078): agents that click, take screenshots or drive a browser keep working.
//!
//! A session with [`WhenAway::Dim`] runs one task. It sleeps for the Mac's own
//! display-off delay, dims if no real input came in, and undims on the first real key
//! press, click or pointer move. Simulated input does not count when Accessibility is
//! granted.

use crate::{AwakeState, WhenAway, awake_settings};
use gpui::{App, AppContext, AsyncApp, FutureExt, Task};
use kestrel_platform::DisplaySleep;
use kestrel_platform::dim::{self, Dimmed, RealInputWatch};
use std::time::{Duration, Instant};

/// Readable up close, nearly dark from a distance.
const DIM_LEVEL: f32 = 0.05;
/// With the lid closed nobody sees the screen: backlight off, display still awake.
const LID_LEVEL: f32 = 0.;
/// Used when the Mac never turns its display off.
const FALLBACK_DELAY: Duration = Duration::from_secs(5 * 60);
/// After real input, look away for this long before listening again, so a person at the
/// Mac costs one short listen per interval instead of a callback per mouse move.
const REST: Duration = Duration::from_secs(30);
/// Another app holds the screen on: ask again later.
const RETRY: Duration = Duration::from_secs(60);
/// While dimmed, how often to look for input the watch cannot see (no Accessibility, a
/// password field, the lock screen).
const TICK: Duration = Duration::from_secs(1);

/// How long the Mac waits before turning its display off on the current power source.
pub(crate) fn delay(d: Option<DisplaySleep>, on_battery: bool) -> Duration {
    let minutes = d.and_then(|d| if on_battery { d.on_battery } else { d.on_power });
    match minutes {
        None | Some(0) => FALLBACK_DELAY,
        Some(m) => Duration::from_secs(u64::from(m) * 60),
    }
}

/// How long to wait for real input before dimming.
///
/// `idle` counts any input. It can only be shorter than the time since real input, so it
/// is safe to subtract.
///
/// `present` is the time since something else showed a person is there (the session
/// started, the lid opened), which the idle clock does not know about.
pub(crate) fn wait_before_dimming(delay: Duration, idle: Duration, present: Duration) -> Duration {
    delay.saturating_sub(idle.min(present))
}

/// Decide at the end of a tick, while dimmed, whether a person is back.
pub(crate) fn unseen_input(sees_keys: bool, idle: Duration) -> bool {
    !sees_keys && idle < TICK + Duration::from_millis(500)
}

fn idle() -> Duration {
    Duration::from_secs_f64(dim::seconds_since_any_input().max(0.))
}

async fn next(rx: &async_channel::Receiver<()>, limit: Duration, cx: &AsyncApp) -> bool {
    rx.recv()
        .with_timeout(limit, cx.background_executor())
        .await
        .is_ok()
}

/// The session's dimming task; `None` when the setting or the Mac rules it out.
pub(crate) fn start(cx: &mut App) -> Option<Task<()>> {
    if awake_settings(cx).when_away() != WhenAway::Dim || !dim::supported() {
        return None;
    }
    log::info!(
        "dim: armed (agents told apart: {})",
        dim::can_tell_agents_apart()
    );
    Some(cx.spawn(async move |cx| {
        let mut present = Instant::now();
        loop {
            // Re-read each round: the delay differs between battery and power.
            let limit = test_delay().unwrap_or(
                cx.background_spawn(async {
                    let on_battery = kestrel_platform::battery().is_some_and(|b| b.on_battery);
                    delay(kestrel_platform::display_sleep(), on_battery)
                })
                .await,
            );
            loop {
                let left = wait_before_dimming(limit, idle(), present.elapsed());
                if left.is_zero() {
                    break;
                }
                if dim::sees_keys() {
                    let (tx, rx) = async_channel::unbounded();
                    let watch = RealInputWatch::start(tx);
                    let real = next(&rx, left, cx).await;
                    drop(watch);
                    if !real {
                        break;
                    }
                    present = Instant::now();
                    cx.background_executor().timer(REST.min(limit)).await;
                } else {
                    // Key presses are invisible: trust the plain idle clock instead.
                    cx.background_executor().timer(left).await;
                }
            }
            if is_dimmed(cx) {
                // The lid closed meanwhile and dimmed it already.
                cx.background_executor().timer(RETRY).await;
                continue;
            }
            if cx
                .background_spawn(async { dim::screen_wanted_by_other_app() })
                .await
            {
                cx.background_executor().timer(RETRY).await;
                continue;
            }
            cx.update(|cx| set_level(DIM_LEVEL, cx));
            let (tx, rx) = async_channel::unbounded();
            let _watch = RealInputWatch::start(tx);
            while is_dimmed(cx) {
                let real = next(&rx, TICK, cx).await;
                if lid_is_closed(cx) {
                    continue;
                }
                let brightened = !real && is_brightened(cx);
                if real || brightened || unseen_input(dim::sees_keys(), idle()) {
                    log::info!("dim: someone is back (input: {real}, brightness: {brightened})");
                    cx.update(undim);
                }
            }
            // Undimmed by a person or the lid, or dimming failed: a full delay again.
            present = Instant::now();
        }
    }))
}

/// QA hook: `KESTREL_DIM_AFTER=<seconds>` in builds with dev hooks.
fn test_delay() -> Option<Duration> {
    if !cfg!(any(debug_assertions, feature = "dev-hooks")) {
        return None;
    }
    let s = std::env::var("KESTREL_DIM_AFTER").ok()?.parse().ok()?;
    Some(Duration::from_secs(s))
}

fn is_dimmed(cx: &AsyncApp) -> bool {
    cx.update(|cx| {
        cx.try_global::<AwakeState>()
            .and_then(|s| s.session.as_ref())
            .is_some_and(|s| s.dimmed.is_some())
    })
}

fn is_brightened(cx: &AsyncApp) -> bool {
    cx.update(|cx| {
        cx.try_global::<AwakeState>()
            .and_then(|s| s.session.as_ref()?.dimmed.as_ref())
            .is_some_and(Dimmed::brightened)
    })
}

fn lid_is_closed(cx: &AsyncApp) -> bool {
    cx.update(|cx| {
        cx.try_global::<AwakeState>()
            .and_then(|s| s.session.as_ref())
            .is_some_and(|s| s.lid_closed)
    })
}

fn set_level(level: f32, cx: &mut App) {
    let Some(s) = cx.default_global::<AwakeState>().session.as_mut() else {
        return;
    };
    match &mut s.dimmed {
        Some(d) => d.set_level(level),
        None => match Dimmed::start(level) {
            Ok(d) => {
                log::info!("dim: screen at {:.0}%, keyboard light off", level * 100.);
                s.dimmed = Some(d);
            }
            // Never fall back to turning the display off under a running agent.
            Err(e) => {
                log::warn!("dim: {e}");
                crate::set_notice(e.to_string(), cx);
            }
        },
    }
}

/// The lid closed and the display stays awake: go fully dark.
pub(crate) fn lid_closed(cx: &mut App) {
    set_level(LID_LEVEL, cx);
}

pub(crate) fn undim(cx: &mut App) {
    if let Some(s) = cx.default_global::<AwakeState>().session.as_mut()
        && s.dimmed.take().is_some()
    {
        log::info!("dim: brightness restored");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn min(m: u64) -> Duration {
        Duration::from_secs(m * 60)
    }

    #[test]
    fn delay_follows_the_power_source() {
        let d = Some(DisplaySleep {
            on_battery: Some(2),
            on_power: Some(10),
        });
        assert_eq!(delay(d, true), min(2));
        assert_eq!(delay(d, false), min(10));
        assert_eq!(delay(None, true), FALLBACK_DELAY);
        let never = Some(DisplaySleep {
            on_battery: Some(0),
            on_power: None,
        });
        assert_eq!(delay(never, true), FALLBACK_DELAY);
        assert_eq!(delay(never, false), FALLBACK_DELAY);
    }

    #[test]
    fn dims_only_after_a_full_quiet_delay() {
        assert_eq!(wait_before_dimming(min(2), min(0), min(9)), min(2));
        assert_eq!(wait_before_dimming(min(3), min(1), min(9)), min(2));
        assert_eq!(wait_before_dimming(min(2), min(5), min(9)), Duration::ZERO);
        // The lid was just opened after hours without input: do not dim at once.
        assert_eq!(wait_before_dimming(min(2), min(600), min(0)), min(2));
    }

    #[test]
    fn hidden_key_presses_wake_the_screen_but_agents_do_not() {
        let (now, long_ago) = (Duration::from_millis(200), min(3));
        assert!(unseen_input(false, now)); // password field or no Accessibility
        assert!(!unseen_input(false, long_ago));
        assert!(!unseen_input(true, now)); // simulated input: the watch stayed silent
    }
}
