//! Right-click / Control-click menu on the menu-bar icon: the standard macOS place to
//! find Settings, Launch at Login and Quit for a menu-bar app (ADR-0055).

use gpui::App;
use kestrel_platform::{LoginItemStatus, MenuEntry};

const OPEN: u32 = 1;
const SETTINGS: u32 = 2;
const LOGIN: u32 = 3;
const QUIT: u32 = 4;
const UPDATES: u32 = 5;

pub fn entries(cx: &App) -> Vec<MenuEntry> {
    let login = crate::login_item::cached_status(cx);
    let item = |tag, title: &str, key, checked, enabled| MenuEntry::Item {
        tag,
        title: title.to_owned(),
        key,
        checked,
        enabled,
    };
    vec![
        item(
            0,
            concat!("Kestrel ", env!("CARGO_PKG_VERSION")),
            None,
            false,
            false,
        ),
        MenuEntry::Separator,
        item(OPEN, "Open Kestrel", None, false, true),
        item(SETTINGS, "Settings…", Some(","), false, true),
        item(UPDATES, "Check for Updates…", None, false, true),
        MenuEntry::Separator,
        // Disabled when not running from the signed app bundle (SMAppService needs it).
        item(
            LOGIN,
            "Launch at Login",
            None,
            login == Some(LoginItemStatus::Enabled),
            login != Some(LoginItemStatus::Unavailable),
        ),
        MenuEntry::Separator,
        item(QUIT, "Quit Kestrel", Some("q"), false, true),
    ]
}

pub fn handle(tag: u32, cx: &mut App) {
    match tag {
        OPEN => crate::toggle_popover_from_hotkey(cx),
        SETTINGS => crate::settings_window::open(None, cx),
        LOGIN => {
            crate::login_item::toggle(cx);
            crate::login_item::refresh(cx);
        }
        UPDATES => {
            crate::update::check(true, cx);
            crate::settings_window::open(Some("general"), cx);
        }
        QUIT => kestrel_module_api::shell::quit_by_user(cx),
        _ => {}
    }
}
