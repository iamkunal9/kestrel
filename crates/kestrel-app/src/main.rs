//! Kestrel — all-in-one menu-bar utility. See `docs/PLAN.md` and `docs/decisions/`.

mod commands;
mod hotkeys;
mod logger;
mod login_item;
mod menu;
mod modules;
mod onboarding;
mod popover;
mod settings_window;
mod telemetry;
mod update;
mod window_keys;

use gpui::{ActivationPolicy, App, Global, QuitMode};
use kestrel_core::settings::Appearance;
use kestrel_module_api::{AppSettings, ModuleRegistry};
use kestrel_platform::instance::LockError;
use kestrel_platform::{StatusItem, StatusItemConfig};
use kestrel_ui::ThemeMode;
use std::time::Instant;

/// Keeps the menu-bar icon alive for the app's lifetime.
struct MenuBarIcon(#[allow(dead_code)] StatusItem);
impl Global for MenuBarIcon {}

pub fn theme_mode(a: Appearance) -> ThemeMode {
    match a {
        Appearance::System => ThemeMode::System,
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    }
}

/// QA/screenshot hooks driven by environment variables (`KESTREL_OPEN`,
/// `KESTREL_SCROLL_BENCH`): debug builds and the `dev-hooks` feature only (ADR-0061).
pub const DEV_HOOKS: bool = cfg!(any(debug_assertions, feature = "dev-hooks"));

/// A problem the user should see, shown at the top of the popover (e.g. no data folder).
#[derive(Default)]
pub struct AppNotice(pub Option<String>);
impl Global for AppNotice {}

// Returns multi-MB screenshot buffers to the OS on free (ADR-0030).
#[cfg(feature = "capture")]
#[global_allocator]
static ALLOC: kestrel_platform::capture::ReturningAllocator =
    kestrel_platform::capture::ReturningAllocator;

fn main() {
    // `kestrel --ocr-worker`: Vision OCR helper process (ADR-0020); never starts the UI.
    #[cfg(feature = "capture")]
    if let Some(code) = kestrel_mod_capture::worker_main_if_requested() {
        std::process::exit(code)
    }
    // `kestrel --restore-screen <pid>`: waits for that Kestrel to exit and undims the screen
    // if it died while dimmed (ADR-0078).
    if let Some(code) = kestrel_platform::dim::helper_main_if_requested() {
        std::process::exit(code)
    }
    // `kestrel --launcher-index <file> <config>`: builds the launcher's file index in a
    // short-lived helper so the crawl's heap never lives in the app (ADR-0073).
    #[cfg(feature = "launcher")]
    if let Some(code) = kestrel_mod_launcher::worker_main_if_requested() {
        std::process::exit(code)
    }
    reexec_with_space_efficient_malloc();
    logger::init();
    let started = Instant::now();
    // One Kestrel per user: a second launch asks the first to show itself (review H4).
    // Only real lock contention means "already running"; if the lock file cannot be
    // made (full disk, unwritable data folder), run anyway and say so in the popover.
    let mut lock_notice = None;
    let _instance = match kestrel_platform::instance::acquire() {
        Ok(lock) => Some(lock),
        Err(LockError::AlreadyRunning) => {
            log::warn!("another Kestrel is running; asking it to open its popover");
            kestrel_platform::instance::notify_running();
            return;
        }
        Err(err @ LockError::Unavailable(_)) => {
            log::error!("{err}; continuing without the single-instance lock");
            lock_notice = Some(format!(
                "Kestrel could not use its data folder {} ({err}). Settings and history may not \
                 be saved, and a second copy of Kestrel would not be detected.",
                kestrel_platform::data_dir().display()
            ));
            None
        }
    };
    gpui_platform::application()
        .with_assets(kestrel_ui::Assets)
        // A menu-bar app has no windows most of the time; never quit on last-window-close.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            // No Dock icon, no app menu (LSUIElement equivalent at runtime).
            cx.set_activation_policy(ActivationPolicy::Accessory);
            cx.set_global(AppNotice(lock_notice));
            window_keys::init(cx);

            let settings = AppSettings::load(kestrel_platform::data_dir().join("settings.json"));
            let mode = theme_mode(settings.settings.appearance);
            cx.set_global(settings);
            apply_accent_setting(cx);
            kestrel_ui::init(mode, cx);

            let mut registry = ModuleRegistry::default();
            modules::register_all(&mut registry);
            cx.set_global(registry);
            for module in ModuleRegistry::all(cx) {
                module.init(cx);
            }

            let (clicks_tx, clicks_rx) = async_channel::unbounded();
            let (picks_tx, picks_rx) = async_channel::unbounded();
            let icon = StatusItem::install(
                StatusItemConfig {
                    tooltip: kestrel_platform::flavor::APP_NAME,
                    icon_svg: kestrel_ui::logo_svg(),
                    active_icon_svg: kestrel_ui::logo_filled_svg(),
                },
                clicks_tx,
                picks_tx,
            );
            cx.set_global(MenuBarIcon(icon));
            cx.set_global(kestrel_module_api::shell::ShellHooks {
                open_settings: std::rc::Rc::new(settings_window::open),
                close_popover: std::rc::Rc::new(popover::close),
                toggle_popover: std::rc::Rc::new(toggle_popover_from_hotkey),
                commands: std::rc::Rc::new(commands::all),
                sync_hotkeys: std::rc::Rc::new(hotkeys::sync),
            });

            let (hk_tx, hk_rx) = async_channel::unbounded();
            kestrel_platform::hotkeys::init(hk_tx);
            hotkeys::sync(cx);
            // Settings changes (module toggles, shortcut edits) re-register shortcuts.
            // Re-register only when shortcuts or the enabled-module set change, not on
            // every settings write (review M8).
            let mut last = hotkeys::fingerprint(cx);
            cx.observe_global::<AppSettings>(move |cx| {
                let now = hotkeys::fingerprint(cx);
                if now != last {
                    last = now;
                    hotkeys::sync(cx);
                }
            })
            .detach();
            cx.on_app_quit(|cx| {
                kestrel_module_api::flush_settings(cx);
                // Wait (bounded by GPUI's shutdown timeout) for modules' pending writes,
                // e.g. clipboard history still queued for the encrypted log (ADR-0056).
                kestrel_module_api::shell::flush_for_quit(cx)
            })
            .detach();
            cx.spawn(async move |cx| {
                while let Ok(event) = hk_rx.recv().await {
                    cx.update(|cx| hotkeys::dispatch(event, cx));
                }
            })
            .detach();
            log::info!("status item ready {:.1?} after launch", started.elapsed());

            // Activate modules after the first run-loop turn, off the cold-start path.
            cx.spawn(async move |cx| {
                cx.update(|cx| {
                    for module in ModuleRegistry::enabled(cx) {
                        module.activate(cx);
                    }
                    kestrel_module_api::permissions::refresh_permissions(cx);
                });
            })
            .detach();

            if !DEV_HOOKS || std::env::var_os("KESTREL_OPEN").is_none() {
                onboarding::open_if_first_run(cx);
            }
            dev_open_on_launch(cx);

            let (show_tx, show_rx) = async_channel::unbounded();
            let observer = kestrel_platform::instance::observe(show_tx);
            cx.spawn(async move |cx| {
                let _observer = observer;
                while show_rx.recv().await.is_ok() {
                    cx.update(toggle_popover_from_hotkey);
                }
            })
            .detach();

            cx.spawn(async move |cx| {
                while let Ok(click) = clicks_rx.recv().await {
                    cx.update(|cx| {
                        if click.secondary {
                            popover::close(cx);
                            let entries = menu::entries(cx);
                            if let Some(icon) = cx.try_global::<MenuBarIcon>() {
                                icon.0.show_menu(&entries);
                            }
                        } else {
                            popover::toggle(click, cx);
                        }
                    });
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                while let Ok(tag) = picks_rx.recv().await {
                    cx.update(|cx| menu::handle(tag, cx));
                }
            })
            .detach();
            // So the menu's Launch at Login checkmark is right on first open.
            login_item::refresh(cx);
            // Daily signed-update check, first one ~90 s after launch (ADR-0064).
            update::schedule(cx);
        });
}

