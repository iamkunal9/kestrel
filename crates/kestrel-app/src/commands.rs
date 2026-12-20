//! Shell-level commands that sit beside module commands in unified search.

use gpui::App;
use kestrel_module_api::{Command, ModuleRegistry};

pub fn app_commands() -> Vec<Command> {
    vec![
        Command::new("app.settings", "Open Settings", "gear", |_, cx| {
            crate::settings_window::open(None, cx)
        })
        .subtitle("⌘,")
        .keywords(&["preferences", "config"]),
        Command::new("app.reveal_data", "Reveal data folder", "text", |_, cx| {
            cx.reveal_path(&kestrel_platform::data_dir())
        })
        .subtitle("Application Support")
        .keywords(&["finder", "files"]),
        Command::new("app.quit", "Quit Kestrel", "power", |_, cx| {
            kestrel_module_api::shell::quit_by_user(cx)
        })
        .subtitle("⌘Q")
        .keywords(&["exit"]),
    ]
}

/// Every command available right now: enabled modules first, then shell commands.
pub fn all(cx: &App) -> Vec<Command> {
    let mut out: Vec<Command> = ModuleRegistry::enabled(cx)
        .iter()
        .flat_map(|m| m.commands(cx))
        .collect();
    out.extend(app_commands());
    out
}
