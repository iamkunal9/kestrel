//! Launcher file index: OS layer (ADR-0072).
//!
//! - `walk` / `list_dir`: `getattrlistbulk(2)` (name, type, device, mtime, flags in one
//!   call per few entries, no per-file `stat`), multi-threaded over a shared work stack.
//! - `FsWatch`: one FSEvents stream delivered on a private serial dispatch queue (no run
//!   loop, no polling).
//! - `list_apps`, `open`, `reveal`, `icon_png`: Foundation / AppKit via `msg_send`.
//!
//! PRIVACY: nothing in this file logs a path or a file name.

use super::imageio::CFRelease;
use crate::PlatformError;
use crate::fsindex::{AppInfo, Decide, EntryKind, FsEvent, NO_PARENT, Visit, Walk, WalkEntry};
use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use objc2::msg_send;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_app_kit::{NSCompositingOperation, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSRect, NSSize, NSString, NSURL};
use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

// ---------------------------------------------------------------------------------------
// getattrlistbulk walker
// ---------------------------------------------------------------------------------------

/// `<sys/attr.h>`; not exported by the libc crate.
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
/// `<sys/stat.h>` `st_flags`: a firmlink (`/Users`, `/Applications`, … on the sealed
/// system volume pointing into the data volume). Crossing one is allowed even when the
/// device differs (it does on macOS 11–14).
const SF_FIRMLINK: u32 = 0x0080_0000;
/// `st_flags`: contents live in the cloud; reading them would trigger a download.
const SF_DATALESS: u32 = 0x4000_0000;
/// `<sys/vnode.h>` `enum vtype`.
const VDIR: u32 = 2;
const VLNK: u32 = 5;
/// Per-worker result buffer; holds a few thousand entries per syscall.
const WALK_BUF: usize = 256 * 1024;
const LIST_BUF: usize = 64 * 1024;

/// Directory extensions treated as opaque packages (indexed as one `Bundle` item).
const PACKAGE_EXTS: &[&str] = &[
    "app",
    "appex",
    "bundle",
    "framework",
    "kext",
    "plugin",
    "photoslibrary",
    "xcodeproj",
    "xcworkspace",
    "playground",
    "rtfd",
    "pages",
    "numbers",
    "key",
    "prefpane",
    "qlgenerator",
    "mdimporter",
    "saver",
    "xpc",
];

fn is_package(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && PACKAGE_EXTS.iter().any(|p| p.eq_ignore_ascii_case(ext))
    })
}

fn dir_kind(name: &str) -> EntryKind {
    if is_package(name) {
        EntryKind::Bundle
    } else {
        EntryKind::Dir
    }
}

fn saturating_secs(secs: i64) -> u32 {
    secs.clamp(0, i64::from(u32::MAX)) as u32
}

/// One child returned by `getattrlistbulk`.
struct RawEntry<'a> {
    name: &'a [u8],
    objtype: u32,
    dev: i32,
    mtime: u32,
    flags: u32,
}

struct Fd(libc::c_int);
impl Drop for Fd {
    fn drop(&mut self) {
        // SAFETY: we own this descriptor and close it exactly once.
        unsafe { libc::close(self.0) };
    }
}

fn read_u32(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(buf.get(at..at + 4)?.try_into().ok()?))
}

fn read_i64(buf: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_ne_bytes(buf.get(at..at + 8)?.try_into().ok()?))
}

/// Parse one packed record (`buf` = the record, starting with its length field).
/// Attributes appear in bit order, except `ATTR_CMN_ERROR`, which comes right after the
/// returned-attributes set (getattrlistbulk(2)).
fn parse_record(rec: &[u8]) -> Option<RawEntry<'_>> {
    let returned = read_u32(rec, 4)?; // attribute_set_t.commonattr
    let mut p = 4 + size_of::<libc::attribute_set_t>();
    if returned & ATTR_CMN_ERROR != 0 {
        if read_u32(rec, p)? != 0 {
            return None;
        }
        p += 4;
    }
    if returned & libc::ATTR_CMN_NAME == 0 {
        return None;
    }
    let off = i32::from_ne_bytes(rec.get(p..p + 4)?.try_into().ok()?);
    let len = read_u32(rec, p + 4)? as usize; // includes the NUL
    let start = usize::try_from(p as i64 + i64::from(off)).ok()?;
    let name = rec.get(start..start + len.saturating_sub(1))?;
    p += size_of::<libc::attrreference_t>();
    let mut e = RawEntry {
        name,
        objtype: 0,
        dev: 0,
        mtime: 0,
        flags: 0,
    };
    if returned & libc::ATTR_CMN_DEVID != 0 {
        e.dev = read_u32(rec, p)? as i32;
        p += 4;
    }
    if returned & libc::ATTR_CMN_OBJTYPE != 0 {
        e.objtype = read_u32(rec, p)?;
        p += 4;
    }
    if returned & libc::ATTR_CMN_MODTIME != 0 {
        e.mtime = saturating_secs(read_i64(rec, p)?);
        p += size_of::<libc::timespec>();
    }
    if returned & libc::ATTR_CMN_FLAGS != 0 {
        e.flags = read_u32(rec, p)?;
    }
    (!e.name.is_empty()).then_some(e)
}

