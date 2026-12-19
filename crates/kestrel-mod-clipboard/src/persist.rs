//! Encrypted append-only history log + encrypted blob files (ADR-0018, ADR-0024).
//!
//! File: `MAGIC` then frames `[u32 LE len][u32 LE crc32(body)][body]`, where
//! `body = nonce(12) ‖ ChaCha20-Poly1305(JSON record)`. A torn final frame (crash mid
//! append) is truncated. A complete frame that fails its CRC / AEAD / JSON check, or a
//! torn frame followed by intact ones (a failed append), is corruption: the file is
//! copied to `clipboard.log.corrupt-<ts>` first, replay resyncs at the next frame that
//! authenticates, and the log is rewritten from what survived. A failed append is
//! rolled back to the previous length.
//! Compaction rewrites the live set to a temp file, fsyncs and renames it over the log.
//! A log that cannot be read or decrypted is left untouched (ADR-0056).
//! Blobs (images, oversized text, rich text) are single sealed files
//! `clips/<name>.enc`, where `name` is a keyed HMAC of the clip's hash and kind, so file
//! names reveal nothing about the content (ADR-0056).

use crate::store::Clip;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"KCLIPv1\n";
const NONCE_LEN: usize = 12;
/// Frames larger than this are treated as corruption (records are ≤ ~20 KB).
const MAX_FRAME: usize = 1 << 20;

// ------------------------------------------------------------------ crypto

pub struct Crypto {
    aead: ChaCha20Poly1305,
    /// HMAC key for blob file names, derived from the history key.
    names: [u8; 32],
}

impl Crypto {
    pub fn new(key: &[u8; 32]) -> Self {
        Self {
            aead: ChaCha20Poly1305::new(&Key::from(*key)),
            names: kestrel_platform::clipboard::hmac_sha256(
                key,
                b"kestrel clipboard blob names v1",
            ),
        }
    }

    /// File name of a clip's blob: `hex(HMAC-SHA256(names, ext ‖ 0 ‖ hash)[..16]).enc`.
    /// Without the key it cannot be linked to the content (ADR-0056).
    pub fn blob_name(&self, hash: u64, ext: &str) -> String {
        let mut msg = Vec::with_capacity(ext.len() + 9);
        msg.extend_from_slice(ext.as_bytes());
        msg.push(0);
        msg.extend_from_slice(&hash.to_le_bytes());
        let mac = kestrel_platform::clipboard::hmac_sha256(&self.names, &msg);
        let mut name: String = mac[..16].iter().map(|b| format!("{b:02x}")).collect();
        name.push_str(".enc");
        name
    }

    /// `nonce ‖ ciphertext+tag` with a fresh random nonce.
    pub fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        kestrel_platform::clipboard::random_bytes(&mut nonce);
        let ct = self
            .aead
            .encrypt(&Nonce::from(nonce), plain)
            .expect("in-memory encryption cannot fail");
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < NONCE_LEN {
            return None;
        }
        let (nonce, ct) = sealed.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().ok()?;
        self.aead.decrypt(&Nonce::from(nonce), ct).ok()
    }
}

