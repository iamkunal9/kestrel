//! The Kestrel launcher: a ⌘Space window over apps, files, folders and Kestrel commands
//! (ADR-0073), on its own search engine (ADR-0072).
//!
//! The engine keeps a pruned index of the user's files in one flat file that is
//! memory-mapped read-only (it does not count toward phys_footprint, ADR-0014), plus a
//! small in-memory overlay of changes since the file was written. Queries scan the
//! lowercase names section with `memchr::memmem`.
//!
//! Every OS call goes through [`FsOps`], so the engine is testable with temp
//! directories and fakes; [`SystemFs`] is the real implementation over
//! `kestrel_platform::fsindex`.
//!
//! - [`rules`]: crawl exclusions (dot-dirs, `node_modules`, `~/Library`, bundles as leaves).
//! - [`index`]: the on-disk format, writer and validating reader.
//! - [`overlay`]: added entries and tombstones since the file was written; compaction.
//! - [`query`]: tokenising, matching, scoring, top-K, fuzzy fallback.
//! - [`apps`]: fuzzy and acronym matching over installed apps.
//! - [`frecency`]: decayed open counts, persisted as a small JSON file.
//! - [`engine`]: the orchestration API the UI calls.
//! - [`config`]: what is indexed, from the module settings (protected folders opt-in).
//! - [`worker`]: the `--launcher-index` helper process that builds the index file.
//! - [`results`]: grouping, filter chips and selection for the window.
//! - `service`, `window`, `pane`, `icons`: the GPUI module (index lifecycle, the
//!   launcher window, the settings pane, the app-icon cache).

pub mod apps;
pub mod config;
pub mod engine;
pub mod frecency;
pub mod fs;
pub mod index;
pub mod overlay;
pub mod query;
pub mod results;
pub mod rules;
pub mod worker;

mod icons;
mod pane;
mod service;
mod window;

#[cfg(test)]
pub(crate) mod testfs;

pub use engine::{BuildReason, BuildReport, Engine, Followup, Hit, HitKind, Stats};
pub use fs::{FsOps, SystemFs};
pub use rules::Rules;
pub use worker::worker_main_if_requested;

use config::LauncherSettings;
use gpui::{AnyElement, App, Window};
use kestrel_module_api::{Command, Hotkey, Module, module_settings, update_settings};
use std::rc::Rc;

pub const ID: &str = "launcher";

/// Env-variable QA hooks (`KESTREL_LAUNCHER_QUERY`): debug builds and `dev-hooks` only
/// (ADR-0061).
pub const DEV_HOOKS: bool = cfg!(any(debug_assertions, feature = "dev-hooks"));

pub fn launcher_settings(cx: &App) -> Rc<LauncherSettings> {
    module_settings::<LauncherSettings>(ID, cx)
}

pub fn set_launcher_settings(cx: &mut App, f: impl FnOnce(&mut LauncherSettings)) {
    let mut s = (*launcher_settings(cx)).clone();
    f(&mut s);
    update_settings(cx, |all| all.set_module(ID, &s));
}

/// Open the launcher window (dev hook `KESTREL_OPEN=launcher`, commands).
pub fn open(cx: &mut App) {
    window::open(cx)
}

pub struct LauncherModule;

impl Module for LauncherModule {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Launcher"
    }
    fn icon(&self) -> &'static str {
        "search"
    }

    fn activate(&self, cx: &mut App) {
        service::activate(cx);
    }

    fn suspend(&self, cx: &mut App) {
        window::close(cx);
        service::suspend(cx);
    }

    /// The launcher is its own window: no popover card.
    fn has_card(&self) -> bool {
        false
    }

    fn card(&self, _window: &mut Window, _cx: &mut App) -> AnyElement {
        gpui::IntoElement::into_any_element(gpui::Empty)
    }

    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        pane::pane(window, cx)
    }

    fn status(&self, _cx: &App) -> Option<gpui::SharedString> {
        None
    }

    fn hotkeys(&self) -> Vec<Hotkey> {
        vec![Hotkey::new(
            window::HOTKEY_ID,
            "Open Launcher",
            window::DEFAULT_CHORD,
            window::toggle,
        )]
    }

    fn commands(&self, _cx: &App) -> Vec<Command> {
        vec![
            Command::new("launcher.open", "Open Launcher", "search", |_, cx| {
                window::open(cx)
            })
            .subtitle("Search apps, files and folders")
            .keywords(&["spotlight", "search", "find", "files", "apps", "launch"]),
            Command::new(
                "launcher.rebuild",
                "Rebuild launcher index",
                "search",
                |_, cx| service::start_build(cx),
            )
            .subtitle("Launcher · crawl the home folder again")
            .keywords(&["launcher", "index", "reindex", "files"]),
        ]
    }
}
