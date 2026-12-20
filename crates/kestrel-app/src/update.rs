//! Signed self-update (ADR-0064).
//!
//! Check: fetch `latest.json` + `latest.json.sig` from GitHub Releases, verify the ECDSA
//! P-256 signature with the key compiled into the app, parse, compare versions.
//! Install (only when the user clicks): download the zip, check its size and SHA-256
//! from the signed manifest, unpack with `ditto`, require the same bundle version and a
//! valid code signature that meets the running app's designated requirement (same
//! identifier and signing certificate), then swap it with the running bundle atomically
//! and relaunch. Any failed step leaves the installed app untouched.

use gpui::{
    App, AppContext, Global, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder,
};
use kestrel_core::update::{MAX_ARCHIVE_BYTES, Manifest};
use kestrel_module_api::{settings_ref, update_settings};
use kestrel_platform::net::{HttpRequest, http_send, http_stream, sha256_file};
use kestrel_platform::update as os;
use kestrel_ui::components::{ButtonKind, button, checkbox, list_row, muted};
use kestrel_ui::theme::{HAIRLINE, space};
use kestrel_ui::{Theme, Typography};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Compiled-in signing key (scripts/update-key.sh); X9.63 uncompressed P-256 point.
const PUBLIC_KEY: &[u8; 65] = include_bytes!("../assets/update-public-key.bin");

/// Where `latest.json` lives. A build can point elsewhere with `KESTREL_UPDATE_FEED`
/// at compile time (local end-to-end tests); it is never read at run time.
const FEED: &str = match option_env!("KESTREL_UPDATE_FEED") {
    Some(url) => url,
    None => "https://github.com/iamkunal9/kestrel/releases/latest/download/latest.json",
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// First automatic check waits this long after launch (keeps cold start quiet).
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(90);
const MAX_MANIFEST_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    Available(Manifest),
    Installing(Manifest),
    Failed(String),
}

struct Updater {
    phase: Phase,
    schedule: Option<Task<()>>,
    work: Option<Task<()>>,
}

impl Global for Updater {}

fn state(cx: &mut App) -> &mut Updater {
    if !cx.has_global::<Updater>() {
        cx.set_global(Updater {
            phase: Phase::Idle,
            schedule: None,
            work: None,
        });
    }
    cx.global_mut::<Updater>()
}

fn set_phase(phase: Phase, cx: &mut App) {
    state(cx).phase = phase;
    cx.refresh_windows();
}

pub fn phase(cx: &App) -> Phase {
    cx.try_global::<Updater>()
        .map_or(Phase::Idle, |u| u.phase.clone())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// (Re)start the daily background check per the setting. Call at launch and whenever
/// the setting changes.
const DEV_NOTE: &str = "Dev builds don't update themselves; the installed Kestrel does";

pub fn schedule(cx: &mut App) {
    // QA hook: check at launch and install whatever is found (end-to-end update test).
    if crate::DEV_HOOKS && std::env::var_os("KESTREL_UPDATE_NOW").is_some() {
        check(true, cx);
    }
    let enabled = settings_ref(cx).is_none_or(|s| s.check_for_updates);
    if !enabled || !updatable() {
        // Bare binaries (cargo run) have nothing to replace; dev builds never update.
        state(cx).schedule = None;
        return;
    }
    let last = settings_ref(cx).map_or(0, |s| s.last_update_check);
    let due_in = Duration::from_secs((last + CHECK_EVERY.as_secs()).saturating_sub(now_secs()));
    let mut delay = due_in.max(FIRST_CHECK_DELAY);
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(delay).await;
            cx.update(|cx| check(false, cx));
            delay = CHECK_EVERY;
        }
    });
    state(cx).schedule = Some(task);
}

/// Look for an update. `user`: started from a button or menu, so failures are shown;
/// background checks fail quietly (logged).
/// A bundle with the official identity. Dev builds ("Kestrel Dev", ADR-0071) are signed
/// differently, so a release could never pass the same-signer check anyway.
fn updatable() -> bool {
    !kestrel_platform::flavor::IS_DEV && os::running_bundle().is_some()
}

