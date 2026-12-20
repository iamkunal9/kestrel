//! The on-disk index (ADR-0072): one flat little-endian file, written to a temp name,
//! fsync'd and renamed into place, then memory-mapped read-only.
//!
//! ```text
//! header     128 bytes: magic, version, count, rules hash, last FSEvents ID, created,
//!            names length, case-table sizes, FSEvents history UUID (≤ 64 bytes)
//! names      "\n" name0 "\n" name1 "\n" …  lowercase UTF-8; the only section queries scan
//! name_off   u32 × (count + 1)   start of each name; the last is the names length
//! parent     u32 × count         NO_PARENT for roots
//! mtime      u32 × count         seconds since the epoch
//! flags      u16 × count         kind (2 bits), hidden, has-case, depth (high byte)
//! case_ids   u32 × case_count    entries whose display name differs from the lowercase
//! case_off   u32 × (case_count + 1)
//! case_blob  original-case names
//! ```
//!
//! Sections after `names` start on 4-byte boundaries. Entries are in breadth-first
//! order: roots first, then every directory's children contiguously, so `parent` is
//! non-decreasing after the roots and children of a directory are found by binary
//! search without any extra table. Shallow entries come first, which also makes
//! early-stopping scans favour shallow paths.
//!
//! Every offset is validated on open; a truncated or corrupt file is an error, never a
//! panic or an out-of-bounds read.

use kestrel_platform::fsindex::{EntryKind, NO_PARENT, WalkEntry};
use memmap2::Mmap;
use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

pub const MAGIC: [u8; 8] = *b"KSTRLIDX";
pub const VERSION: u32 = 1;
const HEADER_LEN: usize = 128;
const UUID_MAX: usize = 64;

const FLAG_KIND_MASK: u16 = 0b11;
const FLAG_HIDDEN: u16 = 1 << 2;
const FLAG_HAS_CASE: u16 = 1 << 3;
const DEPTH_SHIFT: u16 = 8;

/// Values carried in the header.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexMeta {
    /// Hash of the exclusion rules and roots the index was built with.
    pub rules_hash: u64,
    /// FSEvents history UUID at the time `last_event_id` was taken.
    pub history_uuid: Option<String>,
    /// Events up to this ID are reflected in the file; replay from here.
    pub last_event_id: u64,
    /// Seconds since the epoch.
    pub created: u64,
}

#[derive(Debug)]
pub enum IndexError {
    Io(io::Error),
    /// The file is not a valid index (wrong magic/version, truncated, bad offsets).
    Corrupt(&'static str),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "index i/o: {e}"),
            Self::Corrupt(what) => write!(f, "index corrupt: {what}"),
        }
    }
}

impl std::error::Error for IndexError {}

impl From<io::Error> for IndexError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn kind_bits(kind: EntryKind) -> u16 {
    match kind {
        EntryKind::File => 0,
        EntryKind::Dir => 1,
        EntryKind::Bundle => 2,
        EntryKind::Symlink => 3,
    }
}

fn kind_from_bits(bits: u16) -> EntryKind {
    match bits & FLAG_KIND_MASK {
        0 => EntryKind::File,
        1 => EntryKind::Dir,
        2 => EntryKind::Bundle,
        _ => EntryKind::Symlink,
    }
}

/// The searchable form of a name: lowercase, with `\n` (legal in file names, but the
/// section separator) replaced by a space.
pub fn lower_name(name: &str) -> String {
    let mut s = if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        name.to_lowercase()
    };
    if s.contains('\n') {
        s = s.replace('\n', " ");
    }
    s
}

// ------------------------------------------------------------------------------ writer

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn too_big() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "index too large")
}

