//! Closed-lid mode (ADR-0066): while a session runs with `closed_lid` on, hold
//! `pmset -a disablesleep 1` and always put it back to 0 — when the session ends (the
//! hold's `Drop`), via a watchdog if Kestrel dies, or at the next launch.

use gpui::{App, AppContext, Global, Task};
use kestrel_platform::lid;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Re-check that `disablesleep` is still 1 (other tools or the OS can reset it).
const RECHECK: Duration = Duration::from_secs(60);

/// `disablesleep 1` while alive; dropping it resets 0, removes the lease and stops the
/// watchdog. Blocking work in `Drop` is one `sudo -n pmset` (~30 ms) at session end.
struct Hold {
    watchdog: Option<u32>,
}

impl Hold {
    fn acquire() -> Result<Self, String> {
        if !lid::helper_installed() {
            return Err("Closed-lid mode needs its one-time admin approval in Settings".into());
        }
        let lease = lid::lease_path();
        if let Some(dir) = lease.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&lease, lid::lease_text()).map_err(|e| e.to_string())?;
        lid::set_sleep_disabled(true).map_err(|e| e.0)?;
        let watchdog = lid::spawn_watchdog(&lease)
            .map_err(|e| log::warn!("closed lid: {e}"))
            .ok();
        log::info!("closed lid: sleep disabled");
        Ok(Self { watchdog })
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Err(e) = lid::set_sleep_disabled(false) {
            log::warn!("closed lid: could not re-enable sleep: {e}");
            return; // leave the watchdog to retry when we exit
        }
        let _ = std::fs::remove_file(lid::lease_path());
        if let Some(pid) = self.watchdog {
            // SIGKILL, not SIGTERM: the shell inherits Kestrel's ignored SIGTERM, and
            // `sh` cannot reset a signal that was ignored on entry (POSIX).
            // SAFETY: plain signal to our own child; harmless if it already exited.
            unsafe { libc_kill(pid as i32, 9) };
        }
        log::info!("closed lid: sleep re-enabled");
    }
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

/// Owned by a session. The hold is taken on a background thread; whichever side drops
/// the last reference (session end or a late-finishing acquire) releases it.
pub(crate) struct Slot {
    _hold: Arc<Mutex<Option<Hold>>>,
    /// Lid open/close events, so the display can go dark while closed (ADR-0067).
    _watch: Option<lid::LidWatch>,
}

/// Start closed-lid mode for a new session: acquire off the main thread, then re-check
/// every minute. The returned tasks belong to the session.
pub(crate) fn start(cx: &mut App) -> (Slot, Vec<Task<()>>) {
    let slot = Arc::new(Mutex::new(None));
    let s = slot.clone();
    let acquire = cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                let hold = Hold::acquire();
                match hold {
                    Ok(h) => {
                        if let Ok(mut g) = s.lock() {
                            *g = Some(h);
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            })
            .await;
        if let Err(e) = result {
            log::warn!("closed lid: {e}");
            cx.update(|cx| crate::set_notice(e, cx));
        }
    });
    let s = slot.clone();
    let recheck = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(RECHECK).await;
            let s = s.clone();
            cx.background_spawn(async move {
                let held = s.lock().map(|g| g.is_some()).unwrap_or(false);
                if held && !lid::sleep_disabled() {
                    log::info!("closed lid: disablesleep was reset; setting it again");
                    let _ = lid::set_sleep_disabled(true);
                }
            })
            .await;
        }
    });
    let (tx, rx) = async_channel::unbounded();
    let watch = lid::LidWatch::start(tx)
        .map_err(|e| log::warn!("closed lid: {e}"))
        .ok();
    let moved = cx.spawn(async move |cx| {
        // Already closed (e.g. resumed with the lid shut): act on it once at the start.
        if cx.background_spawn(async { lid::lid_closed() }).await {
            cx.update(|cx| crate::lid_moved(true, cx));
        }
        while let Ok(closed) = rx.recv().await {
            cx.update(|cx| crate::lid_moved(closed, cx));
        }
    });
    (
        Slot {
            _hold: slot,
            _watch: watch,
        },
        vec![acquire, recheck, moved],
    )
}

