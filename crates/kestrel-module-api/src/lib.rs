//! The contract between the shell and feature modules (ADR-0005, ADR-0010).
//!
//! A module is compiled in, registered once in `kestrel-app/src/modules.rs`, and then
//! appears on every shared surface automatically: a popover card, a settings pane,
//! commands in unified search (and later the launcher), and items in the recent feed.
//! Adding a module never requires editing the popover, settings window or search.

pub mod permissions;
mod settings;
pub mod shell;

pub use settings::{
    AppSettings, flush_settings, module_settings, settings, settings_ref, update_settings,
};

use gpui::{AnyElement, App, Global, SharedString, Window};
use kestrel_core::FeedItem;
use std::rc::Rc;

/// Callback that runs a command.
pub type RunFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// An action users can run from unified search (and, later, the ⌥Space launcher).
#[derive(Clone)]
pub struct Command {
    /// Stable id, e.g. `"awake.start_1h"`.
    pub id: &'static str,
    pub title: SharedString,
    pub subtitle: SharedString,
    /// Icon name from `kestrel-ui`.
    pub icon: &'static str,
    /// Extra words that should match, e.g. `["caffeinate", "amphetamine"]`.
    pub keywords: &'static [&'static str],
    pub run: RunFn,
}

impl Command {
    pub fn new(
        id: &'static str,
        title: impl Into<SharedString>,
        icon: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            subtitle: SharedString::default(),
            icon,
            keywords: &[],
            run: Rc::new(run),
        }
    }

    pub fn subtitle(mut self, s: impl Into<SharedString>) -> Self {
        self.subtitle = s.into();
        self
    }

    pub fn keywords(mut self, k: &'static [&'static str]) -> Self {
        self.keywords = k;
        self
    }

    /// Text the fuzzy matcher sees.
    pub fn haystack(&self) -> String {
        let mut s = self.title.to_string();
        for k in self.keywords {
            s.push(' ');
            s.push_str(k);
        }
        s
    }
}

/// Callback for a global shortcut.
pub type HotkeyFn = Rc<dyn Fn(&mut App)>;

/// A global shortcut a module offers. The shell registers it (Carbon on macOS) using the
/// user's override from settings or `default_chord`, and shows it in General settings.
#[derive(Clone)]
pub struct Hotkey {
    /// Stable id, e.g. `"clipboard.quick_paste"`.
    pub id: &'static str,
    pub title: &'static str,
    /// GPUI-style chord, e.g. `"cmd-shift-v"`.
    pub default_chord: &'static str,
    pub run: HotkeyFn,
}

impl Hotkey {
    pub fn new(
        id: &'static str,
        title: &'static str,
        default_chord: &'static str,
        run: impl Fn(&mut App) + 'static,
    ) -> Self {
        Self {
            id,
            title,
            default_chord,
            run: Rc::new(run),
        }
    }
}

pub use kestrel_platform::Permission;

/// Implemented by every feature module. Only `id`, `name`, `icon`, `card` and
/// `settings_pane` are required; everything else has a do-nothing default.
/// An action in the menu-bar panel's strip.
#[derive(Clone, Copy)]
pub struct Tile {
    pub id: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
    /// In progress right now (e.g. dictating).
    pub live: bool,
    pub run: fn(&mut App),
}