/// Write `entries` (a crawl, in any order with parents referenced by index) as an index
/// file at `path`, atomically. Entries not reachable from a root (bad parent index,
/// cycles) are dropped. Returns the number of entries written.
pub fn write(path: &Path, entries: &[WalkEntry], meta: &IndexMeta) -> io::Result<u32> {
    let enc = encode(entries, meta)?;
    let tmp = tmp_path(path);
    let result = (|| -> io::Result<()> {
        let file = File::create(&tmp)?;
        let mut w = io::BufWriter::with_capacity(1 << 16, file);
        enc.emit(&mut w)?;
        let file = w.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent()
        && let Ok(d) = File::open(dir)
    {
        // Persist the rename; failure only risks losing the new file on power loss.
        let _ = d.sync_all();
    }
    Ok(enc.count as u32)
}

/// Every section of an index file, ready to be written out.
struct Encoded {
    count: usize,
    header: [u8; HEADER_LEN],
    names: Vec<u8>,
    name_off: Vec<u32>,
    parent: Vec<u32>,
    mtimes: Vec<u32>,
    flags: Vec<u16>,
    case_ids: Vec<u32>,
    case_off: Vec<u32>,
    case_blob: Vec<u8>,
}

impl Encoded {
    fn emit(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&self.header)?;
        w.write_all(&self.names)?;
        pad4(w, self.names.len())?;
        write_u32s(w, &self.name_off)?;
        write_u32s(w, &self.parent)?;
        write_u32s(w, &self.mtimes)?;
        for f in &self.flags {
            w.write_all(&f.to_le_bytes())?;
        }
        pad4(w, self.flags.len() * 2)?;
        write_u32s(w, &self.case_ids)?;
        write_u32s(w, &self.case_off)?;
        w.write_all(&self.case_blob)
    }
}

fn encode(entries: &[WalkEntry], meta: &IndexMeta) -> io::Result<Encoded> {
    if entries.len() >= NO_PARENT as usize {
        return Err(too_big());
    }
    let (order, new_parent) = bfs_order(entries);
    let mut depth: Vec<u8> = Vec::with_capacity(order.len());
    for &p in &new_parent {
        depth.push(if p == NO_PARENT {
            0
        } else {
            depth[p as usize].saturating_add(1)
        });
    }
    let count = order.len();

    // Names, offsets, case table.
    let mut names: Vec<u8> = Vec::with_capacity(count * 20 + 1);
    names.push(b'\n');
    let mut name_off: Vec<u32> = Vec::with_capacity(count + 1);
    let mut flags: Vec<u16> = Vec::with_capacity(count);
    let mut case_ids: Vec<u32> = Vec::new();
    let mut case_off: Vec<u32> = vec![0];
    let mut case_blob: Vec<u8> = Vec::new();
    for (new, &old) in order.iter().enumerate() {
        let e = &entries[old as usize];
        name_off.push(u32::try_from(names.len()).map_err(|_| too_big())?);
        let lower = lower_name(&e.name);
        names.extend_from_slice(lower.as_bytes());
        names.push(b'\n');
        let mut f = kind_bits(e.kind) | (u16::from(depth[new]) << DEPTH_SHIFT);
        if e.parent != NO_PARENT && e.name.starts_with('.') {
            f |= FLAG_HIDDEN;
        }
        if lower != e.name {
            f |= FLAG_HAS_CASE;
            case_ids.push(new as u32);
            case_blob.extend_from_slice(e.name.as_bytes());
            case_off.push(u32::try_from(case_blob.len()).map_err(|_| too_big())?);
        }
        flags.push(f);
    }
    name_off.push(u32::try_from(names.len()).map_err(|_| too_big())?);

    let uuid = meta.history_uuid.as_deref().unwrap_or("");
    if uuid.len() > UUID_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "history uuid too long",
        ));
    }
    let mut header = [0u8; HEADER_LEN];
    header[0..8].copy_from_slice(&MAGIC);
    header[8..12].copy_from_slice(&VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&(count as u32).to_le_bytes());
    header[16..24].copy_from_slice(&meta.rules_hash.to_le_bytes());
    header[24..32].copy_from_slice(&meta.last_event_id.to_le_bytes());
    header[32..40].copy_from_slice(&meta.created.to_le_bytes());
    header[40..44].copy_from_slice(&(names.len() as u32).to_le_bytes());
    header[44..48].copy_from_slice(&(case_ids.len() as u32).to_le_bytes());
    header[48..52].copy_from_slice(&(case_blob.len() as u32).to_le_bytes());
    header[52..54].copy_from_slice(&(uuid.len() as u16).to_le_bytes());
    header[56..56 + uuid.len()].copy_from_slice(uuid.as_bytes());
    let mtimes: Vec<u32> = order.iter().map(|&o| entries[o as usize].mtime).collect();
    Ok(Encoded {
        count,
        header,
        names,
        name_off,
        parent: new_parent,
        mtimes,
        flags,
        case_ids,
        case_off,
        case_blob,
    })
}