pub fn check(user: bool, cx: &mut App) {
    if matches!(phase(cx), Phase::Checking | Phase::Installing(_)) {
        return;
    }
    if kestrel_platform::flavor::IS_DEV {
        if user {
            set_phase(Phase::Failed(DEV_NOTE.into()), cx);
        }
        return;
    }
    if user {
        set_phase(Phase::Checking, cx);
    }
    let task = cx.spawn(async move |cx| {
        let result = cx.background_spawn(async { fetch_manifest() }).await;
        cx.update(|cx| {
            state(cx).work = None;
            match result {
                Ok(m) => {
                    update_settings(cx, |s| s.last_update_check = now_secs());
                    if m.is_newer_than(CURRENT) {
                        log::info!("update: {} available (running {CURRENT})", m.version);
                        set_phase(Phase::Available(m), cx);
                        if crate::DEV_HOOKS && std::env::var_os("KESTREL_UPDATE_NOW").is_some() {
                            install(cx);
                        }
                    } else {
                        set_phase(Phase::UpToDate, cx);
                    }
                }
                Err(e) => {
                    log::warn!("update check failed: {e}");
                    // A background failure keeps an already found update visible.
                    if user || matches!(phase(cx), Phase::Checking) {
                        set_phase(Phase::Failed(e), cx);
                    }
                }
            }
        });
    });
    state(cx).work = Some(task);
}

fn get(url: &str, timeout: Duration) -> Result<Vec<u8>, String> {
    let resp = http_send(
        &HttpRequest {
            method: "GET",
            url: url.to_owned(),
            headers: vec![("Accept".into(), "application/octet-stream".into())],
            body: Vec::new(),
            timeout,
            follow_redirects: true, // releases/latest/download redirects to the CDN
        },
        None,
        None,
    )
    .map_err(|e| e.to_string())?;
    match resp.status {
        200 if resp.body.len() <= MAX_MANIFEST_BYTES => Ok(resp.body),
        200 => Err("update manifest is too large".into()),
        404 => Err("no release published yet".into()),
        s => Err(format!("update server answered HTTP {s}")),
    }
}

fn fetch_manifest() -> Result<Manifest, String> {
    let timeout = Duration::from_secs(20);
    let body = get(FEED, timeout)?;
    let sig = get(&format!("{FEED}.sig"), timeout)?;
    if !os::verify_signature(PUBLIC_KEY, &body, &sig) {
        return Err("update manifest signature is invalid".into());
    }
    Manifest::parse(&body).map_err(|e| e.to_string())
}

/// Download, verify and install the available update, then relaunch.
pub fn install(cx: &mut App) {
    let Phase::Available(manifest) = phase(cx) else {
        return;
    };
    let Some(app) = os::running_bundle() else {
        set_phase(
            Phase::Failed("Only the Kestrel.app bundle can update itself".into()),
            cx,
        );
        return;
    };
    set_phase(Phase::Installing(manifest.clone()), cx);
    let task = cx.spawn(async move |cx| {
        let m = manifest.clone();
        let target = app.clone();
        let result = cx
            .background_spawn(async move { download_and_swap(&m, &target) })
            .await;
        cx.update(|cx| {
            state(cx).work = None;
            match result.and_then(|()| os::relaunch_after_exit(&app).map_err(|e| e.0)) {
                Ok(()) => {
                    log::info!("update: installed {}, relaunching", manifest.version);
                    cx.quit();
                }
                Err(e) => {
                    log::warn!("update install failed: {e}");
                    set_phase(Phase::Failed(e), cx);
                }
            }
        });
    });
    state(cx).work = Some(task);
}

fn work_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Library/Caches")
        .join(kestrel_platform::flavor::DIR_NAME)
        .join("update")
}