pub trait Module: 'static {
    /// Stable id used for settings keys and feed items, e.g. `"awake"`.
    fn id(&self) -> &'static str;
    /// Short name for the popover card ("Awake").
    fn name(&self) -> &'static str;
    /// Icon name from `kestrel-ui`.
    fn icon(&self) -> &'static str;
    /// Settings sidebar label ("Keep Awake"); defaults to `name`.
    fn settings_label(&self) -> &'static str {
        self.name()
    }

    /// Once at startup, before any window exists. Must be cheap: no I/O, no prompts.
    fn init(&self, _cx: &mut App) {}
    /// Module is enabled (at launch or by the user): start observers and timers.
    fn activate(&self, _cx: &mut App) {}
    /// Module is disabled or the app is quitting: stop work and release resources.
    fn suspend(&self, _cx: &mut App) {}
    /// The user chose Quit (menu, ⌘Q, power button), as opposed to a crash, an update
    /// relaunch or a logout: end anything meant to survive only those (ADR-0066).
    fn quit_requested(&self, _cx: &mut App) {}

    /// The menu-bar panel just opened: refresh what it is about to show.
    fn panel_opened(&self, _window: &Window, _cx: &mut App) {}
    /// The module's own group at the top of the menu-bar panel, for a tool whose state
    /// people open the panel to see (ADR-0077). Rendered only while the panel is open.
    fn card(&self, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        None
    }
    /// Height of [`Module::card`] right now (0 without one), so the panel can size itself.
    fn card_height(&self, _cx: &App) -> f32 {
        0.
    }
    /// One-tap actions for the panel's strip. Keep them few: four fit.
    fn tiles(&self, _cx: &App) -> Vec<Tile> {
        Vec::new()
    }
    /// The module's pane in the settings window. Rendered only while settings are open.
    fn settings_pane(&self, window: &mut Window, cx: &mut App) -> AnyElement;

    /// Short live status for the popover header badge while the module is doing
    /// something (e.g. "Awake · until 2:05 PM"). `None` when idle.
    fn status(&self, _cx: &App) -> Option<SharedString> {
        None
    }
    /// Global shortcuts this module offers.
    fn hotkeys(&self) -> Vec<Hotkey> {
        Vec::new()
    }
    /// macOS privacy permissions this module needs (shown in onboarding / General).
    fn permissions(&self) -> &'static [Permission] {
        &[]
    }
    /// Commands contributed to unified search / the launcher.
    fn commands(&self, _cx: &App) -> Vec<Command> {
        Vec::new()
    }
    /// Recent items for the mixed feed, newest first.
    fn recent(&self, _limit: usize, _cx: &App) -> Vec<FeedItem> {
        Vec::new()
    }
    /// A feed item from this module was chosen (paste a clip, open a shot...).
    fn open_item(&self, _key: u64, _window: &mut Window, _cx: &mut App) {}
    /// The popover footer's primary button (e.g. clipboard "Paste Latest"). The shell
    /// shows the first enabled module's action; `None` when there is nothing to do.
    fn primary_action(&self, _cx: &App) -> Option<Command> {
        None
    }
}

/// All compiled-in modules, in display order.
#[derive(Default)]
pub struct ModuleRegistry {
    modules: Vec<Rc<dyn Module>>,
}

impl Global for ModuleRegistry {}

impl ModuleRegistry {
    pub fn register(&mut self, module: impl Module) {
        self.modules.push(Rc::new(module));
    }

    /// Every registered module. Cloning the `Rc`s lets callers hold them while also
    /// borrowing `cx` mutably (e.g. to render).
    pub fn all(cx: &App) -> Vec<Rc<dyn Module>> {
        cx.try_global::<Self>()
            .map(|r| r.modules.clone())
            .unwrap_or_default()
    }

    /// Registered modules the user has not disabled.
    pub fn enabled(cx: &App) -> Vec<Rc<dyn Module>> {
        let enabled = |id: &str| settings_ref(cx).is_none_or(|s| s.is_enabled(id));
        Self::all(cx)
            .into_iter()
            .filter(|m| enabled(m.id()))
            .collect()
    }

    pub fn get(id: &str, cx: &App) -> Option<Rc<dyn Module>> {
        Self::all(cx).into_iter().find(|m| m.id() == id)
    }
}

/// Turn a module on or off at runtime, persisting the choice.
pub fn set_module_enabled(id: &str, enabled: bool, cx: &mut App) {
    let Some(module) = ModuleRegistry::get(id, cx) else {
        return;
    };
    update_settings(cx, |s| {
        s.disabled_modules.retain(|d| d != id);
        if !enabled {
            s.disabled_modules.push(id.to_owned());
        }
    });
    if enabled {
        module.activate(cx)
    } else {
        module.suspend(cx)
    }
}