/// Breadth-first order of a crawl: `order[new] = old index`, `parent[new]` = new index
/// of the parent (`NO_PARENT` for roots). Roots come first, in input order; entries
/// not reachable from a root (bad parent index, cycles) are left out.
pub(crate) fn bfs_order(entries: &[WalkEntry]) -> (Vec<u32>, Vec<u32>) {
    let n = entries.len();
    let valid_parent = |i: usize, e: &WalkEntry| {
        let p = e.parent as usize;
        e.parent != NO_PARENT && p < n && p != i
    };
    // Children in CSR form, in input order.
    let mut start = vec![0u32; n + 1];
    for (i, e) in entries.iter().enumerate() {
        if valid_parent(i, e) {
            start[e.parent as usize + 1] += 1;
        }
    }
    for i in 0..n {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut children = vec![0u32; start[n] as usize];
    for (i, e) in entries.iter().enumerate() {
        if valid_parent(i, e) {
            let p = e.parent as usize;
            children[fill[p] as usize] = i as u32;
            fill[p] += 1;
        }
    }
    drop(fill);

    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut parent: Vec<u32> = Vec::with_capacity(n);
    let mut seen = vec![false; n];
    for (i, e) in entries.iter().enumerate() {
        if e.parent == NO_PARENT {
            seen[i] = true;
            order.push(i as u32);
            parent.push(NO_PARENT);
        }
    }
    let mut q = 0;
    while q < order.len() {
        let old = order[q] as usize;
        for &c in &children[start[old] as usize..start[old + 1] as usize] {
            if !seen[c as usize] {
                seen[c as usize] = true;
                order.push(c);
                parent.push(q as u32);
            }
        }
        q += 1;
    }
    (order, parent)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    path.with_file_name(name)
}

fn pad4(w: &mut impl Write, len: usize) -> io::Result<()> {
    let pad = align4(len) - len;
    w.write_all(&[0u8; 3][..pad])
}

fn write_u32s(w: &mut impl Write, v: &[u32]) -> io::Result<()> {
    for x in v {
        w.write_all(&x.to_le_bytes())?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------ reader

enum Backing {
    Map(Mmap),
    Heap(Vec<u8>),
}

impl Backing {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Map(m) => m,
            Self::Heap(v) => v,
        }
    }
}

#[derive(Clone, Debug)]
struct Layout {
    count: usize,
    root_count: usize,
    names: Range<usize>,
    name_off: usize,
    parent: usize,
    mtime: usize,
    flags: usize,
    case_count: usize,
    case_ids: usize,
    case_off: usize,
    case_blob: Range<usize>,
}

fn rd_u32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at.checked_add(4)?)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn rd_u64(b: &[u8], at: usize) -> Option<u64> {
    let s = b.get(at..at.checked_add(8)?)?;
    let mut a = [0u8; 8];
    a.copy_from_slice(s);
    Some(u64::from_le_bytes(a))
}