// ------------------------------------------------------------------ crc32 (IEEE)

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}
static CRC_TABLE: [u32; 256] = crc_table();

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for b in data {
        c = CRC_TABLE[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

// ------------------------------------------------------------------ records

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Rec {
    Put { clip: Clip },
    Bump { id: u64, at: i64 },
    Pin { id: u64, on: bool },
    Del { id: u64 },
    Clear { keep_pinned: bool },
}

/// `Rec::Put` by reference, so compaction serializes clips without cloning them. Must
/// stay wire-identical to `Rec` (tested).
#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum RecRef<'a> {
    Put { clip: &'a Clip },
}

fn frame(crypto: &Crypto, rec: &impl Serialize) -> Vec<u8> {
    let json = serde_json::to_vec(rec).expect("records always serialize");
    let body = crypto.seal(&json);
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32(&body).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Not our file, or encrypted under another key (e.g. the Keychain item was reset).
    Unreadable,
    /// The file exists but could not be read (permissions, I/O error).
    Io(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable => f.write_str("the history file can't be decrypted with this key"),
            Self::Io(e) => write!(f, "the history file can't be read: {e}"),
        }
    }
}

#[derive(Debug, Default)]
pub struct Replayed {
    pub clips: Vec<Clip>,
    /// End of the last intact frame; anything after is a torn tail or junk.
    pub valid_len: usize,
    pub records: usize,
    /// A complete frame failed its checks (not just a torn tail): bytes were skipped.
    pub corrupt: bool,
}

/// Outcome of decoding the frame at one offset.
enum Frame {
    Rec(Rec, usize),
    /// The frame runs past the end of the file (a torn append).
    Torn,
    /// Complete but fails CRC, authentication or parsing.
    Bad {
        authenticated: bool,
    },
}

fn decode_frame(bytes: &[u8], pos: usize, crypto: &Crypto) -> Frame {
    let Some(header) = bytes.get(pos..pos + 8) else {
        return Frame::Torn;
    };
    let len = u32::from_le_bytes(header[..4].try_into().expect("4 bytes")) as usize;
    let crc = u32::from_le_bytes(header[4..].try_into().expect("4 bytes"));
    if len > MAX_FRAME {
        return Frame::Bad {
            authenticated: false,
        };
    }
    let Some(body) = bytes.get(pos + 8..pos + 8 + len) else {
        return Frame::Torn;
    };
    if crc32(body) != crc {
        return Frame::Bad {
            authenticated: false,
        };
    }
    let Some(plain) = crypto.open(body) else {
        return Frame::Bad {
            authenticated: false,
        };
    };
    match serde_json::from_slice::<Rec>(&plain) {
        Ok(rec) => Frame::Rec(rec, 8 + len),
        Err(_) => Frame::Bad {
            authenticated: true,
        },
    }
}

/// The next offset after `from` holding a frame that authenticates under our key.
fn resync(bytes: &[u8], from: usize, crypto: &Crypto) -> Option<usize> {
    (from..bytes.len().saturating_sub(8))
        .find(|&p| matches!(decode_frame(bytes, p, crypto), Frame::Rec(..)))
}

/// Apply every intact record in `bytes`, skipping over corrupt stretches.
pub fn replay(bytes: &[u8], crypto: &Crypto) -> Result<Replayed, LoadError> {
    if bytes.is_empty() {
        return Ok(Replayed::default());
    }
    if bytes.len() < MAGIC.len() || &bytes[..MAGIC.len()] != MAGIC {
        return Err(LoadError::Unreadable);
    }
    let mut live: BTreeMap<u64, Clip> = BTreeMap::new();
    let mut pos = MAGIC.len();
    let mut valid_len = pos;
    let mut records = 0;
    let mut corrupt = false;
    while pos + 8 <= bytes.len() {
        let (rec, size) = match decode_frame(bytes, pos, crypto) {
            Frame::Rec(rec, size) => (rec, size),
            // A torn frame with intact frames after it is a failed append, not the end.
            Frame::Torn => match resync(bytes, pos + 1, crypto) {
                Some(next) => {
                    corrupt = true;
                    pos = next;
                    continue;
                }
                None => break,
            },
            Frame::Bad { authenticated } => {
                // The first frame failing to authenticate means another key (or not our
                // data at all), unless a later frame does authenticate.
                corrupt = true;
                match resync(bytes, pos + 1, crypto) {
                    Some(next) => {
                        pos = next;
                        continue;
                    }
                    None if records == 0 && !authenticated => {
                        return Err(LoadError::Unreadable);
                    }
                    None => break,
                }
            }
        };
        match rec {
            Rec::Put { clip } => {
                live.insert(clip.id, clip);
            }
            Rec::Bump { id, at } => {
                if let Some(c) = live.get_mut(&id) {
                    c.last_used = at;
                }
            }
            Rec::Pin { id, on } => {
                if let Some(c) = live.get_mut(&id) {
                    c.pinned = on;
                }
            }
            Rec::Del { id } => {
                live.remove(&id);
            }
            Rec::Clear { keep_pinned } => live.retain(|_, c| keep_pinned && c.pinned),
        }
        records += 1;
        pos += size;
        valid_len = pos;
    }
    Ok(Replayed {
        clips: live.into_values().collect(),
        valid_len,
        records,
        corrupt,
    })
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ log file

pub struct Store {
    dir: PathBuf,
    crypto: std::sync::Arc<Crypto>,
    file: Option<File>,
    /// Records appended since the last compaction.
    pub appended: usize,
    /// A corrupt log could not be backed up and was left as is: blobs it refers to may
    /// still be needed, so blob GC is off for this session.
    keep_blobs: bool,
}

impl Store {
    pub fn new(dir: PathBuf, crypto: std::sync::Arc<Crypto>) -> Self {
        Self {
            dir,
            crypto,
            file: None,
            appended: 0,
            keep_blobs: false,
        }
    }

    pub fn log_path(&self) -> PathBuf {
        log_path(&self.dir)
    }

    pub fn blob_dir(&self) -> PathBuf {
        self.dir.join("clips")
    }

    /// Read and replay the log. A missing log is an empty history; torn tails are
    /// truncated; a corrupt log is backed up before it is repaired. A log that cannot be
    /// read or decrypted is an error and nothing on disk is touched: the caller must not
    /// write, compact or clean up blobs for this store (ADR-0056).
    pub fn load(&mut self) -> Result<Vec<Clip>, LoadError> {
        let path = self.log_path();
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(LoadError::Io(e.to_string())),
        };
        let r = replay(&bytes, &self.crypto)?;
        if r.corrupt {
            let backup = path.with_extension(format!("log.corrupt-{}", unix_now()));
            log::warn!(
                "clipboard log: corrupt frames skipped, {} records recovered; original \
                 kept as {}",
                r.records,
                backup.display()
            );
            match fs::copy(&path, &backup) {
                // Only repair once the original is safe.
                Ok(_) => {
                    if let Err(e) = self.rewrite(&r.clips) {
                        log::error!("clipboard log: rewriting after recovery: {e}");
                    }
                }
                Err(e) => {
                    log::error!("clipboard log: backup failed ({e}); left as is");
                    self.keep_blobs = true;
                }
            }
        } else if r.valid_len < bytes.len() {
            log::warn!(
                "clipboard log: dropping {} torn bytes",
                bytes.len() - r.valid_len
            );
            if let Ok(f) = OpenOptions::new().write(true).open(&path) {
                let _ = f.set_len(r.valid_len as u64);
            }
        }
        self.appended = r.records;
        self.migrate_blob_names(&r.clips);
        Ok(r.clips)
    }

    /// Rename blobs written under the old unkeyed names (`<fnv hash>.<ext>.enc`) to their
    /// keyed names. Legacy files no live clip owns are left to blob GC.
    fn migrate_blob_names(&self, clips: &[Clip]) {
        let dir = self.blob_dir();
        if !dir.exists() {
            return;
        }
        let mut moved = 0;
        for c in clips {
            for ext in blob_exts(c) {
                let old = dir.join(legacy_blob_name(c.hash, ext));
                if !old.exists() {
                    continue;
                }
                let new = dir.join(self.crypto.blob_name(c.hash, ext));
                if new.exists() {
                    continue;
                }
                match fs::rename(&old, &new) {
                    Ok(()) => moved += 1,
                    Err(e) => log::warn!("clipboard: renaming a legacy blob: {e}"),
                }
            }
        }
        if moved > 0 {
            log::info!("clipboard: {moved} blobs renamed to keyed names");
        }
    }

    fn file(&mut self) -> io::Result<&mut File> {
        if self.file.is_none() {
            fs::create_dir_all(&self.dir)?;
            let path = self.log_path();
            let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
            if f.metadata()?.len() == 0 {
                f.write_all(MAGIC)?;
            }
            self.file = Some(f);
        }
        Ok(self.file.as_mut().expect("just opened"))
    }

    /// Append one record. A write that fails part-way is rolled back to the previous
    /// length, so a half frame never hides the records appended after it.
    pub fn append(&mut self, rec: &Rec) -> io::Result<()> {
        let bytes = frame(&self.crypto, rec);
        let f = self.file()?;
        let before = f.metadata()?.len();
        if let Err(e) = f.write_all(&bytes) {
            if let Err(trunc) = f.set_len(before) {
                log::error!("clipboard log: rolling back a failed append: {trunc}");
            }
            self.file = None;
            return Err(e);
        }
        self.appended += 1;
        Ok(())
    }

    /// Compaction: write `clips` as a fresh log and atomically replace the old one.
    /// Frames are streamed through a buffer; neither the clips nor the file are copied.
    pub fn rewrite<C: Borrow<Clip>>(&mut self, clips: &[C]) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        self.file = None;
        let path = self.log_path();
        let tmp = path.with_extension("log.tmp");
        {
            let mut out = BufWriter::new(File::create(&tmp)?);
            out.write_all(MAGIC)?;
            for c in clips {
                let rec = RecRef::Put { clip: c.borrow() };
                out.write_all(&frame(&self.crypto, &rec))?;
            }
            out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        self.appended = clips.len();
        Ok(())
    }

    /// Delete the log, every blob and every backup ("Clear All").
    pub fn wipe(&mut self) -> io::Result<()> {
        self.file = None;
        self.appended = 0;
        wipe_files(&self.dir)
    }

    /// "Clear history" (pins kept): record the clear, delete the cleared clips' blobs and
    /// the backups, which still hold the cleared clips.
    pub fn clear_unpinned(&mut self, blobs: &[String]) -> io::Result<()> {
        self.append(&Rec::Clear { keep_pinned: true })?;
        let mut result = Ok(());
        for n in blobs {
            keep_first_err(&mut result, remove_file(&self.blob_dir().join(n)));
        }
        keep_first_err(&mut result, delete_leftovers(&self.dir));
        result
    }

    pub fn write_blob(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let dir = self.blob_dir();
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("{name}.tmp"));
        fs::write(&tmp, self.crypto.seal(bytes))?;
        fs::rename(tmp, dir.join(name))
    }

    pub fn delete_blob(&self, name: &str) -> io::Result<()> {
        remove_file(&self.blob_dir().join(name))
    }

    /// Remove blob files no live clip refers to. Does nothing after a log could not be
    /// read: the set-aside log may still need them.
    pub fn gc_blobs(&self, live: &HashSet<String>) {
        if self.keep_blobs {
            log::info!("clipboard: blob cleanup skipped (unreadable log set aside)");
            return;
        }
        let Ok(entries) = fs::read_dir(self.blob_dir()) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !live.contains(&name) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

fn log_path(dir: &Path) -> PathBuf {
    dir.join("clipboard.log")
}

/// `remove_file` that treats "already gone" as success.
fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn keep_first_err(acc: &mut io::Result<()>, next: io::Result<()>) {
    if acc.is_ok() {
        *acc = next;
    }
}

/// Backups and temp files next to the log: `clipboard.log.corrupt-*`,
/// `clipboard.log.unreadable-*` (from older versions) and `clipboard.log.tmp`.
fn delete_leftovers(dir: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut result = Ok(());
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let leftover = ["clipboard.log.corrupt-", "clipboard.log.unreadable-"]
            .iter()
            .any(|p| name.starts_with(p))
            || name == "clipboard.log.tmp";
        if leftover {
            keep_first_err(&mut result, remove_file(&e.path()));
        }
    }
    result
}

/// Delete all history files under `dir` (log, blobs, backups). Needs no key, so "Clear
/// All" works even when the log cannot be read.
pub fn wipe_files(dir: &Path) -> io::Result<()> {
    let mut result = remove_file(&log_path(dir));
    match fs::remove_dir_all(dir.join("clips")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => keep_first_err(&mut result, Err(e)),
        _ => {}
    }
    keep_first_err(&mut result, delete_leftovers(dir));
    result
}

/// Name blobs had before ADR-0056 (an unkeyed hash of the content).
fn legacy_blob_name(hash: u64, ext: &str) -> String {
    format!("{hash:016x}.{ext}.enc")
}

/// Kinds of blob a clip owns ("png", "txt", "rtf", "html").
fn blob_exts(c: &Clip) -> Vec<&'static str> {
    let mut v = Vec::new();
    match c.kind {
        crate::store::Kind::Image => v.push("png"),
        _ if c.truncated => v.push("txt"),
        _ => {}
    }
    if let Some(r) = c.rich {
        v.push(r.ext());
    }
    v
}