fn download_and_swap(m: &Manifest, app: &Path) -> Result<(), String> {
    let parent = app
        .parent()
        .ok_or("the app has no parent folder")?
        .to_path_buf();
    if !os::writable(&parent) {
        return Err(format!(
            "Can't write to {}; move Kestrel to Applications and try again",
            parent.display()
        ));
    }
    let dir = work_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let result = stage_and_swap(m, app, &parent, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn stage_and_swap(m: &Manifest, app: &Path, parent: &Path, dir: &Path) -> Result<(), String> {
    // 1. Download, never more than the signed size.
    let zip = dir.join("update.zip");
    download(m, &zip)?;
    let size = std::fs::metadata(&zip).map_err(|e| e.to_string())?.len();
    if size != m.size {
        return Err(format!("download is {size} bytes, expected {}", m.size));
    }
    if sha256_file(&zip).map_err(|e| e.0)? != m.digest() {
        return Err("downloaded update does not match its signed checksum".into());
    }

    // 2. Unpack and check the bundle before it goes anywhere near the installed app.
    let unpacked = dir.join("unpacked");
    run(
        "/usr/bin/ditto",
        &[
            "-x".as_ref(),
            "-k".as_ref(),
            zip.as_os_str(),
            unpacked.as_os_str(),
        ],
    )?;
    let new_app = unpacked.join(app.file_name().ok_or("bad app path")?);
    let meta = std::fs::symlink_metadata(&new_app)
        .map_err(|_| "the update archive does not contain Kestrel.app".to_string())?;
    if !meta.is_dir() {
        return Err("the update archive does not contain Kestrel.app".into());
    }
    let version = bundle_version(&new_app)?;
    if version != m.version {
        return Err(format!(
            "update bundle is version {version}, manifest says {}",
            m.version
        ));
    }
    os::check_same_signer(&new_app).map_err(|e| e.0)?;

    // 3. Copy next to the installed app (same volume, so the swap is one rename), check
    //    again, swap, delete the old copy.
    let staged = parent.join(format!(".Kestrel-update-{}.app", std::process::id()));
    let _ = std::fs::remove_dir_all(&staged);
    run("/usr/bin/ditto", &[new_app.as_os_str(), staged.as_os_str()])?;
    if let Err(e) = os::check_same_signer(&staged) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e.0);
    }
    if let Err(e) = os::swap(&staged, app) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e.0);
    }
    // `staged` now holds the old version; this process keeps running from open files.
    if let Err(e) = std::fs::remove_dir_all(&staged) {
        log::warn!("update: could not remove the old version: {e}");
    }
    Ok(())
}

fn download(m: &Manifest, to: &Path) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let limit = m.size.min(MAX_ARCHIVE_BYTES);
    let mut written: u64 = 0;
    let mut failure: Option<String> = None;
    let status = http_stream(
        &HttpRequest {
            method: "GET",
            url: m.url.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(30),
            follow_redirects: true,
        },
        Duration::from_secs(30),
        None,
        &mut |status, bytes| {
            if status != 200 {
                return false;
            }
            written += bytes.len() as u64;
            if written > limit {
                failure = Some("download is larger than the signed size".into());
                return false;
            }
            if let Err(e) = file.write_all(bytes) {
                failure = Some(e.to_string());
                return false;
            }
            true
        },
    )
    .map_err(|e| e.0)?;
    if let Some(f) = failure {
        return Err(f);
    }
    if status != 200 {
        return Err(format!("download answered HTTP {status}"));
    }
    file.sync_all().map_err(|e| e.to_string())
}