/// Validate `b` as an index file; returns the section layout and header values.
fn parse(b: &[u8]) -> Result<(Layout, IndexMeta), IndexError> {
    use IndexError::Corrupt;
    if b.len() < HEADER_LEN {
        return Err(Corrupt("shorter than the header"));
    }
    if b[0..8] != MAGIC {
        return Err(Corrupt("bad magic"));
    }
    let h = |at| rd_u32(b, at).ok_or(Corrupt("header"));
    if h(8)? != VERSION {
        return Err(Corrupt("unsupported version"));
    }
    let count = h(12)? as usize;
    let rules_hash = rd_u64(b, 16).ok_or(Corrupt("header"))?;
    let last_event_id = rd_u64(b, 24).ok_or(Corrupt("header"))?;
    let created = rd_u64(b, 32).ok_or(Corrupt("header"))?;
    let names_len = h(40)? as usize;
    let case_count = h(44)? as usize;
    let case_blob_len = h(48)? as usize;
    let uuid_len = usize::from(u16::from_le_bytes([b[52], b[53]]));
    if uuid_len > UUID_MAX {
        return Err(Corrupt("uuid length"));
    }
    let history_uuid = if uuid_len == 0 {
        None
    } else {
        let s = std::str::from_utf8(&b[56..56 + uuid_len]).map_err(|_| Corrupt("uuid utf-8"))?;
        Some(s.to_owned())
    };
    if count >= NO_PARENT as usize || case_count > count {
        return Err(Corrupt("counts"));
    }

    // Section offsets, in u64 so nothing overflows on any target.
    let c = count as u64;
    let cc = case_count as u64;
    let names_start = HEADER_LEN as u64;
    let name_off = names_start + align4(names_len) as u64;
    let parent = name_off + 4 * (c + 1);
    let mtime = parent + 4 * c;
    let flags = mtime + 4 * c;
    let case_ids = flags + align4(count * 2) as u64;
    let case_off = case_ids + 4 * cc;
    let case_blob = case_off + 4 * (cc + 1);
    let total = case_blob + case_blob_len as u64;
    if total != b.len() as u64 {
        return Err(Corrupt("length does not match the header"));
    }
    let layout = Layout {
        count,
        root_count: 0,
        names: HEADER_LEN..HEADER_LEN + names_len,
        name_off: name_off as usize,
        parent: parent as usize,
        mtime: mtime as usize,
        flags: flags as usize,
        case_count,
        case_ids: case_ids as usize,
        case_off: case_off as usize,
        case_blob: case_blob as usize..total as usize,
    };
    let names = &b[layout.names.clone()];
    let u = |sec: usize, i: usize| rd_u32(b, sec + 4 * i).ok_or(Corrupt("section bounds"));

    // Names: framed by '\n', offsets strictly increasing and landing after a '\n'.
    if names.first() != Some(&b'\n') || names.last() != Some(&b'\n') {
        return Err(Corrupt("names framing"));
    }
    if u(layout.name_off, 0)? != 1 || u(layout.name_off, count)? as usize != names_len {
        return Err(Corrupt("name offsets"));
    }
    let mut prev = 1usize;
    for i in 1..=count {
        let off = u(layout.name_off, i)? as usize;
        if off <= prev || off > names_len || names[off - 1] != b'\n' {
            return Err(Corrupt("name offsets"));
        }
        prev = off;
    }

    // Parents: roots first, then strictly earlier and non-decreasing (BFS order). This
    // also guarantees every parent chain ends at a root.
    let mut root_count = 0;
    while root_count < count && u(layout.parent, root_count)? == NO_PARENT {
        root_count += 1;
    }
    let mut prev = 0u32;
    for i in root_count..count {
        let p = u(layout.parent, i)?;
        if p as usize >= i || p < prev {
            return Err(Corrupt("parents"));
        }
        prev = p;
    }

    // Case table.
    let mut prev_id: Option<u32> = None;
    for k in 0..case_count {
        let id = u(layout.case_ids, k)?;
        if id as usize >= count || prev_id.is_some_and(|p| id <= p) {
            return Err(Corrupt("case ids"));
        }
        prev_id = Some(id);
    }
    if u(layout.case_off, 0)? != 0 || u(layout.case_off, case_count)? as usize != case_blob_len {
        return Err(Corrupt("case offsets"));
    }
    let mut prev = 0u32;
    for k in 1..=case_count {
        let o = u(layout.case_off, k)?;
        if o < prev {
            return Err(Corrupt("case offsets"));
        }
        prev = o;
    }

    Ok((
        Layout {
            root_count,
            ..layout
        },
        IndexMeta {
            rules_hash,
            history_uuid,
            last_event_id,
            created,
        },
    ))
}

