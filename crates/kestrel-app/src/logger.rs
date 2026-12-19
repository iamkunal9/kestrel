//! Minimal logger for the `log` facade (ADR-0014): no extra crate.
//!
//! Writes to stderr and to `~/Library/Logs/Kestrel/kestrel.log` (a bundle launched with
//! `open` or as a login item has no visible stderr; review M11). The file is rotated to
//! `kestrel.log.1` once it passes 1 MB at startup. A panic hook records the message and
//! location to `last-panic.txt` before `panic = "abort"` ends the process; the next launch
//! logs it once and removes it. Level from `KESTREL_LOG`, default `warn`.

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

struct Logger {
    file: Option<Mutex<std::fs::File>>,
}

impl Log for Logger {
    fn enabled(&self, m: &Metadata) -> bool {
        m.level() <= log::max_level() && m.target().starts_with("kestrel")
    }
    fn log(&self, r: &Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let tag = match r.level() {
            Level::Error => "E",
            Level::Warn => "W",
            Level::Info => "I",
            Level::Debug => "D",
            Level::Trace => "T",
        };
        let line = format!("[{tag} {}] {}", r.target(), r.args());
        eprintln!("{line}");
        if let Some(f) = &self.file
            && let Ok(mut f) = f.lock()
        {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(f, "{secs} {line}");
        }
    }
    fn flush(&self) {}
}

pub fn log_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Library/Logs/Kestrel")
}

fn open_log() -> Option<std::fs::File> {
    let dir = log_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("kestrel.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&path, dir.join("kestrel.log.1"));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

pub fn init() {
    let level = std::env::var("KESTREL_LOG")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(LevelFilter::Warn);
    let logger = Box::leak(Box::new(Logger {
        file: open_log().map(Mutex::new),
    }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }

    let panic_file = log_dir().join("last-panic.txt");
    if let Ok(previous) = std::fs::read_to_string(&panic_file) {
        log::error!("previous run crashed: {}", previous.trim());
        let _ = std::fs::remove_file(&panic_file);
    }
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let msg = format!("thread '{}' {info}", thread.name().unwrap_or("?"));
        eprintln!("{msg}");
        let _ = std::fs::write(&panic_file, &msg);
        log::error!("{msg}");
    }));
}
