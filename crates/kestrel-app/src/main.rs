//! Kestrel — all-in-one menu-bar utility. See `docs/PLAN.md` and `docs/decisions/`.

mod commands;
mod logger;
mod modules;
mod popover;
mod settings_window;
mod telemetry;

use gpui::{ActivationPolicy, App, Global, QuitMode};
use kestrel_core::settings::Appearance;
use kestrel_module_api::{AppSettings, ModuleRegistry};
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

fn main() {
    logger::init();
    let started = Instant::now();
    gpui_platform::application()
        .with_assets(kestrel_ui::Assets)
        // A menu-bar app has no windows most of the time; never quit on last-window-close.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            // No Dock icon, no app menu (LSUIElement equivalent at runtime).
            cx.set_activation_policy(ActivationPolicy::Accessory);

            let settings = AppSettings::load(kestrel_platform::data_dir().join("settings.json"));
            let mode = theme_mode(settings.settings.appearance);
            cx.set_global(settings);
            kestrel_ui::init(mode, cx);

            let mut registry = ModuleRegistry::default();
            modules::register_all(&mut registry);
            cx.set_global(registry);
            for module in ModuleRegistry::all(cx) {
                module.init(cx);
            }

            let (clicks_tx, clicks_rx) = async_channel::unbounded();
            let icon = StatusItem::install(
                StatusItemConfig {
                    tooltip: "Kestrel",
                    icon_svg: kestrel_ui::logo_svg(),
                },
                clicks_tx,
            );
            cx.set_global(MenuBarIcon(icon));
            log::info!("status item ready {:.1?} after launch", started.elapsed());

            // Activate modules after the first run-loop turn, off the cold-start path.
            cx.spawn(async move |cx| {
                cx.update(|cx| {
                    for module in ModuleRegistry::enabled(cx) {
                        module.activate(cx);
                    }
                });
            })
            .detach();

            dev_open_on_launch(cx);

            cx.spawn(async move |cx| {
                while let Ok(click) = clicks_rx.recv().await {
                    cx.update(|cx| popover::toggle(click, cx));
                }
            })
            .detach();
        });
}

/// Dev aid for screenshots/tests: `KESTREL_OPEN=popover|settings[:pane]` opens a surface
/// at launch without clicking the menu bar.
fn dev_open_on_launch(cx: &mut App) {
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
        _ => log::warn!("KESTREL_OPEN: unknown surface {what}"),
    }
}