/// A validated, read-only index. Accessors take ids `< len()`; ids come from the index
/// itself, so an out-of-range id is a caller bug.
pub struct Index {
    data: Backing,
    l: Layout,
    meta: IndexMeta,
}

impl Index {
    /// Map and validate the file at `path`.
    pub fn open(path: &Path) -> Result<Self, IndexError> {
        let file = File::open(path)?;
        if file.metadata()?.len() < HEADER_LEN as u64 {
            return Err(IndexError::Corrupt("shorter than the header"));
        }
        // SAFETY: the mapping is read-only and the engine never writes an index file in
        // place: new versions are written to a temp file and renamed over this one, which
        // leaves this inode (and the mapping) unchanged. Another process truncating the
        // file under us could still fault, as with any mmap'd file; the file lives in our
        // own data folder.
        let map = unsafe { Mmap::map(&file)? };
        let (l, meta) = parse(&map)?;
        Ok(Self {
            data: Backing::Map(map),
            l,
            meta,
        })
    }

    /// An index with no entries, held in memory: what the engine searches (apps and
    /// frecent items only) while the first index is being built.
    pub fn empty() -> Self {
        let mut bytes = Vec::new();
        // Encoding no entries cannot fail.
        if let Ok(enc) = encode(&[], &IndexMeta::default()) {
            let _ = enc.emit(&mut bytes);
        }
        let (l, meta) = parse(&bytes).expect("the empty index is valid");
        Self {
            data: Backing::Heap(bytes),
            l,
            meta,
        }
    }

    /// True for [`Index::empty`] (no file behind it).
    pub fn is_placeholder(&self) -> bool {
        matches!(self.data, Backing::Heap(_)) && self.l.count == 0
    }

    /// Let the kernel drop the mapped pages now (they are re-read from the file on the
    /// next access). Called when the launcher has been closed for a while.
    pub fn release_pages(&self) {
        if let Backing::Map(m) = &self.data {
            // SAFETY: the mapping is a read-only, file-backed shared mapping that we never
            // write, so discarding its pages loses nothing: the next read faults them back
            // in from the file, unchanged.
            let _ = unsafe { m.unchecked_advise(memmap2::UncheckedAdvice::DontNeed) };
        }
    }

    /// Validate an in-memory copy (tests).
    #[cfg(test)]
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Result<Self, IndexError> {
        let (l, meta) = parse(&bytes)?;
        Ok(Self {
            data: Backing::Heap(bytes),
            l,
            meta,
        })
    }

    fn b(&self) -> &[u8] {
        self.data.bytes()
    }

    fn u32_at(&self, sec: usize, i: usize) -> u32 {
        let at = sec + 4 * i;
        let s = &self.b()[at..at + 4];
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    }

    pub fn meta(&self) -> &IndexMeta {
        &self.meta
    }

    pub fn len(&self) -> u32 {
        self.l.count as u32
    }

    pub fn is_empty(&self) -> bool {
        self.l.count == 0
    }

    /// Entries `0..root_count()` are the roots; their names are full paths.
    pub fn root_count(&self) -> u32 {
        self.l.root_count as u32
    }

    /// Size of the backing file in bytes.
    pub fn byte_len(&self) -> usize {
        self.b().len()
    }

    /// The names section: `\n`-separated lowercase names, starting with `\n`.
    pub fn names_blob(&self) -> &[u8] {
        &self.b()[self.l.names.clone()]
    }