/// At launch: a lease left by a Kestrel that is gone means it died holding
/// `disablesleep 1` (and its watchdog did not run). Reset only what we set.
pub(crate) fn clean_up_stale() {
    let lease = lid::lease_path();
    let Ok(text) = std::fs::read_to_string(&lease) else {
        return;
    };
    // Same pid *and* start time: after a crash and reboot the old pid often belongs to an
    // unrelated process, which must not keep sleep disabled (ADR-0070).
    if lid::lease_owner(&text).is_some_and(|pid| pid != std::process::id()) {
        return; // another running Kestrel holds it
    }
    if lid::sleep_disabled() && lid::set_sleep_disabled(false).is_ok() {
        log::info!("closed lid: reset a setting left by an earlier run");
    }
    let _ = std::fs::remove_file(lease);
}

// ------------------------------------------------------------------ settings UI state

#[derive(Default)]
pub(crate) struct LidUi {
    /// `None` until checked (off the main thread when the pane opens).
    pub installed: Option<bool>,
    pub busy: bool,
    pub error: Option<String>,
    _task: Option<Task<()>>,
}

impl Global for LidUi {}

pub(crate) fn ui(cx: &App) -> (Option<bool>, bool, Option<String>) {
    cx.try_global::<LidUi>().map_or((None, false, None), |u| {
        (u.installed, u.busy, u.error.clone())
    })
}

pub(crate) fn refresh(cx: &mut App) {
    if cx.try_global::<LidUi>().is_some_and(|u| u.busy) {
        return;
    }
    let task = cx.spawn(async move |cx| {
        let installed = cx.background_spawn(async { lid::helper_installed() }).await;
        cx.update(|cx| {
            let u = cx.default_global::<LidUi>();
            u.installed = Some(installed);
            u._task = None;
            cx.refresh_windows();
        });
    });
    cx.default_global::<LidUi>()._task = Some(task);
}

/// Run an admin step (install or remove) off the main thread, then `done(ok, cx)`.
fn admin(install: bool, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
    let u = cx.default_global::<LidUi>();
    if u.busy {
        return;
    }
    u.busy = true;
    u.error = None;
    cx.refresh_windows();
    let task = cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                if install {
                    lid::install_helper()
                } else {
                    lid::uninstall_helper()
                }
            })
            .await;
        let installed = cx.background_spawn(async { lid::helper_installed() }).await;
        cx.update(|cx| {
            let u = cx.default_global::<LidUi>();
            u.busy = false;
            u._task = None;
            u.installed = Some(installed);
            let ok = result.is_ok();
            if let Err(e) = result
                && e.0 != "Cancelled"
            {
                u.error = Some(e.0);
            }
            done(ok, cx);
            cx.refresh_windows();
        });
    });
    cx.default_global::<LidUi>()._task = Some(task);
}

/// Whether the panel offers the switch: only once the one-time setup is done, so nobody
/// meets an admin prompt there (ADR-0079).
pub(crate) fn in_panel(cx: &App) -> bool {
    crate::awake_settings(cx).closed_lid || ui(cx).0 == Some(true)
}

/// Checkbox: turning on installs the rule first if needed (admin prompt).
pub(crate) fn toggle(cx: &mut App) {
    let on = !crate::awake_settings(cx).closed_lid;
    let installed = ui(cx).0 == Some(true);
    if on && !installed {
        admin(
            true,
            |ok, cx| {
                if ok {
                    crate::set_closed_lid(true, cx);
                }
            },
            cx,
        );
    } else {
        crate::set_closed_lid(on, cx);
    }
}

/// "Remove" button: turn the mode off and delete the rule (admin prompt).
pub(crate) fn remove(cx: &mut App) {
    crate::set_closed_lid(false, cx);
    admin(false, |_, _| {}, cx);
}