fn run(tool: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let out = std::process::Command::new(tool)
        .args(args)
        .output()
        .map_err(|e| format!("{tool}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{tool} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn bundle_version(app: &Path) -> Result<String, String> {
    let plist = app.join("Contents/Info.plist");
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(&plist)
        .output()
        .map_err(|e| format!("plutil: {e}"))?;
    if !out.status.success() {
        return Err("update bundle has no version".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Short status line for Settings.
pub fn status_text(cx: &App) -> String {
    match phase(cx) {
        Phase::Idle => {
            let last = settings_ref(cx).map_or(0, |s| s.last_update_check);
            if last == 0 {
                format!("Version {CURRENT}")
            } else {
                let age = kestrel_core::format::relative_age(
                    UNIX_EPOCH + Duration::from_secs(last),
                    SystemTime::now(),
                );
                let age = if age == "now" {
                    "just now".into()
                } else {
                    format!("{age} ago")
                };
                format!("Version {CURRENT} · checked {age}")
            }
        }
        Phase::Checking => "Checking for updates…".into(),
        Phase::UpToDate => format!("Version {CURRENT} is the latest"),
        Phase::Available(m) => format!("Version {} is available", m.version),
        Phase::Installing(m) => format!("Installing {}…", m.version),
        Phase::Failed(e) => e,
    }
}

// ------------------------------------------------------------------ UI

/// Action button for the current phase: (id, label, enabled).
fn action(cx: &App) -> Option<(&'static str, &'static str, bool)> {
    os::running_bundle()?;
    Some(match phase(cx) {
        Phase::Available(_) => ("update-install", "Install & Relaunch", true),
        Phase::Installing(_) => ("update-install", "Installing…", false),
        Phase::Checking => ("update-check", "Checking…", false),
        _ => ("update-check", "Check Now", true),
    })
}

fn on_action(id: &str, cx: &mut App) {
    if id == "update-install" {
        install(cx);
    } else {
        check(true, cx);
    }
}

/// "Check for updates automatically" row in Settings › General.
pub fn settings_row(t: &Theme, cx: &App) -> impl IntoElement + use<> {
    let c = t.colors;
    let enabled = settings_ref(cx).is_none_or(|s| s.check_for_updates);
    let bundled = updatable();
    let failed = matches!(phase(cx), Phase::Failed(_));
    let note = if bundled {
        status_text(cx)
    } else if kestrel_platform::flavor::IS_DEV {
        DEV_NOTE.into()
    } else {
        "Only the Kestrel.app bundle can update itself (scripts/bundle.sh)".into()
    };
    div()
        .id("toggle-updates")
        .when(bundled, |d| {
            d.cursor_pointer().on_click(|_, _, cx| {
                update_settings(cx, |s| s.check_for_updates = !s.check_for_updates);
                schedule(cx);
            })
        })
        .child(
            list_row(t, false)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .t_body_md()
                                .text_color(c.on_surface)
                                .child("Check for updates automatically"),
                        )
                        .child(if failed {
                            div()
                                .t_body_sm()
                                .text_color(c.error)
                                .child(note)
                                .into_any_element()
                        } else {
                            muted(t, note).into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .children(action(cx).map(|(id, label, usable)| {
                            let kind = if id == "update-install" {
                                ButtonKind::Primary
                            } else {
                                ButtonKind::Secondary
                            };
                            button(t, id, label, kind)
                                .when(!usable, |b| b.opacity(0.6))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    if usable {
                                        on_action(id, cx);
                                    }
                                })
                        }))
                        .child(checkbox(t, enabled && bundled, bundled)),
                ),
        )
}

/// Slim "update available" strip under the popover header; nothing otherwise.
pub fn popover_banner(t: &Theme, cx: &App) -> Option<impl IntoElement + use<>> {
    let (version, installing) = match phase(cx) {
        Phase::Available(m) => (m.version, false),
        Phase::Installing(m) => (m.version, true),
        _ => return None,
    };
    let c = t.colors;
    Some(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .bg(c.surface_container)
            .border_b(HAIRLINE)
            .border_color(c.outline_variant)
            .child(
                div()
                    .t_body_md()
                    .text_color(c.on_surface)
                    .child(format!("Kestrel {version} is available")),
            )
            .child(
                button(
                    t,
                    "popover-update",
                    if installing {
                        "Installing…"
                    } else {
                        "Install & Relaunch"
                    },
                    ButtonKind::Primary,
                )
                .when(installing, |b| b.opacity(0.6))
                .on_click(move |_, _, cx| {
                    if !installing {
                        install(cx);
                    }
                }),
            ),
    )
}
