//! Keep Awake trigger sources (ADR-0038): NSWorkspace launch/terminate observers, a
//! libproc process-name scan, an NSOpenPanel picker and bundle lookups. Nothing here
//! runs unless a caller creates it.

use crate::AppEvent;
use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::{NSNotification, NSString, NSURL};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

/// NSWorkspace didLaunch/didTerminate observers on the main thread; removed on drop.
pub struct AppWatch {
    observers: Vec<Retained<AnyObject>>,
}

fn bundle_id_of(note: &NSNotification) -> Option<String> {
    // SAFETY: userInfo is an NSDictionary; NSWorkspaceApplicationKey maps to an
    // NSRunningApplication for these two notifications.
    unsafe {
        let info: Option<Retained<AnyObject>> = msg_send![note, userInfo];
        let app: Option<Retained<NSRunningApplication>> =
            msg_send![&*info?, objectForKey: NSWorkspaceApplicationKey];
        app?.bundleIdentifier().map(|s| s.to_string())
    }
}

impl AppWatch {
    pub fn start(events: async_channel::Sender<AppEvent>) -> Self {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: framework constants.
        let names = unsafe {
            [
                (NSWorkspaceDidLaunchApplicationNotification, true),
                (NSWorkspaceDidTerminateApplicationNotification, false),
            ]
        };
        let observers = names
            .into_iter()
            .map(|(name, launched)| {
                let tx = events.clone();
                let block = RcBlock::new(move |note: NonNull<NSNotification>| {
                    // SAFETY: AppKit passes a valid notification for the call's duration.
                    let Some(id) = bundle_id_of(unsafe { note.as_ref() }) else {
                        return;
                    };
                    let _ = tx.try_send(if launched {
                        AppEvent::Launched(id)
                    } else {
                        AppEvent::Terminated(id)
                    });
                });
                // SAFETY: nil object/queue → block runs on the posting (main) thread; the
                // centre copies the block and returns an opaque observer token.
                unsafe {
                    msg_send![&center, addObserverForName: name, object: None::<&AnyObject>,
                        queue: None::<&AnyObject>, usingBlock: &*block]
                }
            })
            .collect();
        log::info!("app trigger armed");
        Self { observers }
    }
}

impl Drop for AppWatch {
    fn drop(&mut self) {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        for obs in self.observers.drain(..) {
            // SAFETY: obs is a token returned by addObserverForName:….
            let _: () = unsafe { msg_send![&center, removeObserver: &*obs] };
        }
        log::info!("app trigger disarmed");
    }
}

/// NSWorkspaceDidWakeNotification observer (system woke from sleep); removed on drop.
pub struct WakeWatch {
    observer: Retained<AnyObject>,
}

impl WakeWatch {
    pub fn start(events: async_channel::Sender<()>) -> Self {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            let _ = events.try_send(());
        });
        // SAFETY: framework constant; nil queue → main thread; the centre copies the block.
        let observer = unsafe {
            msg_send![&center, addObserverForName: objc2_app_kit::NSWorkspaceDidWakeNotification,
                object: None::<&AnyObject>, queue: None::<&AnyObject>, usingBlock: &*block]
        };
        Self { observer }
    }
}

impl Drop for WakeWatch {
    fn drop(&mut self) {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: token returned by addObserverForName:….
        let _: () = unsafe { msg_send![&center, removeObserver: &*self.observer] };
    }
}

/// Short names (`proc_name`, max 32 bytes) of every process we can see.
pub fn process_names() -> Vec<String> {
    // SAFETY: libproc fills caller-provided buffers and returns counts/lengths.
    unsafe {
        let n = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if n <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0 as libc::pid_t; n as usize + 32];
        let bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
        let n = libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes).max(0) as usize;
        let mut buf = [0u8; 64];
        pids[..n.min(pids.len())]
            .iter()
            .filter_map(|&pid| {
                let len = libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32);
                (len > 0).then(|| String::from_utf8_lossy(&buf[..len as usize]).into_owned())
            })
            .collect()
    }
}

/// Show an NSOpenPanel; the chosen path (or `None` on cancel) arrives on the receiver.
pub fn choose_path(
    prompt: &str,
    directory: Option<&Path>,
    files: bool,
    folders: bool,
) -> async_channel::Receiver<Option<PathBuf>> {
    let (tx, rx) = async_channel::bounded(1);
    let Some(cls) = AnyClass::get(c"NSOpenPanel") else {
        let _ = tx.try_send(None);
        return rx;
    };
    // SAFETY: documented NSOpenPanel setters on a freshly created panel; the completion
    // block keeps the panel alive until it runs.
    unsafe {
        let panel: Retained<AnyObject> = msg_send![cls, openPanel];
        let _: () = msg_send![&panel, setCanChooseFiles: Bool::new(files)];
        let _: () = msg_send![&panel, setCanChooseDirectories: Bool::new(folders)];
        let _: () = msg_send![&panel, setAllowsMultipleSelection: Bool::NO];
        let _: () = msg_send![&panel, setTreatsFilePackagesAsDirectories: Bool::new(folders)];
        let _: () = msg_send![&panel, setPrompt: &*NSString::from_str(prompt)];
        if let Some(dir) = directory {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
            let _: () = msg_send![&panel, setDirectoryURL: &*url];
        }
        let keep = panel.clone();
        let block = RcBlock::new(move |response: isize| {
            const OK: isize = 1; // NSModalResponseOK
            let path = (response == OK)
                .then(|| {
                    let url: Option<Retained<NSURL>> = msg_send![&keep, URL];
                    url?.path().map(|p| PathBuf::from(p.to_string()))
                })
                .flatten();
            let _ = tx.try_send(path);
        });
        let _: () = msg_send![&panel, beginWithCompletionHandler: &*block];
    }
    rx
}

/// `CFBundleIdentifier` of the bundle at `path` (e.g. an `.app`).
pub fn bundle_id_at(path: &Path) -> Option<String> {
    let cls = AnyClass::get(c"NSBundle")?;
    let p = NSString::from_str(&path.to_string_lossy());
    // SAFETY: +bundleWithPath: returns nil for non-bundles; -bundleIdentifier is a getter.
    unsafe {
        let bundle: Option<Retained<AnyObject>> = msg_send![cls, bundleWithPath: &*p];
        let id: Option<Retained<NSString>> = msg_send![&*bundle?, bundleIdentifier];
        id.map(|s| s.to_string())
    }
}

/// Display name of an installed app ("Xcode") from its bundle id.
pub fn app_name(bundle_id: &str) -> Option<String> {
    let url = NSWorkspace::sharedWorkspace()
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
    let path = PathBuf::from(url.path()?.to_string());
    Some(path.file_stem()?.to_string_lossy().into_owned())
}
