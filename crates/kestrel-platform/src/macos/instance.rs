//! Single-instance guard (review H4): an exclusive `flock` on a file in the data dir,
//! plus a distributed notification so a second launch can ask the first to show itself.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSObjectProtocol, NSString,
};
use std::os::fd::AsRawFd;
use std::ptr::NonNull;

/// Per flavour, so a dev build's second launch never pops up the installed app (ADR-0071).
const ACTIVATE: &str = if crate::flavor::IS_DEV {
    "dev.kestrel.Kestrel.dev.activate"
} else {
    "dev.kestrel.Kestrel.activate"
};

pub struct InstanceLock(#[allow(dead_code)] std::fs::File);

pub fn acquire(path: &std::path::Path) -> Result<InstanceLock, std::io::Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    // SAFETY: valid fd owned by `file`; the lock lives as long as the file stays open.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(InstanceLock(file))
}

pub fn notify_running() {
    let center = NSDistributedNotificationCenter::defaultCenter();
    // SAFETY: posting a named notification with no object/userInfo.
    unsafe {
        center.postNotificationName_object_userInfo_deliverImmediately(
            &NSString::from_str(ACTIVATE),
            None,
            None,
            true,
        )
    };
}

pub struct ActivationObserver {
    _token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

pub fn observe(tx: async_channel::Sender<()>) -> ActivationObserver {
    let center = NSDistributedNotificationCenter::defaultCenter();
    let block = RcBlock::new(move |_n: NonNull<NSNotification>| {
        let _ = tx.try_send(());
    });
    // SAFETY: the block is copied by the center; observer removed when the app exits.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(&NSString::from_str(ACTIVATE)),
            None,
            None,
            &block,
        )
    };
    ActivationObserver { _token: token }
}