    /// Byte range of entry `id`'s name within [`Index::names_blob`].
    pub fn name_range(&self, id: u32) -> Range<usize> {
        let i = id as usize;
        let s = self.u32_at(self.l.name_off, i) as usize;
        let e = self.u32_at(self.l.name_off, i + 1) as usize - 1;
        s..e
    }

    /// Lowercase name bytes.
    pub fn name_lower(&self, id: u32) -> &[u8] {
        &self.names_blob()[self.name_range(id)]
    }

    /// The entry whose name contains blob position `pos`, searching ids `>= lo`.
    pub fn entry_at(&self, pos: usize, lo: u32) -> u32 {
        // Largest id with name_off[id] <= pos, i.e. the first id whose name ends after
        // `pos`. Gallop from `lo` (consecutive hits are usually close), then bisect.
        let n = self.l.count;
        let ends_after = |id: usize| self.u32_at(self.l.name_off, id + 1) as usize > pos;
        let mut lo = lo as usize;
        let mut step = 1;
        let mut hi = loop {
            let probe = lo + step;
            if probe >= n {
                break n;
            }
            if ends_after(probe) {
                break probe + 1;
            }
            lo = probe;
            step *= 2;
        };
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if ends_after(mid) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo.min(n.saturating_sub(1)) as u32
    }

    pub fn parent(&self, id: u32) -> Option<u32> {
        let p = self.u32_at(self.l.parent, id as usize);
        (p != NO_PARENT).then_some(p)
    }

    pub fn mtime(&self, id: u32) -> u32 {
        self.u32_at(self.l.mtime, id as usize)
    }

    fn flags(&self, id: u32) -> u16 {
        let at = self.l.flags + 2 * id as usize;
        u16::from_le_bytes([self.b()[at], self.b()[at + 1]])
    }

    pub fn kind(&self, id: u32) -> EntryKind {
        kind_from_bits(self.flags(id))
    }

    pub fn hidden(&self, id: u32) -> bool {
        self.flags(id) & FLAG_HIDDEN != 0
    }

    pub fn depth(&self, id: u32) -> u8 {
        (self.flags(id) >> DEPTH_SHIFT) as u8
    }

