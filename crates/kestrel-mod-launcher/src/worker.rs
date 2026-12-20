//! Index builds in a short-lived helper process (ADR-0073):
//! `kestrel --launcher-index <index-file> <config-json>` crawls, writes the index file
//! atomically, prints one JSON line with counts and exits. A crawl of a large home
//! folder builds ~70 MB of transient heap; in the helper it is returned to the OS when
//! the process exits, and the app only maps the finished file.

use crate::config::IndexConfig;
use crate::{Engine, SystemFs};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const FLAG: &str = "--launcher-index";
/// A crawl of a large home folder takes seconds; this only stops a helper stuck on an
/// unresponsive network volume.
const WORKER_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// The helper's one line of output. Counts and timings only, never names.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkerReport {
    pub entries: u32,
    pub crawled: usize,
    pub unreadable_dirs: u32,
    pub secs: f64,
    /// The helper's peak resident memory, for the logs.
    pub peak_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Arguments after the executable path.
pub fn worker_args(index: &Path, cfg: &IndexConfig) -> Vec<OsString> {
    vec![
        FLAG.into(),
        index.as_os_str().to_owned(),
        serde_json::to_string(cfg).unwrap_or_default().into(),
    ]
}

/// Inverse of [`worker_args`] (`args` excludes the executable path).
pub fn parse_worker_args(args: &[OsString]) -> Option<(PathBuf, IndexConfig)> {
    match args {
        [flag, index, cfg] if flag == FLAG => {
            let cfg: IndexConfig = serde_json::from_str(cfg.to_str()?).ok()?;
            Some((PathBuf::from(index), cfg))
        }
        _ => None,
    }
}

/// Call first thing in `main`: builds the index and returns the exit code when the
/// process was started with `--launcher-index`, otherwise `None` (normal launch).
pub fn worker_main_if_requested() -> Option<i32> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_none_or(|a| a != FLAG) {
        return None;
    }
    let report = match parse_worker_args(&args) {
        Some((index, cfg)) => build(&index, &cfg),
        None => WorkerReport {
            error: Some("usage: --launcher-index <index-file> <config-json>".into()),
            ..Default::default()
        },
    };
    let ok = report.error.is_none();
    let mut out = std::io::stdout();
    let _ = writeln!(
        out,
        "{}",
        serde_json::to_string(&report).unwrap_or_else(|_| "{}".into())
    );
    let _ = out.flush();
    Some(if ok { 0 } else { 1 })
}

fn build(index: &Path, cfg: &IndexConfig) -> WorkerReport {
    // Lowest CPU priority and throttled I/O: the crawl must never compete with the user.
    kestrel_platform::process::enter_background();
    if let Some(dir) = index.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // One build at a time per index file (an app restarted mid-build starts another).
    let lock = std::fs::File::create(index.with_extension("lock"));
    let _guard = lock.as_ref().ok().map(|f| f.lock());
    let result = Engine::build_file(index, &cfg.roots, &cfg.rules(), &SystemFs::default());
    let peak_bytes = kestrel_platform::process::peak_resident_bytes();
    match result {
        Ok(r) => WorkerReport {
            entries: r.entries,
            crawled: r.crawled,
            unreadable_dirs: r.unreadable_dirs,
            secs: r.secs,
            peak_bytes,
            error: None,
        },
        Err(e) => WorkerReport {
            peak_bytes,
            error: Some(format!("writing the index: {e}")),
            ..Default::default()
        },
    }
}

/// Start this executable as the index helper and wait for its report. Blocking: call
/// from a background thread.
pub fn run_worker(index: &Path, cfg: &IndexConfig) -> Result<WorkerReport, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .args(worker_args(index, cfg))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("starting the index helper: {e}"))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    // The waiter drains stdout and reaps the child, whatever happens.
    let waiter = std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_end(&mut out);
        }
        let status = child.wait();
        let _ = tx.send((out, status));
    });
    let result = match rx.recv_timeout(WORKER_TIMEOUT) {
        Ok(r) => Ok(r),
        Err(_) => {
            kestrel_platform::process::terminate(pid);
            Err(format!(
                "the index helper took longer than {} min",
                WORKER_TIMEOUT.as_secs() / 60
            ))
        }
    };
    let _ = waiter.join();
    let (out, status) = result?;
    let status = status.map_err(|e| e.to_string())?;
    let report: WorkerReport = serde_json::from_slice(&out)
        .map_err(|_| format!("the index helper stopped without a report ({status})"))?;
    match report.error.clone() {
        Some(e) => Err(e),
        None => Ok(report),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LauncherSettings, Protected};

    #[test]
    fn worker_arguments_round_trip() {
        let mut s = LauncherSettings {
            exclusions: vec!["Archive".into(), "~/Old stuff".into()],
            ..Default::default()
        };
        s.set(Protected::Desktop, true);
        s.set(Protected::IcloudDrive, true);
        let cfg = s.index_config(Path::new("/Users/u n"));
        let index = Path::new("/tmp/data dir/launcher/index.bin");
        let args = worker_args(index, &cfg);
        assert_eq!(args[0], FLAG);
        let (i, c) = parse_worker_args(&args).unwrap();
        assert_eq!(i, index);
        assert_eq!(c, cfg);
        assert_eq!(c.rules().hash(), cfg.rules().hash());
        assert!(parse_worker_args(&args[..2]).is_none());
        assert!(parse_worker_args(&["--ocr-worker".into(), "a".into(), "{}".into()]).is_none());
    }

    #[test]
    fn report_round_trips_without_names() {
        let r = WorkerReport {
            entries: 10,
            crawled: 12,
            unreadable_dirs: 1,
            secs: 0.5,
            peak_bytes: 1 << 20,
            error: None,
        };
        let line = serde_json::to_string(&r).unwrap();
        assert!(!line.contains("error"));
        assert_eq!(serde_json::from_str::<WorkerReport>(&line).unwrap(), r);
    }

    #[test]
    fn build_writes_an_index_the_engine_opens() {
        let tmp = std::env::temp_dir().join(format!("kestrel-worker-{}", std::process::id()));
        let home = tmp.join("home");
        std::fs::create_dir_all(home.join("Desktop")).unwrap();
        std::fs::create_dir_all(home.join("Projects/app")).unwrap();
        std::fs::write(home.join("Projects/app/notes.txt"), b"").unwrap();
        std::fs::write(home.join("Desktop/secret.txt"), b"").unwrap();
        let cfg = LauncherSettings::default().index_config(&home);
        let index = tmp.join("data/index.bin");
        let report = build(&index, &cfg);
        assert_eq!(report.error, None);
        assert!(report.entries >= 3);
        let (engine, reason) =
            Engine::open(&index, cfg.roots.clone(), cfg.rules(), SystemFs::default());
        assert_eq!(reason, None);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let names = |q: &str| -> Vec<String> {
            engine
                .search(q, 10, &cancel)
                .into_iter()
                .filter(|h| h.path.starts_with(&home))
                .map(|h| h.name)
                .collect()
        };
        assert_eq!(names("notes"), ["notes.txt"]);
        assert!(names("secret").is_empty(), "Desktop is off by default");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
