mod displays;
mod metrics;
mod power;
mod status_item;

pub use displays::displays;
pub use metrics::process_sample;
pub use power::AwakeAssertion;
pub use status_item::StatusItem;

pub fn data_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join("Library/Application Support/Kestrel")
}