    /// The original-case name when it differs from the lowercase one.
    pub fn original_name(&self, id: u32) -> Option<&str> {
        if self.flags(id) & FLAG_HAS_CASE == 0 {
            return None;
        }
        let (mut lo, mut hi) = (0usize, self.l.case_count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let v = self.u32_at(self.l.case_ids, mid);
            if v == id {
                let s = self.u32_at(self.l.case_off, mid) as usize;
                let e = self.u32_at(self.l.case_off, mid + 1) as usize;
                let blob = &self.b()[self.l.case_blob.clone()];
                return blob.get(s..e).and_then(|b| std::str::from_utf8(b).ok());
            }
            if v < id {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        None
    }

    /// Name for display and path building.
    pub fn display_name(&self, id: u32) -> Cow<'_, str> {
        match self.original_name(id) {
            Some(s) => Cow::Borrowed(s),
            None => String::from_utf8_lossy(self.name_lower(id)),
        }
    }

    /// Ids of `id`'s children (contiguous thanks to the breadth-first order).
    pub fn children(&self, id: u32) -> Range<u32> {
        let rc = self.l.root_count;
        let n = self.l.count;
        let first_ge = |target: u32| {
            let (mut lo, mut hi) = (rc, n);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if self.u32_at(self.l.parent, mid) < target {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo as u32
        };
        let s = first_ge(id);
        let e = if id == u32::MAX - 1 {
            n as u32
        } else {
            first_ge(id + 1)
        };
        s..e.max(s)
    }

    /// Full path, rebuilt from the parent chain.
    pub fn full_path(&self, id: u32) -> PathBuf {
        let mut chain = Vec::with_capacity(16);
        let mut cur = Some(id);
        while let Some(c) = cur {
            chain.push(c);
            cur = self.parent(c);
        }
        let mut p = PathBuf::new();
        for &c in chain.iter().rev() {
            p.push(&*self.display_name(c));
        }
        p
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn e(parent: u32, name: &str, kind: EntryKind, mtime: u32) -> WalkEntry {
        WalkEntry {
            parent,
            name: name.into(),
            kind,
            mtime,
        }
    }

    /// A small crawl, deliberately not in breadth-first order.
    pub(crate) fn sample() -> Vec<WalkEntry> {
        use EntryKind::*;
        vec![
            e(NO_PARENT, "/r", Dir, 1),      // 0
            e(0, "Docs", Dir, 2),            // 1
            e(1, "README.md", File, 3),      // 2
            e(3, "deep.txt", File, 4),       // 3 -> parent 3 = itself: dropped
            e(0, "Proj", Dir, 5),            // 4
            e(4, "thread_pool.rs", File, 6), // 5
            e(4, "A.app", Bundle, 7),        // 6
            e(0, ".hidden", File, 8),        // 7
            e(99, "orphan", File, 9),        // 8: bad parent, dropped
            e(1, "line\nbreak", File, 10),   // 9
        ]
    }

    fn build(entries: &[WalkEntry]) -> (tempdir::TempDir, Index) {
        let dir = tempdir::TempDir::new();
        let path = dir.path().join("idx");
        let meta = IndexMeta {
            rules_hash: 42,
            history_uuid: Some("UUID-1".into()),
            last_event_id: 77,
            created: 1000,
        };
        write(&path, entries, &meta).unwrap();
        let idx = Index::open(&path).unwrap();
        (dir, idx)
    }

    /// Minimal temp dir helper (no extra crate).
    pub(crate) mod tempdir {
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU32, Ordering};
        pub(crate) struct TempDir(PathBuf);
        impl TempDir {
            pub(crate) fn new() -> Self {
                static N: AtomicU32 = AtomicU32::new(0);
                let p = std::env::temp_dir().join(format!(
                    "kestrel-launcher-test-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::Relaxed)
                ));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Self(p)
            }
            pub(crate) fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn find(idx: &Index, path: &str) -> Option<u32> {
        (0..idx.len()).find(|&i| idx.full_path(i) == Path::new(path))
    }

    #[test]
    fn empty_placeholder_is_valid() {
        let idx = Index::empty();
        assert!(idx.is_empty());
        assert!(idx.is_placeholder());
        assert_eq!(idx.root_count(), 0);
        idx.release_pages();
    }

    #[test]
    fn round_trip() {
        let (_d, idx) = build(&sample());
        assert_eq!(idx.len(), 8, "self-parented and orphan entries dropped");
        assert_eq!(idx.root_count(), 1);
        assert_eq!(idx.meta().rules_hash, 42);
        assert_eq!(idx.meta().history_uuid.as_deref(), Some("UUID-1"));
        assert_eq!(idx.meta().last_event_id, 77);
        assert_eq!(idx.meta().created, 1000);

        let readme = find(&idx, "/r/Docs/README.md").unwrap();
        assert_eq!(idx.name_lower(readme), b"readme.md");
        assert_eq!(idx.display_name(readme), "README.md");
        assert_eq!(idx.kind(readme), EntryKind::File);
        assert_eq!(idx.mtime(readme), 3);
        assert_eq!(idx.depth(readme), 2);
        assert!(!idx.hidden(readme));

        let tp = find(&idx, "/r/Proj/thread_pool.rs").unwrap();
        assert_eq!(
            idx.original_name(tp),
            None,
            "lowercase names need no case entry"
        );
        let hidden = find(&idx, "/r/.hidden").unwrap();
        assert!(idx.hidden(hidden));
        let app = find(&idx, "/r/Proj/A.app").unwrap();
        assert_eq!(idx.kind(app), EntryKind::Bundle);

        let nl = find(&idx, "/r/Docs/line\nbreak").unwrap();
        assert_eq!(idx.name_lower(nl), b"line break");

        // Children ranges.
        let proj = find(&idx, "/r/Proj").unwrap();
        let kids: Vec<_> = idx
            .children(proj)
            .map(|c| idx.display_name(c).into_owned())
            .collect();
        assert_eq!(kids, ["thread_pool.rs", "A.app"]);
        assert!(idx.children(readme).is_empty());
        assert_eq!(idx.children(0).len(), 3);

        // entry_at maps every byte of a name back to its entry.
        for id in 0..idx.len() {
            for pos in idx.name_range(id) {
                assert_eq!(idx.entry_at(pos, 0), id);
            }
        }
        assert!(idx.byte_len() > HEADER_LEN);
    }

    #[test]
    fn empty_index() {
        let (_d, idx) = build(&[]);
        assert!(idx.is_empty());
        assert_eq!(idx.names_blob(), b"\n");
    }

    #[test]
    fn atomic_replace_keeps_old_mapping_valid() {
        let dir = tempdir::TempDir::new();
        let path = dir.path().join("idx");
        write(&path, &sample(), &IndexMeta::default()).unwrap();
        let old = Index::open(&path).unwrap();
        write(&path, &sample()[..3], &IndexMeta::default()).unwrap();
        let new = Index::open(&path).unwrap();
        assert_eq!(old.len(), 8);
        assert_eq!(new.len(), 3);
        // The old mapping still reads the old file's contents.
        assert_eq!(old.display_name(2), "Proj");
        assert_eq!(new.display_name(2), "README.md");
        // No temp files left behind.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Deterministic xorshift for the fuzz test.
    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        pub(crate) fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// Exercise every accessor; must never panic on a file that passed validation.
    fn touch_all(idx: &Index) {
        let blob_len = idx.names_blob().len();
        for id in 0..idx.len() {
            let _ = idx.full_path(id);
            let _ = idx.kind(id);
            let _ = idx.mtime(id);
            let _ = idx.depth(id);
            let _ = idx.children(id);
            let r = idx.name_range(id);
            assert!(r.end < blob_len);
            let _ = idx.entry_at(r.start, 0);
        }
    }

    #[test]
    fn corrupt_files_error_never_panic() {
        let dir = tempdir::TempDir::new();
        let path = dir.path().join("idx");
        let mut entries = sample();
        for i in 0..40 {
            entries.push(e(4, &format!("File{i}.TXT"), EntryKind::File, i));
        }
        write(
            &path,
            &entries,
            &IndexMeta {
                history_uuid: Some("abc".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let good = std::fs::read(&path).unwrap();
        assert!(Index::from_bytes(good.clone()).is_ok());

        // Every truncation fails.
        for cut in 0..good.len() {
            assert!(
                Index::from_bytes(good[..cut].to_vec()).is_err(),
                "cut {cut}"
            );
        }
        // Extra trailing bytes fail.
        let mut long = good.clone();
        long.push(0);
        assert!(Index::from_bytes(long).is_err());

        // Random bit flips and byte overwrites: either rejected, or safe to use.
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut accepted = 0;
        for _ in 0..20_000 {
            let mut bad = good.clone();
            for _ in 0..1 + rng.below(4) {
                let at = rng.below(bad.len());
                if rng.next() & 1 == 0 {
                    bad[at] ^= 1 << rng.below(8);
                } else {
                    bad[at] = rng.next() as u8;
                }
            }
            if let Ok(idx) = Index::from_bytes(bad) {
                accepted += 1;
                touch_all(&idx);
            }
        }
        // Flips inside names/mtimes are structurally valid and accepted.
        assert!(accepted > 0);

        // A truncated file on disk errors too.
        std::fs::write(&path, &good[..good.len() / 2]).unwrap();
        assert!(matches!(Index::open(&path), Err(IndexError::Corrupt(_))));
        std::fs::write(&path, b"").unwrap();
        assert!(Index::open(&path).is_err());
        assert!(matches!(
            Index::open(&dir.path().join("missing")),
            Err(IndexError::Io(_))
        ));
    }
}
