pub mod capture;
pub mod clipboard;
pub mod dim;
mod displays;
pub mod fn_tap;
pub mod fsindex;
#[cfg(feature = "capture")]
pub mod glass;
pub mod hotkeys;
pub mod http;
pub(crate) mod imageio;
pub mod input;
pub mod instance;
pub mod keyboard;
pub mod lid;
pub mod login;
mod metrics;
pub mod overlay;
pub mod permissions;
mod power;
pub mod process;
pub mod sha256;
mod status_item;
pub mod update;
#[cfg(feature = "voice")]
pub mod voice;
pub mod watch;

pub use displays::{active_display, displays};
pub use metrics::process_sample;
pub use power::AwakeAssertion;
pub use power::{PowerSourceWatch, battery, display_sleep};
pub use status_item::StatusItem;
pub use status_item::set_active as set_status_item_active;
pub use status_item::system_accent;

pub fn data_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join("Library/Application Support")
        .join(crate::flavor::DIR_NAME)
}
