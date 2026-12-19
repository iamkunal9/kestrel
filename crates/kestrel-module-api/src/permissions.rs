//! Cached macOS permission states for rendering.
//!
//! A TCC check is an IPC round-trip costing 2–9 ms (measured 2026-12-19: Accessibility
//! 2 ms; Screen Recording, Microphone, Input Monitoring ~9 ms). GPUI re-renders a window
//! on every scroll frame, so checking in `render` made settings panes take 20–60 ms per
//! frame. Views read this cache; it is refreshed off the main thread when a window opens
//! or regains focus (the user may have just granted access in System Settings).
//! Action paths that must be exact (starting dictation, capturing) still call
//! `kestrel_platform::permissions::check` directly.

use gpui::{App, AppContext, Global, Task};
use kestrel_platform::{Permission, PermissionState, permissions};

const ALL: [Permission; 4] = [
    Permission::Accessibility,
    Permission::ScreenRecording,
    Permission::Microphone,
    Permission::InputMonitoring,
];

#[derive(Default)]
struct PermissionCache {
    states: Vec<(Permission, PermissionState)>,
    refreshing: Option<Task<()>>,
}
impl Global for PermissionCache {}

/// Last known state (`NotDetermined` until the first refresh lands).
pub fn permission(p: Permission, cx: &App) -> PermissionState {
    cx.try_global::<PermissionCache>()
        .and_then(|c| c.states.iter().find(|(q, _)| *q == p).map(|(_, s)| *s))
        .unwrap_or(PermissionState::NotDetermined)
}

pub fn granted(p: Permission, cx: &App) -> bool {
    permission(p, cx) == PermissionState::Granted
}

/// Re-check every permission on a background thread, then re-render if anything changed.
pub fn refresh_permissions(cx: &mut App) {
    if cx
        .try_global::<PermissionCache>()
        .is_some_and(|c| c.refreshing.is_some())
    {
        return;
    }
    let task = cx.spawn(async move |cx| {
        let states: Vec<_> = cx
            .background_spawn(async { ALL.iter().map(|p| (*p, permissions::check(*p))).collect() })
            .await;
        cx.update(|cx| {
            let cache = cx.default_global::<PermissionCache>();
            let changed = cache.states != states;
            cache.states = states;
            cache.refreshing = None;
            if changed {
                cx.refresh_windows();
            }
        });
    });
    cx.default_global::<PermissionCache>().refreshing = Some(task);
}