/// macOS malloc reads `MallocSpaceEfficient` only at process start. Release builds of the
/// bundle set it through `LSEnvironment`; bare-binary launches re-exec once to get it.
/// Measured: idle 10.7 → 8.4 MB, after closing a full-screen annotator 25 → 16 MB (ADR-0045).
fn reexec_with_space_efficient_malloc() {
    use std::os::unix::process::CommandExt;
    if std::env::var_os("MallocSpaceEfficient").is_some()
        || std::env::var_os("KESTREL_NO_REEXEC").is_some()
    {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let err = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("MallocSpaceEfficient", "1")
        .exec();
    // Only reached if exec failed; carry on with the default allocator settings.
    eprintln!("kestrel: re-exec for MallocSpaceEfficient failed: {err}");
}

/// Neutral graphite by default; the macOS accent colour only when the user opts in
/// (ADR-0046, ADR-0047).
pub fn apply_accent_setting(cx: &mut App) {
    cx.set_global(kestrel_ui::theme::GlassSource(|| {
        !kestrel_platform::reduce_transparency()
    }));
    cx.set_global(kestrel_ui::theme::StillSource(
        kestrel_platform::reduce_motion,
    ));
    use kestrel_ui::theme::{AccentSource, SystemAccent};
    let wanted = kestrel_module_api::settings_ref(cx).is_some_and(|s| s.use_system_accent);
    if wanted {
        cx.set_global(AccentSource(kestrel_platform::system_accent));
        if let Some(accent) = kestrel_platform::system_accent() {
            cx.set_global(SystemAccent(accent));
        }
    } else {
        if cx.has_global::<AccentSource>() {
            cx.remove_global::<AccentSource>();
        }
        if cx.has_global::<SystemAccent>() {
            cx.remove_global::<SystemAccent>();
        }
    }
}

/// ⌥Space: open under the menu-bar icon, or centred on the main display if the icon is
/// hidden (e.g. pushed behind the notch by other status items).
pub fn toggle_popover_from_hotkey(cx: &mut App) {
    let anchor = cx
        .try_global::<MenuBarIcon>()
        .and_then(|m| m.0.anchor())
        .or_else(|| {
            let d = kestrel_platform::displays().into_iter().next()?;
            Some(kestrel_platform::StatusClick {
                display_id: d.id,
                button_x: d.width / 2. - 12.,
                button_width: 24.,
                menu_bar_bottom: d.menu_bar_height,
                display_width: d.width,
                secondary: false,
            })
        });
    if let Some(click) = anchor {
        popover::toggle(click, cx);
    }
}

/// Dev aid for screenshots/tests: `KESTREL_OPEN=popover|settings[:pane]|onboarding|hotkey:<id>` opens a surface
/// at launch without clicking the menu bar.
fn dev_open_on_launch(cx: &mut App) {
    if !DEV_HOOKS {
        return;
    }
    let Ok(what) = std::env::var("KESTREL_OPEN") else {
        return;
    };
    match what
        .split_once(':')
        .map_or((what.as_str(), None), |(a, b)| (a, Some(b)))
    {
        ("popover", _) => {
            let Some(d) = kestrel_platform::displays().into_iter().next() else {
                return;
            };
            let click = kestrel_platform::StatusClick {
                display_id: d.id,
                button_x: d.width - 260.,
                button_width: 24.,
                menu_bar_bottom: d.menu_bar_height,
                display_width: d.width,
                secondary: false,
            };
            popover::toggle(click, cx);
        }
        ("settings", pane) => {
            let pane = pane.and_then(|p| {
                ModuleRegistry::all(cx)
                    .iter()
                    .map(|m| m.id())
                    .find(|id| *id == p)
            });
            settings_window::open(
                pane.or(if what.ends_with(":general") {
                    Some("general")
                } else {
                    None
                }),
                cx,
            );
        }
        ("onboarding", _) => onboarding::open(cx),
        // The launcher (ADR-0073); `KESTREL_LAUNCHER_QUERY` pre-fills its search field.
        #[cfg(feature = "launcher")]
        ("launcher", _) => kestrel_mod_launcher::open(cx),
        ("menu", _) => {
            // After the first run-loop turn so the status item has a window.
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                cx.update(|cx| {
                    let entries = menu::entries(cx);
                    if let Some(icon) = cx.try_global::<MenuBarIcon>() {
                        icon.0.show_menu(&entries);
                    }
                });
            })
            .detach();
        }
        // `hotkey:<id>` runs a registered global shortcut, e.g. clipboard.quick_paste.
        ("hotkey", Some(id)) => {
            let run = cx
                .try_global::<hotkeys::AppHotkeys>()
                .and_then(|h| h.list.iter().find(|r| r.hotkey.id == id))
                .map(|r| r.hotkey.run.clone());
            match run {
                Some(run) => run(cx),
                None => log::warn!("KESTREL_OPEN: no hotkey {id}"),
            }
        }
        // `voice-hud[:transcribing]` and `voice-file:<wav>` are handled by the voice module.
        (s, _) if s.starts_with("voice") => {}
        _ => log::warn!("KESTREL_OPEN: unknown surface {what}"),
    }
}
