//! Minimal stderr logger for the `log` facade (ADR-0014): no extra crate.
//! Level from `KESTREL_LOG` (error|warn|info|debug|trace), default `warn`.

use log::{Level, LevelFilter, Log, Metadata, Record};

struct Stderr;

impl Log for Stderr {
    fn enabled(&self, m: &Metadata) -> bool {
        m.level() <= log::max_level() && m.target().starts_with("kestrel")
    }
    fn log(&self, r: &Record) {
        if self.enabled(r.metadata()) {
            let tag = match r.level() {
                Level::Error => "E",
                Level::Warn => "W",
                Level::Info => "I",
                Level::Debug => "D",
                Level::Trace => "T",
            };
            eprintln!("[{tag} {}] {}", r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

pub fn init() {
    let level = std::env::var("KESTREL_LOG")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(LevelFilter::Warn);
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(level);
    }
}