/// Every blob file a clip owns.
pub fn blob_names(c: &Clip, crypto: &Crypto) -> Vec<String> {
    blob_exts(c)
        .into_iter()
        .map(|ext| crypto.blob_name(c.hash, ext))
        .collect()
}

pub fn read_blob(dir: &Path, crypto: &Crypto, name: &str) -> Option<Vec<u8>> {
    crypto.open(&fs::read(dir.join(name)).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Clip, Kind};
    use std::sync::Arc;

    fn crypto(seed: u8) -> Arc<Crypto> {
        Arc::new(Crypto::new(&[seed; 32]))
    }

    fn clip(id: u64, text: &str) -> Clip {
        Clip {
            id,
            hash: crate::store::hash_bytes(&[text.as_bytes()]),
            created: 10,
            last_used: 10,
            kind: Kind::Text,
            pinned: false,
            concealed: false,
            truncated: false,
            rich: None,
            size: None,
            byte_len: text.len() as u64,
            app_id: "a".into(),
            app_name: "A".into(),
            text: text.into(),
            chars: 0,
        }
    }

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kestrel-clip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn crc_matches_reference() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn crypto_round_trip_and_tamper_detection() {
        let c = crypto(7);
        let sealed = c.seal(b"secret clip");
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(c.open(&sealed).as_deref(), Some(&b"secret clip"[..]));
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(c.open(&bad), None);
        assert_eq!(crypto(8).open(&sealed), None);
        assert_ne!(c.seal(b"x"), c.seal(b"x"), "nonces must differ");
    }

    #[test]
    fn log_replays_records_in_order() {
        let dir = tmp_dir("replay");
        let mut s = Store::new(dir.clone(), crypto(1));
        s.append(&Rec::Put {
            clip: clip(1, "one"),
        })
        .unwrap();
        s.append(&Rec::Put {
            clip: clip(2, "two"),
        })
        .unwrap();
        s.append(&Rec::Put {
            clip: clip(3, "three"),
        })
        .unwrap();
        s.append(&Rec::Pin { id: 2, on: true }).unwrap();
        s.append(&Rec::Bump { id: 1, at: 99 }).unwrap();
        s.append(&Rec::Del { id: 3 }).unwrap();
        let raw = fs::read(s.log_path()).unwrap();
        assert!(
            !raw.windows(5).any(|w| w == b"three"),
            "log is not plaintext"
        );

        let mut s2 = Store::new(dir.clone(), crypto(1));
        let mut clips = s2.load().unwrap();
        clips.sort_by_key(|c| c.id);
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].last_used, 99);
        assert!(clips[1].pinned);

        s2.append(&Rec::Clear { keep_pinned: true }).unwrap();
        let clips = Store::new(dir.clone(), crypto(1)).load().unwrap();
        assert_eq!(clips.iter().map(|c| c.id).collect::<Vec<_>>(), [2]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn torn_tail_is_truncated() {
        let dir = tmp_dir("torn");
        let mut s = Store::new(dir.clone(), crypto(2));
        s.append(&Rec::Put {
            clip: clip(1, "kept"),
        })
        .unwrap();
        s.append(&Rec::Put {
            clip: clip(2, "torn"),
        })
        .unwrap();
        let path = s.log_path();
        let full = fs::read(&path).unwrap();
        // Cut at every byte inside the second frame: replay always keeps the first.
        let first_end = {
            let len = u32::from_le_bytes(full[8..12].try_into().unwrap()) as usize;
            8 + 8 + len
        };
        for cut in first_end..full.len() {
            fs::write(&path, &full[..cut]).unwrap();
            let clips = Store::new(dir.clone(), crypto(2)).load().unwrap();
            assert_eq!(clips.len(), 1, "cut at {cut}");
            assert_eq!(fs::metadata(&path).unwrap().len() as usize, first_end);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    fn names_starting(dir: &Path, prefix: &str) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(prefix))
            .collect()
    }

    #[test]
    fn wrong_key_or_read_error_leaves_everything_untouched() {
        let dir = tmp_dir("key");
        let mut s = Store::new(dir.clone(), crypto(3));
        s.append(&Rec::Put { clip: clip(1, "x") }).unwrap();
        s.write_blob("a.enc", b"PNG").unwrap();
        let log = fs::read(s.log_path()).unwrap();
        let mut other = Store::new(dir.clone(), crypto(4));
        assert_eq!(other.load(), Err(LoadError::Unreadable));
        assert_eq!(
            fs::read(s.log_path()).unwrap(),
            log,
            "log not moved or changed"
        );
        assert!(names_starting(&dir, "clipboard.log.").is_empty());
        assert!(dir.join("clips/a.enc").exists());

        // A log that exists but can't be read is not an empty history.
        let dir2 = tmp_dir("eio");
        fs::create_dir_all(dir2.join("clipboard.log")).unwrap();
        let mut s = Store::new(dir2.clone(), crypto(3));
        assert!(matches!(s.load(), Err(LoadError::Io(_))));
        assert!(dir2.join("clipboard.log").is_dir());
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(dir2).unwrap();
    }

    #[test]
    fn half_written_append_does_not_hide_later_records() {
        let dir = tmp_dir("halfappend");
        let mut s = Store::new(dir.clone(), crypto(11));
        s.append(&Rec::Put { clip: clip(1, "a") }).unwrap();
        s.append(&Rec::Put { clip: clip(2, "b") }).unwrap();
        // What a failed append that could not be rolled back leaves: a frame header
        // whose length runs past everything after it.
        let partial = frame(&crypto(11), &Rec::Put { clip: clip(3, "c") });
        let mut half = partial[..partial.len() / 2].to_vec();
        half[..4].copy_from_slice(&(1u32 << 19).to_le_bytes());
        s.file().unwrap().write_all(&half).unwrap();
        s.append(&Rec::Del { id: 1 }).unwrap();
        s.append(&Rec::Put { clip: clip(4, "d") }).unwrap();

        let mut clips = Store::new(dir.clone(), crypto(11)).load().unwrap();
        clips.sort_by_key(|c| c.id);
        assert_eq!(clips.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 4]);
        assert_eq!(names_starting(&dir, "clipboard.log.corrupt-").len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blob_names_are_keyed_and_legacy_names_migrate() {
        let dir = tmp_dir("names");
        let c5 = crypto(5);
        let mut c = clip(1, "hunter2");
        c.rich = Some(crate::store::Rich::Html);
        let fnv = format!("{:016x}", c.hash);
        let name = c5.blob_name(c.hash, "html");
        assert!(!name.contains(&fnv));
        assert_ne!(
            name,
            crypto(6).blob_name(c.hash, "html"),
            "depends on the key"
        );
        assert_ne!(name, c5.blob_name(c.hash, "rtf"), "depends on the kind");
        assert_eq!(blob_names(&c, &c5), std::slice::from_ref(&name));

        // An existing store with an old-style name is renamed at load.
        let mut s = Store::new(dir.clone(), c5.clone());
        s.append(&Rec::Put { clip: c.clone() }).unwrap();
        s.write_blob(&legacy_blob_name(c.hash, "html"), b"<b>x</b>")
            .unwrap();
        Store::new(dir.clone(), c5.clone()).load().unwrap();
        let files: Vec<String> = fs::read_dir(s.blob_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, std::slice::from_ref(&name));
        assert!(files.iter().all(|f| !f.contains(&fnv)));
        assert_eq!(
            read_blob(&s.blob_dir(), &c5, &name).as_deref(),
            Some(&b"<b>x</b>"[..])
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn wipe_and_clear_remove_backups() {
        let dir = tmp_dir("wipe");
        let mut s = Store::new(dir.clone(), crypto(12));
        s.append(&Rec::Put { clip: clip(1, "a") }).unwrap();
        s.write_blob("a.enc", b"A").unwrap();
        s.write_blob("b.enc", b"B").unwrap();
        for leftover in ["clipboard.log.corrupt-1", "clipboard.log.unreadable-2"] {
            fs::write(dir.join(leftover), b"old").unwrap();
        }
        s.clear_unpinned(&["a.enc".into(), "gone.enc".into()])
            .unwrap();
        assert!(names_starting(&dir, "clipboard.log.").is_empty());
        assert!(!dir.join("clips/a.enc").exists());
        assert!(dir.join("clips/b.enc").exists());
        assert!(
            Store::new(dir.clone(), crypto(12))
                .load()
                .unwrap()
                .is_empty()
        );

        fs::write(dir.join("clipboard.log.corrupt-3"), b"old").unwrap();
        s.wipe().unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        // Wiping what is already gone succeeds.
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_frame_mid_file_is_backed_up_and_skipped() {
        let dir = tmp_dir("corrupt");
        let mut s = Store::new(dir.clone(), crypto(6));
        for i in 1..=3 {
            s.append(&Rec::Put {
                clip: clip(i, &format!("clip {i}")),
            })
            .unwrap();
        }
        let path = s.log_path();
        let mut bytes = fs::read(&path).unwrap();
        // Flip a byte inside the second frame's body.
        let first_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let second = 8 + 8 + first_len;
        bytes[second + 8 + 20] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();

        let mut clips = Store::new(dir.clone(), crypto(6)).load().unwrap();
        clips.sort_by_key(|c| c.id);
        assert_eq!(clips.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 3]);
        let backups = names_starting(&dir, "clipboard.log.corrupt-");
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(dir.join(&backups[0])).unwrap(), bytes);
        // The repaired log replays cleanly.
        let r = replay(&fs::read(&path).unwrap(), &crypto(6)).unwrap();
        assert!(!r.corrupt);
        assert_eq!(r.records, 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn junk_after_valid_frames_is_corrupt_not_unreadable() {
        let c = crypto(9);
        let mut bytes = MAGIC.to_vec();
        bytes.extend(frame(&c, &Rec::Put { clip: clip(1, "a") }));
        let good = bytes.len();
        bytes.extend([0xAB; 64]);
        let r = replay(&bytes, &c).unwrap();
        assert!(r.corrupt);
        assert_eq!((r.records, r.valid_len), (1, good));
        // Junk first, then a frame under our key: resynced, not "unreadable".
        let mut bytes = MAGIC.to_vec();
        bytes.extend([7u8; 40]);
        bytes.extend(frame(&c, &Rec::Put { clip: clip(2, "b") }));
        let r = replay(&bytes, &c).unwrap();
        assert_eq!(r.clips.iter().map(|c| c.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn borrowed_put_is_wire_identical_to_rec() {
        let c = clip(3, "same bytes");
        let borrowed = serde_json::to_vec(&RecRef::Put { clip: &c }).unwrap();
        let owned = serde_json::to_vec(&Rec::Put { clip: c.clone() }).unwrap();
        assert_eq!(borrowed, owned);
        let arcs = vec![std::sync::Arc::new(c)];
        let dir = tmp_dir("borrowed");
        let mut s = Store::new(dir.clone(), crypto(9));
        s.rewrite(&arcs).unwrap();
        let back = Store::new(dir.clone(), crypto(9)).load().unwrap();
        assert_eq!(back.iter().map(|c| c.id).collect::<Vec<_>>(), [3]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn compaction_rewrites_live_set_and_gcs_blobs() {
        let dir = tmp_dir("compact");
        let mut s = Store::new(dir.clone(), crypto(5));
        for i in 0..50 {
            s.append(&Rec::Put {
                clip: clip(i, &format!("c{i}")),
            })
            .unwrap();
        }
        let before = fs::metadata(s.log_path()).unwrap().len();
        s.rewrite(&[clip(7, "c7")]).unwrap();
        assert!(fs::metadata(s.log_path()).unwrap().len() < before);
        s.append(&Rec::Put {
            clip: clip(60, "after"),
        })
        .unwrap();
        let clips = Store::new(dir.clone(), crypto(5)).load().unwrap();
        assert_eq!(clips.len(), 2);

        s.write_blob("a.png.enc", b"PNGDATA").unwrap();
        s.write_blob("b.png.enc", b"OTHER").unwrap();
        assert_eq!(
            read_blob(&s.blob_dir(), &crypto(5), "a.png.enc").as_deref(),
            Some(&b"PNGDATA"[..])
        );
        s.gc_blobs(&HashSet::from(["a.png.enc".to_string()]));
        assert!(s.blob_dir().join("a.png.enc").exists());
        assert!(!s.blob_dir().join("b.png.enc").exists());
        s.wipe().unwrap();
        assert!(!s.log_path().exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
