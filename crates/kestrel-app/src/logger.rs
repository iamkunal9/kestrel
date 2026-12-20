//! Minimal logger for the `log` facade (ADR-0014): no extra crate.
//!
//! Writes to stderr and to `~/Library/Logs/Kestrel/kestrel.log` (a bundle launched with
//! `open` or as a login item has no visible stderr; review M11). The file is created
//! owner-only (0600) and rotated to `kestrel.log.1` whenever it passes 1 MB, at startup
//! and while running (a menu-bar app runs for weeks). A panic hook records the location
//! and payload type to `last-panic.txt` before `panic = "abort"` ends the process; the
//! payload text is dropped unless it is a compile-time literal, because formatted panic
//! messages can quote clipboard text (ADR-0061). The next launch logs it once and
//! removes it. Level from `KESTREL_LOG`, default `warn`.

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::any::Any;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Rotate once the log passes this size.
const MAX_LOG: u64 = 1 << 20;

struct Logger {
    file: Option<Mutex<LogFile>>,
}

/// The open log plus its size, so rotation needs no `stat` per line.
struct LogFile {
    path: PathBuf,
    file: Option<std::fs::File>,
    len: u64,
}

impl LogFile {
    fn open(path: PathBuf) -> Option<Self> {
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
            rotate(&path);
        }
        let file = open_private(&path)?;
        let len = file.metadata().map_or(0, |m| m.len());
        Some(Self {
            path,
            file: Some(file),
            len,
        })
    }

    fn write_line(&mut self, line: &str) {
        if self.len > MAX_LOG {
            self.file = None;
            rotate(&self.path);
            self.file = open_private(&self.path);
            self.len = 0;
        }
        if let Some(f) = &mut self.file
            && writeln!(f, "{line}").is_ok()
        {
            self.len += line.len() as u64 + 1;
        }
    }
}

fn rotate(path: &Path) {
    let _ = std::fs::rename(path, path.with_extension("log.1"));
}

/// Append-open `path`, creating it 0600; an older file is tightened to 0600 too.
fn open_private(path: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .ok()?;
    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    Some(file)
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
            f.write_line(&format!("{secs} {line}"));
        }
    }
    fn flush(&self) {}
}

pub fn log_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Library/Logs")
        .join(kestrel_platform::flavor::DIR_NAME)
}

/// Create `dir` owner-only, tightening one left 0755 by an earlier version.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// One line describing a panic without its formatted message: a `String` payload can
/// quote user data (e.g. a slice panic shows the string it was slicing), so only its
/// length is kept. A `&'static str` payload is a literal from the binary and is kept.
fn describe_panic(payload: &dyn Any, location: Option<String>, thread: &str) -> String {
    let what = if let Some(s) = payload.downcast_ref::<&'static str>() {
        format!("&str: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("String, {} bytes, text redacted", s.len())
    } else {
        "non-string payload".to_owned()
    };
    format!(
        "thread '{thread}' panicked at {} ({what})",
        location.as_deref().unwrap_or("<unknown>")
    )
}

pub fn init() {
    let level = std::env::var("KESTREL_LOG")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(LevelFilter::Warn);
    let dir = log_dir();
    let file = create_private_dir(&dir)
        .ok()
        .and_then(|()| LogFile::open(dir.join("kestrel.log")));
    let logger = Box::leak(Box::new(Logger {
        file: file.map(Mutex::new),
    }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }

    let panic_file = dir.join("last-panic.txt");
    if let Ok(previous) = std::fs::read_to_string(&panic_file) {
        log::error!("previous run crashed: {}", previous.trim());
        let _ = std::fs::remove_file(&panic_file);
    }
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let msg = describe_panic(
            info.payload(),
            info.location().map(|l| l.to_string()),
            thread.name().unwrap_or("?"),
        );
        eprintln!("{msg}");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&panic_file)
        {
            let _ = f.write_all(msg.as_bytes());
        }
        log::error!("{msg}");
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_text_is_redacted_but_location_and_type_are_kept() {
        let secret: Box<dyn Any> = Box::new(String::from("hunter2 is not a char boundary"));
        let msg = describe_panic(&*secret, Some("src/a.rs:1:2".into()), "main");
        assert!(!msg.contains("hunter2"), "{msg}");
        assert!(msg.contains("src/a.rs:1:2") && msg.contains("String, 30 bytes"));
        let literal: Box<dyn Any> = Box::new("overflow when adding duration");
        let msg = describe_panic(&*literal, None, "t");
        assert!(msg.contains("&str: overflow when adding duration"), "{msg}");
        let other: Box<dyn Any> = Box::new(7_u32);
        assert!(describe_panic(&*other, None, "t").contains("non-string payload"));
    }

    #[test]
    fn log_is_private_and_rotates_while_running() {
        let dir = std::env::temp_dir().join(format!("kestrel-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        create_private_dir(&dir).unwrap();
        let path = dir.join("kestrel.log");
        let mut log = LogFile::open(path.clone()).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        let line = "x".repeat(1023);
        for _ in 0..1100 {
            log.write_line(&line);
        }
        let rotated = dir.join("kestrel.log.1");
        assert!(rotated.exists(), "no rotation while running");
        assert!(std::fs::metadata(&path).unwrap().len() < MAX_LOG);
        assert_eq!(mode(&path), 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