/// Read every child of `path` with `getattrlistbulk`, calling `f` for each. Entries
/// delivered before an error stay delivered. Does not follow a symlinked `path`.
fn scan_dir(path: &CStr, buf: &mut [u8], mut f: impl FnMut(RawEntry<'_>)) -> std::io::Result<()> {
    // SAFETY: `path` is NUL-terminated; open(2) does not retain it.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fd = Fd(fd);
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS
            | libc::ATTR_CMN_NAME
            | ATTR_CMN_ERROR
            | libc::ATTR_CMN_DEVID
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME
            | libc::ATTR_CMN_FLAGS,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    loop {
        // SAFETY: valid directory fd, a live attrlist and a writable buffer of the
        // stated length; the kernel writes at most `buf.len()` bytes.
        let n = unsafe {
            libc::getattrlistbulk(
                fd.0,
                (&raw mut attrs).cast(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
            )
        };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if n == 0 {
            return Ok(());
        }
        let mut at = 0usize;
        for _ in 0..n {
            let Some(len) = read_u32(buf, at).map(|l| l as usize) else {
                break;
            };
            if len == 0 || at + len > buf.len() {
                break;
            }
            if let Some(e) = parse_record(&buf[at..at + len]) {
                f(e);
            }
            at += len;
        }
    }
}

fn cpath(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// `lstat` → (dev, kind, mtime).
fn lstat(path: &Path) -> Option<(i32, EntryKind, u32)> {
    let c = cpath(path)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: NUL-terminated path and a properly sized out-buffer.
    if unsafe { libc::lstat(c.as_ptr(), st.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: lstat succeeded, so the struct is initialised.
    let st = unsafe { st.assume_init() };
    let kind = match st.st_mode & libc::S_IFMT {
        libc::S_IFDIR => EntryKind::Dir,
        libc::S_IFLNK => EntryKind::Symlink,
        _ => EntryKind::File,
    };
    Some((st.st_dev, kind, saturating_secs(st.st_mtime)))
}

struct Item {
    path: PathBuf,
    idx: u32,
    depth: u32,
    dev: i32,
}

struct QueueState {
    items: Vec<Item>,
    active: usize,
}

/// Shared LIFO work stack (depth-first keeps it small) with idle detection.
struct Queue {
    state: Mutex<QueueState>,
    cv: Condvar,
}

impl Queue {
    fn pop(&self, cancel: &AtomicBool) -> Option<Item> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.load(Ordering::Relaxed) {
                self.cv.notify_all();
                return None;
            }
            if let Some(item) = s.items.pop() {
                s.active += 1;
                return Some(item);
            }
            if s.active == 0 {
                self.cv.notify_all();
                return None;
            }
            s = self.cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Finish one item, queueing its subdirectories.
    fn done(&self, children: Vec<Item>, cancel: &AtomicBool) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.active -= 1;
        let added = children.len();
        s.items.extend(children);
        if (s.active == 0 && s.items.is_empty()) || cancel.load(Ordering::Relaxed) || added > 1 {
            self.cv.notify_all();
        } else if added == 1 {
            self.cv.notify_one();
        }
    }
}

struct Walker<'a> {
    decide: &'a Decide,
    cancel: &'a AtomicBool,
    queue: Queue,
    entries: Mutex<Vec<WalkEntry>>,
    errors: AtomicU32,
}

impl Walker<'_> {
    fn run(&self) {
        let mut buf = vec![0u8; WALK_BUF];
        while let Some(item) = self.queue.pop(self.cancel) {
            let children = self.visit(&item, &mut buf);
            self.queue.done(children, self.cancel);
        }
    }

    /// Scan one directory: index its children under one lock, return subdirs to queue.
    fn visit(&self, item: &Item, buf: &mut [u8]) -> Vec<Item> {
        let Some(c) = cpath(&item.path) else {
            self.errors.fetch_add(1, Ordering::Relaxed);
            return Vec::new();
        };
        let in_system = item.path == Path::new("/System");
        let depth = item.depth + 1;
        let mut batch = Vec::new();
        // (position in batch, full path, device)
        let mut subdirs: Vec<(usize, PathBuf, i32)> = Vec::new();
        let res = scan_dir(&c, buf, |e| {
            let name = String::from_utf8_lossy(e.name).into_owned();
            let kind = match e.objtype {
                VDIR => {
                    // The data volume is already reachable through the firmlinks; on
                    // macOS 27 it even shares `/`'s st_dev, so skip it by path.
                    if in_system && name == "Volumes" {
                        return;
                    }
                    let full = item.path.join(&name);
                    match (self.decide)(&name, &full, depth) {
                        Visit::Skip => return,
                        Visit::Leaf => dir_kind(&name),
                        Visit::Descend => {
                            let other_device = e.dev != item.dev && e.flags & SF_FIRMLINK == 0;
                            if !other_device && e.flags & SF_DATALESS == 0 {
                                subdirs.push((batch.len(), full, e.dev));
                            }
                            EntryKind::Dir
                        }
                    }
                }
                VLNK => EntryKind::Symlink,
                _ => EntryKind::File,
            };
            batch.push(WalkEntry {
                parent: item.idx,
                name,
                kind,
                mtime: e.mtime,
            });
        });
        if res.is_err() {
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
        if batch.is_empty() {
            return Vec::new();
        }
        let base = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let base = entries.len() as u32;
            entries.append(&mut batch);
            base
        };
        subdirs
            .into_iter()
            .map(|(i, path, dev)| Item {
                path,
                idx: base + i as u32,
                depth,
                dev,
            })
            .collect()
    }
}

/// See [`crate::fsindex::walk`]. `decide` gets `depth == 1` for a root's direct children.
/// Directories on another device (except firmlinks), dataless (cloud-only) directories
/// and `/System/Volumes` are never entered; the first two are still indexed as items.
pub fn walk(roots: &[PathBuf], threads: usize, decide: &Decide, cancel: &AtomicBool) -> Walk {
    let mut entries = Vec::new();
    let mut items = Vec::new();
    let mut errors = 0;
    for root in roots {
        let Some((dev, kind, mtime)) = lstat(root) else {
            errors += 1;
            continue;
        };
        if kind == EntryKind::Dir {
            items.push(Item {
                path: root.clone(),
                idx: entries.len() as u32,
                depth: 0,
                dev,
            });
        }
        entries.push(WalkEntry {
            parent: NO_PARENT,
            name: root.to_string_lossy().into_owned(),
            kind,
            mtime,
        });
    }
    let walker = Walker {
        decide,
        cancel,
        queue: Queue {
            state: Mutex::new(QueueState { items, active: 0 }),
            cv: Condvar::new(),
        },
        entries: Mutex::new(entries),
        errors: AtomicU32::new(errors),
    };
    std::thread::scope(|s| {
        for _ in 1..threads.max(1) {
            s.spawn(|| walker.run());
        }
        walker.run();
    });
    Walk {
        entries: walker
            .entries
            .into_inner()
            .unwrap_or_else(|e| e.into_inner()),
        errors: walker.errors.into_inner(),
    }
}

/// See [`crate::fsindex::list_dir`]. Package directories are reported as `Bundle`.
pub fn list_dir(dir: &Path) -> std::io::Result<Vec<(String, EntryKind, u32)>> {
    let c = cpath(dir).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let mut buf = vec![0u8; LIST_BUF];
    let mut out = Vec::new();
    scan_dir(&c, &mut buf, |e| {
        let name = String::from_utf8_lossy(e.name).into_owned();
        let kind = match e.objtype {
            VDIR => dir_kind(&name),
            VLNK => EntryKind::Symlink,
            _ => EntryKind::File,
        };
        out.push((name, kind, e.mtime));
    })?;
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// FSEvents
// ---------------------------------------------------------------------------------------

#[repr(C)]
struct FSEventStreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type FSEventStreamCallback = unsafe extern "C" fn(
    stream: *const c_void,
    info: *mut c_void,
    num_events: usize,
    event_paths: *mut c_void,
    event_flags: *const u32,
    event_ids: *const u64,
);

const SINCE_NOW: u64 = u64::MAX; // kFSEventStreamEventIdSinceNow
const CREATE_WATCH_ROOT: u32 = 0x04;
const CREATE_FULL_HISTORY: u32 = 0x80; // macOS 10.15+
const EV_MUST_SCAN_SUBDIRS: u32 = 0x01;
const EV_USER_DROPPED: u32 = 0x02;
const EV_KERNEL_DROPPED: u32 = 0x04;
const EV_IDS_WRAPPED: u32 = 0x08;
const EV_HISTORY_DONE: u32 = 0x10;
const EV_ROOT_CHANGED: u32 = 0x20;
const QOS_CLASS_UTILITY: u32 = 0x11;
/// `FSEventStreamSetExclusionPaths` limit.
const MAX_EXCLUSIONS: usize = 8;

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: FSEventStreamCallback,
        context: *const FSEventStreamContext,
        paths: *const c_void,
        since_when: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamSetExclusionPaths(stream: *mut c_void, paths: *const c_void) -> u8;
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
    fn FSEventStreamFlushAsync(stream: *mut c_void) -> u64;
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(dev: libc::dev_t) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateString(allocator: *const c_void, uuid: *const c_void) -> CFStringRef;
}

// libdispatch (part of libSystem).
unsafe extern "C" {
    fn dispatch_queue_attr_make_with_qos_class(
        attr: *const c_void,
        qos: u32,
        relative_priority: libc::c_int,
    ) -> *const c_void;
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_sync_f(
        queue: *mut c_void,
        ctx: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
    fn dispatch_release(object: *mut c_void);
}

/// State the callback reaches through the stream's `info` pointer.
struct StreamCtx {
    events: async_channel::Sender<FsEvent>,
    last: AtomicU64,
}

fn map_event(path: &[u8], flags: u32) -> FsEvent {
    if flags & (EV_USER_DROPPED | EV_KERNEL_DROPPED | EV_IDS_WRAPPED | EV_ROOT_CHANGED) != 0 {
        return FsEvent::RescanAll;
    }
    if flags & EV_HISTORY_DONE != 0 {
        return FsEvent::HistoryDone;
    }
    let trimmed = match path {
        [rest @ .., b'/'] if !rest.is_empty() => rest,
        p => p,
    };
    FsEvent::Changed {
        dir: PathBuf::from(OsStr::from_bytes(trimmed)),
        subtree: flags & EV_MUST_SCAN_SUBDIRS != 0,
    }
}

unsafe extern "C" fn on_events(
    _stream: *const c_void,
    info: *mut c_void,
    num_events: usize,
    event_paths: *mut c_void,
    event_flags: *const u32,
    event_ids: *const u64,
) {
    // SAFETY: `info` is the StreamCtx we boxed in `start`; it outlives the stream (freed
    // in Drop after invalidation and a queue barrier). Without UseCFTypes, `event_paths`
    // is a `char **` and all three arrays hold `num_events` items.
    unsafe {
        let ctx = &*info.cast::<StreamCtx>();
        let paths = event_paths.cast::<*const c_char>();
        for i in 0..num_events {
            let flags = *event_flags.add(i);
            let id = *event_ids.add(i);
            let path = CStr::from_ptr(*paths.add(i)).to_bytes();
            let _ = ctx.events.try_send(map_event(path, flags));
            ctx.last.fetch_max(id, Ordering::Relaxed);
        }
    }
}

unsafe extern "C" fn noop(_: *mut c_void) {}

pub struct FsWatch {
    stream: *mut c_void,
    queue: *mut c_void,
    ctx: *mut StreamCtx,
}

// SAFETY: the stream and queue are only touched through FSEvents / libdispatch calls,
// which are thread-safe; the context is shared via atomics and a thread-safe sender.
unsafe impl Send for FsWatch {}
// SAFETY: `&self` methods only call FSEventStreamFlushAsync and read an atomic.
unsafe impl Sync for FsWatch {}

impl FsWatch {
    pub fn start(
        paths: &[PathBuf],
        exclude: &[PathBuf],
        since: Option<u64>,
        latency: Duration,
        events: async_channel::Sender<FsEvent>,
    ) -> Result<Self, PlatformError> {
        if paths.is_empty() {
            return Err(PlatformError("no paths to watch".into()));
        }
        let cf: Vec<CFString> = paths
            .iter()
            .map(|p| CFString::new(&p.to_string_lossy()))
            .collect();
        let array = CFArray::from_CFTypes(&cf);
        let ctx = Box::into_raw(Box::new(StreamCtx {
            events,
            last: AtomicU64::new(since.unwrap_or_else(current_event_id)),
        }));
        let context = FSEventStreamContext {
            version: 0,
            info: ctx.cast(),
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        // SAFETY: valid callback, context (copied by FSEvents) and CFArrays of CFStrings
        // (FSEvents copies the exclusion array; it is set before the stream starts, as
        // documented); `ctx` stays alive until Drop. On failure we tear down what was
        // created.
        unsafe {
            let stream = FSEventStreamCreate(
                std::ptr::null(),
                on_events,
                &context,
                array.as_concrete_TypeRef().cast(),
                since.unwrap_or(SINCE_NOW),
                latency.as_secs_f64(),
                CREATE_WATCH_ROOT | CREATE_FULL_HISTORY,
            );
            if stream.is_null() {
                drop(Box::from_raw(ctx));
                return Err(PlatformError("FSEventStreamCreate failed".into()));
            }
            if !exclude.is_empty() {
                // FSEvents accepts at most 8 exclusion paths.
                let ex: Vec<CFString> = exclude
                    .iter()
                    .take(MAX_EXCLUSIONS)
                    .map(|p| CFString::new(&p.to_string_lossy()))
                    .collect();
                let ex = CFArray::from_CFTypes(&ex);
                if FSEventStreamSetExclusionPaths(stream, ex.as_concrete_TypeRef().cast()) == 0 {
                    log::debug!("FSEventStreamSetExclusionPaths refused the exclusions");
                }
            }
            let attr =
                dispatch_queue_attr_make_with_qos_class(std::ptr::null(), QOS_CLASS_UTILITY, 0);
            let queue = dispatch_queue_create(c"dev.kestrel.fsindex".as_ptr(), attr);
            FSEventStreamSetDispatchQueue(stream, queue);
            let watch = Self { stream, queue, ctx };
            if FSEventStreamStart(stream) == 0 {
                drop(watch); // Stop on a never-started stream is harmless.
                return Err(PlatformError("FSEventStreamStart failed".into()));
            }
            Ok(watch)
        }
    }

    pub fn flush(&self) {
        // SAFETY: live stream; asynchronous flush is allowed from any thread.
        unsafe { FSEventStreamFlushAsync(self.stream) };
    }

    pub fn last_event_id(&self) -> u64 {
        // SAFETY: ctx is alive until Drop.
        unsafe { (*self.ctx).last.load(Ordering::Relaxed) }
    }
}

impl Drop for FsWatch {
    fn drop(&mut self) {
        // SAFETY: tear down in the documented order; the empty dispatch_sync waits for
        // any callback already queued, after which nothing references ctx.
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_sync_f(self.queue, std::ptr::null_mut(), noop);
            dispatch_release(self.queue);
            drop(Box::from_raw(self.ctx));
        }
    }
}

pub fn current_event_id() -> u64 {
    // SAFETY: no arguments; returns a plain integer.
    unsafe { FSEventsGetCurrentEventId() }
}

pub fn history_uuid(path: &Path) -> Option<String> {
    let c = cpath(path)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: NUL-terminated path and a properly sized out-buffer.
    if unsafe { libc::stat(c.as_ptr(), st.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: stat succeeded; FSEventsCopyUUIDForDevice returns an owned CFUUID or NULL;
    // CFUUIDCreateString returns an owned CFString; both are released.
    unsafe {
        let dev = st.assume_init().st_dev;
        let uuid = FSEventsCopyUUIDForDevice(dev);
        if uuid.is_null() {
            return None;
        }
        let s = CFUUIDCreateString(std::ptr::null(), uuid);
        CFRelease(uuid);
        (!s.is_null()).then(|| CFString::wrap_under_create_rule(s).to_string())
    }
}

// ---------------------------------------------------------------------------------------
// Apps, open / reveal, icons
// ---------------------------------------------------------------------------------------

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn has_app_ext(name: &str) -> bool {
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".app")
}

/// `.app` bundles directly in `dir`; with `vendor_folders`, also one level of plain
/// subfolders ("Microsoft Office", "Utilities").
fn scan_apps(dir: &Path, vendor_folders: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if has_app_ext(&name) {
            if path.is_dir() {
                out.push(path);
            }
        } else if vendor_folders
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && !is_package(&name)
        {
            scan_apps(&path, false, out);
        }
    }
}

/// Localized name as Finder shows it, without ".app".
fn display_name(path: &Path) -> String {
    let fallback = || {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let Some(cls) = AnyClass::get(c"NSFileManager") else {
        return fallback();
    };
    // SAFETY: +defaultManager and -displayNameAtPath: are documented, thread-safe calls
    // on the shared file manager; the result is a non-nil NSString.
    let name: Option<Retained<NSString>> = unsafe {
        let fm: Retained<AnyObject> = msg_send![cls, defaultManager];
        msg_send![&fm, displayNameAtPath: &*ns(&path.to_string_lossy())]
    };
    let mut name = name.map(|n| n.to_string()).unwrap_or_default();
    if has_app_ext(&name) {
        name.truncate(name.len() - 4);
    }
    if name.is_empty() { fallback() } else { name }
}

/// `CFBundleIdentifier` read straight from `Contents/Info.plist` (NSBundle would cache
/// every bundle object for the life of the process).
fn plist_bundle_id(app: &Path) -> Option<String> {
    let plist = app.join("Contents/Info.plist");
    let cls = AnyClass::get(c"NSDictionary")?;
    // SAFETY: +dictionaryWithContentsOfFile: returns nil on failure (any plist format);
    // -objectForKey: returns nil or an object we type-check before use.
    unsafe {
        let dict: Option<Retained<AnyObject>> =
            msg_send![cls, dictionaryWithContentsOfFile: &*ns(&plist.to_string_lossy())];
        let value: Option<Retained<AnyObject>> =
            msg_send![&*dict?, objectForKey: &*ns("CFBundleIdentifier")];
        let id = value?.downcast::<NSString>().ok()?.to_string();
        (!id.is_empty()).then_some(id)
    }
}

pub fn list_apps() -> Vec<AppInfo> {
    let mut paths = Vec::new();
    scan_apps(Path::new("/Applications"), true, &mut paths);
    scan_apps(Path::new("/System/Applications"), false, &mut paths);
    scan_apps(
        Path::new("/System/Applications/Utilities"),
        false,
        &mut paths,
    );
    scan_apps(
        Path::new("/System/Library/CoreServices/Applications"),
        false,
        &mut paths,
    );
    let finder = Path::new("/System/Library/CoreServices/Finder.app");
    if finder.is_dir() {
        paths.push(finder.to_path_buf());
    }
    if let Some(home) = std::env::var_os("HOME") {
        scan_apps(&Path::new(&home).join("Applications"), true, &mut paths);
    }
    paths.sort_unstable();
    paths.dedup();
    let mut apps: Vec<AppInfo> = autoreleasepool(|_| {
        paths
            .into_iter()
            .map(|path| AppInfo {
                name: display_name(&path),
                bundle_id: plist_bundle_id(&path),
                path,
            })
            .collect()
    });
    apps.sort_by_cached_key(|a| (a.name.to_lowercase(), a.path.clone()));
    apps
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))
}

/// Opens with the default handler via `-[NSWorkspace openURL:]` (thread-safe).
pub fn open(path: &Path) -> Result<(), PlatformError> {
    if std::fs::symlink_metadata(path).is_err() {
        return Err(PlatformError("item no longer exists".into()));
    }
    let ok = autoreleasepool(|_| NSWorkspace::sharedWorkspace().openURL(&file_url(path)));
    if ok {
        Ok(())
    } else {
        Err(PlatformError("could not open item".into()))
    }
}

/// `-[NSWorkspace activateFileViewerSelectingURLs:]`; it messages Finder over Apple
/// events, so any thread works.
pub fn reveal(path: &Path) {
    autoreleasepool(|_| {
        let url = file_url(path);
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
    });
}

/// Renders off the main thread: `NSWorkspace iconForFile:` is thread-safe, and drawing an
/// NSImage into an NSBitmapImageRep through a per-thread NSGraphicsContext is supported on
/// secondary threads (AppKit thread-safety summary). ~13 ms per icon at 64 px.
pub fn icon_png(path: &Path, px: u32) -> Option<Vec<u8>> {
    if px == 0 || std::fs::symlink_metadata(path).is_err() {
        return None;
    }
    let px = px.min(1024);
    autoreleasepool(|_| {
        let image = NSWorkspace::sharedWorkspace().iconForFile(&ns(&path.to_string_lossy()));
        let rep_cls = AnyClass::get(c"NSBitmapImageRep")?;
        let ctx_cls = AnyClass::get(c"NSGraphicsContext")?;
        let side = f64::from(px);
        // SAFETY: documented NSBitmapImageRep / NSGraphicsContext / NSImage calls with
        // matching argument types; NULL planes makes the rep allocate its own buffer. The
        // graphics state push/pop is per-thread and balanced.
        unsafe {
            let alloc: Allocated<AnyObject> = msg_send![rep_cls, alloc];
            let rep: Option<Retained<AnyObject>> = msg_send![alloc,
                initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
                pixelsWide: px as isize,
                pixelsHigh: px as isize,
                bitsPerSample: 8isize,
                samplesPerPixel: 4isize,
                hasAlpha: Bool::YES,
                isPlanar: Bool::NO,
                colorSpaceName: &*ns("NSDeviceRGBColorSpace"),
                bytesPerRow: 0isize,
                bitsPerPixel: 0isize];
            let rep = rep?;
            let _: () = msg_send![&rep, setSize: NSSize::new(side, side)];
            let gctx: Option<Retained<AnyObject>> =
                msg_send![ctx_cls, graphicsContextWithBitmapImageRep: &*rep];
            let gctx = gctx?;
            let _: () = msg_send![ctx_cls, saveGraphicsState];
            let _: () = msg_send![ctx_cls, setCurrentContext: &*gctx];
            let rect = NSRect::new(
                objc2_foundation::NSPoint::new(0.0, 0.0),
                NSSize::new(side, side),
            );
            let _: () = msg_send![&image,
                drawInRect: rect,
                fromRect: NSRect::ZERO,
                operation: NSCompositingOperation::SourceOver,
                fraction: 1.0f64];
            let _: () = msg_send![&gctx, flushGraphics];
            let _: () = msg_send![ctx_cls, restoreGraphicsState];
            let props = NSDictionary::<NSString, AnyObject>::new();
            const PNG: usize = 4; // NSBitmapImageFileTypePNG
            let data: Option<Retained<NSData>> =
                msg_send![&rep, representationUsingType: PNG, properties: &*props];
            data.map(|d| d.to_vec())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    struct TempTree(PathBuf);
    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(tag: &str) -> TempTree {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p =
            std::env::temp_dir().join(format!("kestrel-fsindex-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        // FSEvents reports real paths (/private/var/…).
        TempTree(p.canonicalize().unwrap())
    }

    /// root/{a/{file1.txt, deep/deeper/z.txt, node_modules/x.js}, b/, c.txt,
    ///       Foo.app/Contents/Info.plist, link -> a}
    fn build_tree() -> TempTree {
        let t = temp_dir("walk");
        let r = &t.0;
        std::fs::create_dir_all(r.join("a/deep/deeper")).unwrap();
        std::fs::create_dir_all(r.join("a/node_modules")).unwrap();
        std::fs::create_dir_all(r.join("b")).unwrap();
        std::fs::create_dir_all(r.join("Foo.app/Contents")).unwrap();
        std::fs::write(r.join("a/file1.txt"), b"1").unwrap();
        std::fs::write(r.join("a/deep/deeper/z.txt"), b"z").unwrap();
        std::fs::write(r.join("a/node_modules/x.js"), b"x").unwrap();
        std::fs::write(r.join("c.txt"), b"c").unwrap();
        std::fs::write(r.join("Foo.app/Contents/Info.plist"), b"<plist/>").unwrap();
        std::os::unix::fs::symlink(r.join("a"), r.join("link")).unwrap();
        t
    }

    fn decide(name: &str, _: &Path, _: u32) -> Visit {
        if name == "node_modules" {
            Visit::Skip
        } else if is_package(name) {
            Visit::Leaf
        } else {
            Visit::Descend
        }
    }

    fn full_path(entries: &[WalkEntry], mut i: usize) -> PathBuf {
        let mut parts = Vec::new();
        loop {
            let e = &entries[i];
            parts.push(e.name.clone());
            if e.parent == NO_PARENT {
                break;
            }
            i = e.parent as usize;
        }
        parts.reverse();
        parts.iter().collect()
    }

    fn check_walk(threads: usize) {
        let t = build_tree();
        let w = walk(
            std::slice::from_ref(&t.0),
            threads,
            &decide,
            &AtomicBool::new(false),
        );
        assert_eq!(w.errors, 0);
        assert_eq!(w.entries[0].parent, NO_PARENT);
        assert_eq!(w.entries[0].name, t.0.to_string_lossy());
        assert_eq!(w.entries[0].kind, EntryKind::Dir);
        let mut rel: Vec<(String, EntryKind)> = Vec::new();
        for i in 1..w.entries.len() {
            let e = &w.entries[i];
            assert!((e.parent as usize) < w.entries.len());
            assert!(e.mtime > 0);
            let p = full_path(&w.entries, i);
            assert!(std::fs::symlink_metadata(&p).is_ok());
            rel.push((
                p.strip_prefix(&t.0).unwrap().to_string_lossy().into_owned(),
                e.kind,
            ));
        }
        rel.sort_by(|a, b| a.0.cmp(&b.0));
        let expect = [
            ("Foo.app", EntryKind::Bundle),
            ("a", EntryKind::Dir),
            ("a/deep", EntryKind::Dir),
            ("a/deep/deeper", EntryKind::Dir),
            ("a/deep/deeper/z.txt", EntryKind::File),
            ("a/file1.txt", EntryKind::File),
            ("b", EntryKind::Dir),
            ("c.txt", EntryKind::File),
            ("link", EntryKind::Symlink),
        ];
        let expect: Vec<(String, EntryKind)> =
            expect.iter().map(|(p, k)| (p.to_string(), *k)).collect();
        assert_eq!(rel, expect);
    }

    #[test]
    fn fsindex_walk_one_thread() {
        check_walk(1);
    }

    #[test]
    fn fsindex_walk_four_threads() {
        check_walk(4);
    }

    #[test]
    fn fsindex_walk_depth_and_cancel() {
        let t = build_tree();
        // `Decide` is `'static`, so the probe lives in a static.
        static MAX_DEPTH: AtomicU32 = AtomicU32::new(0);
        let w = walk(
            std::slice::from_ref(&t.0),
            2,
            &|_: &str, _: &Path, d: u32| {
                MAX_DEPTH.fetch_max(d, Ordering::Relaxed);
                if d >= 2 { Visit::Leaf } else { Visit::Descend }
            },
            &AtomicBool::new(false),
        );
        assert_eq!(MAX_DEPTH.load(Ordering::Relaxed), 2);
        assert!(!w.entries.iter().any(|e| e.name == "deeper"));
        assert!(
            w.entries
                .iter()
                .any(|e| e.name == "deep" && e.kind == EntryKind::Dir)
        );

        let w = walk(
            std::slice::from_ref(&t.0),
            4,
            &decide,
            &AtomicBool::new(true),
        );
        assert_eq!(w.entries.len(), 1);

        let w = walk(&[t.0.join("missing")], 1, &decide, &AtomicBool::new(false));
        assert!(w.entries.is_empty());
        assert_eq!(w.errors, 1);
    }

    #[test]
    fn fsindex_list_dir() {
        let t = build_tree();
        let got = list_dir(&t.0).unwrap();
        let names: Vec<(&str, EntryKind)> = got.iter().map(|(n, k, _)| (n.as_str(), *k)).collect();
        assert_eq!(
            names,
            [
                ("Foo.app", EntryKind::Bundle),
                ("a", EntryKind::Dir),
                ("b", EntryKind::Dir),
                ("c.txt", EntryKind::File),
                ("link", EntryKind::Symlink),
            ]
        );
        assert!(got.iter().all(|(_, _, m)| *m > 0));
        assert!(list_dir(&t.0.join("missing")).is_err());
        assert!(list_dir(&t.0.join("b")).unwrap().is_empty());
    }

    fn wait_for(rx: &async_channel::Receiver<FsEvent>, want: impl Fn(&FsEvent) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(ev) if want(&ev) => return true,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        false
    }

    #[test]
    fn fsindex_watch_changed() {
        let t = temp_dir("watch");
        let (tx, rx) = async_channel::unbounded();
        let w = FsWatch::start(
            std::slice::from_ref(&t.0),
            &[],
            None,
            Duration::from_millis(100),
            tx,
        )
        .unwrap();
        let start_id = w.last_event_id();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(t.0.join("new.txt"), b"n").unwrap();
        w.flush();
        let dir = t.0.clone();
        assert!(wait_for(&rx, |e| matches!(
            e,
            FsEvent::Changed { dir: d, subtree: false } if *d == dir
        )));
        assert!(w.last_event_id() > start_id);
        drop(w);
        // The sender is dropped with the stream.
        assert!(rx.is_closed());
    }

    #[test]
    fn fsindex_watch_excluded_paths_are_silent() {
        let t = temp_dir("exclude");
        let noisy = t.0.join("noisy");
        std::fs::create_dir_all(&noisy).unwrap();
        let (tx, rx) = async_channel::unbounded();
        let w = FsWatch::start(
            std::slice::from_ref(&t.0),
            std::slice::from_ref(&noisy),
            None,
            Duration::from_millis(100),
            tx,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(noisy.join("cache.bin"), b"n").unwrap();
        std::fs::write(t.0.join("kept.txt"), b"n").unwrap();
        w.flush();
        let dir = t.0.clone();
        assert!(wait_for(&rx, |e| matches!(
            e,
            FsEvent::Changed { dir: d, .. } if *d == dir
        )));
        while let Ok(e) = rx.try_recv() {
            assert!(
                !matches!(&e, FsEvent::Changed { dir: d, .. } if d.starts_with(&noisy)),
                "excluded folder reported"
            );
        }
    }

    #[test]
    fn fsindex_watch_history_done() {
        let t = temp_dir("history");
        let (tx, rx) = async_channel::unbounded();
        let _w = FsWatch::start(
            std::slice::from_ref(&t.0),
            &[],
            Some(current_event_id()),
            Duration::from_millis(100),
            tx,
        )
        .unwrap();
        assert!(wait_for(&rx, |e| *e == FsEvent::HistoryDone));
    }

    #[test]
    fn fsindex_event_ids_and_uuid() {
        assert!(current_event_id() > 0);
        let u = history_uuid(Path::new("/")).unwrap();
        assert_eq!(u.len(), 36);
        assert!(history_uuid(Path::new("/definitely/not/here")).is_none());
    }

    #[test]
    fn fsindex_map_event() {
        assert_eq!(
            map_event(b"/a/b/", 0),
            FsEvent::Changed {
                dir: PathBuf::from("/a/b"),
                subtree: false
            }
        );
        assert_eq!(
            map_event(b"/", EV_MUST_SCAN_SUBDIRS),
            FsEvent::Changed {
                dir: PathBuf::from("/"),
                subtree: true
            }
        );
        assert_eq!(map_event(b"/x/", EV_KERNEL_DROPPED), FsEvent::RescanAll);
        assert_eq!(map_event(b"/x", EV_ROOT_CHANGED), FsEvent::RescanAll);
        assert_eq!(map_event(b"", EV_HISTORY_DONE), FsEvent::HistoryDone);
    }

    #[test]
    fn fsindex_list_apps_has_calculator() {
        let apps = list_apps();
        let calc = apps
            .iter()
            .find(|a| a.path == Path::new("/System/Applications/Calculator.app"))
            .expect("Calculator listed");
        assert_eq!(calc.bundle_id.as_deref(), Some("com.apple.calculator"));
        assert!(!calc.name.is_empty() && !calc.name.ends_with(".app"));
        let mut paths: Vec<_> = apps.iter().map(|a| &a.path).collect();
        let n = paths.len();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), n);
    }

    #[test]
    fn fsindex_icon_png() {
        let png = icon_png(Path::new("/System/Applications/Calculator.app"), 64).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
        // IHDR width/height.
        assert_eq!(&png[16..24], &[0, 0, 0, 64, 0, 0, 0, 64]);
        assert!(icon_png(Path::new("/definitely/not/here"), 64).is_none());
    }

    /// `cargo test -p kestrel-platform fsindex_bench -- --ignored --nocapture`.
    /// PRIVACY: prints counts and timings only.
    #[test]
    #[ignore]
    fn fsindex_bench_home() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let prune = |name: &str, _: &Path, _: u32| -> Visit {
            if name.starts_with('.')
                || matches!(name, "node_modules" | "Library" | "target" | "build")
            {
                Visit::Skip
            } else if is_package(name) {
                Visit::Leaf
            } else {
                Visit::Descend
            }
        };
        for threads in [4, 1, 4] {
            let t0 = Instant::now();
            let w = walk(
                std::slice::from_ref(&home),
                threads,
                &prune,
                &AtomicBool::new(false),
            );
            let dirs = w
                .entries
                .iter()
                .filter(|e| e.kind == EntryKind::Dir)
                .count();
            println!(
                "threads={threads} entries={} dirs={dirs} errors={} wall={:.2}s",
                w.entries.len(),
                w.errors,
                t0.elapsed().as_secs_f64()
            );
        }
    }
}
