//! Encrypted append-only history log + encrypted blob files (ADR-0018, ADR-0024).
//!
//! File: `MAGIC` then frames `[u32 LE len][u32 LE crc32(body)][body]`, where
//! `body = nonce(12) ‖ ChaCha20-Poly1305(JSON record)`. A torn final frame (crash mid
//! append) is truncated. A complete frame that fails its CRC / AEAD / JSON check is
//! corruption: the file is copied to `clipboard.log.corrupt-<ts>` first, replay resyncs
//! at the next frame that authenticates, and the log is rewritten from what survived.
//! Compaction rewrites the live set to a temp file, fsyncs and renames it over the log.
//! Blobs (images, oversized text, rich text) are single sealed files
//! `clips/<hash>.<ext>.enc`; they are never garbage-collected after a log could not be
//! read (ADR-0043).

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

pub struct Crypto(ChaCha20Poly1305);

impl Crypto {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(ChaCha20Poly1305::new(&Key::from(*key)))
    }

    /// `nonce ‖ ciphertext+tag` with a fresh random nonce.
    pub fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        kestrel_platform::clipboard::random_bytes(&mut nonce);
        let ct = self
            .0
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
        self.0.decrypt(&Nonce::from(nonce), ct).ok()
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
            Frame::Torn => break,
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
    /// The log could not be read (other key?) and was set aside: its blobs may still be
    /// needed to restore it, so blob GC is off for this session.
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
        self.dir.join("clipboard.log")
    }

    pub fn blob_dir(&self) -> PathBuf {
        self.dir.join("clips")
    }

    /// Read and replay the log. Torn tails are truncated; a corrupt log is backed up
    /// before it is repaired; an unreadable log is moved aside (never deleted), its blobs
    /// are kept, and history starts empty.
    pub fn load(&mut self) -> Vec<Clip> {
        let path = self.log_path();
        let Ok(bytes) = fs::read(&path) else {
            return Vec::new();
        };
        match replay(&bytes, &self.crypto) {
            Ok(r) if r.corrupt => {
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
                self.appended = r.records;
                r.clips
            }
            Ok(r) => {
                if r.valid_len < bytes.len() {
                    log::warn!(
                        "clipboard log: dropping {} torn bytes",
                        bytes.len() - r.valid_len
                    );
                    if let Ok(f) = OpenOptions::new().write(true).open(&path) {
                        let _ = f.set_len(r.valid_len as u64);
                    }
                }
                self.appended = r.records;
                r.clips
            }
            Err(LoadError::Unreadable) => {
                let aside = path.with_extension(format!("log.unreadable-{}", unix_now()));
                log::warn!(
                    "clipboard log unreadable (key changed?); moved to {} and starting fresh",
                    aside.display()
                );
                let _ = fs::rename(&path, aside);
                self.keep_blobs = true;
                Vec::new()
            }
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

    pub fn append(&mut self, rec: &Rec) -> io::Result<()> {
        let bytes = frame(&self.crypto, rec);
        self.file()?.write_all(&bytes)?;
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

    /// Delete the log and every blob (history persistence turned off or cleared).
    pub fn wipe(&mut self) {
        self.file = None;
        let _ = fs::remove_file(self.log_path());
        let _ = fs::remove_dir_all(self.blob_dir());
        self.appended = 0;
    }

    pub fn write_blob(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let dir = self.blob_dir();
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("{name}.tmp"));
        fs::write(&tmp, self.crypto.seal(bytes))?;
        fs::rename(tmp, dir.join(name))
    }

    pub fn delete_blob(&self, name: &str) {
        let _ = fs::remove_file(self.blob_dir().join(name));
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

pub fn blob_name(hash: u64, ext: &str) -> String {
    format!("{hash:016x}.{ext}.enc")
}

/// Every blob file a clip owns.
pub fn blob_names(c: &Clip) -> Vec<String> {
    let mut v = Vec::new();
    match c.kind {
        crate::store::Kind::Image => v.push(blob_name(c.hash, "png")),
        _ if c.truncated => v.push(blob_name(c.hash, "txt")),
        _ => {}
    }
    if let Some(r) = c.rich {
        v.push(blob_name(c.hash, r.ext()));
    }
    v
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
        let mut clips = s2.load();
        clips.sort_by_key(|c| c.id);
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].last_used, 99);
        assert!(clips[1].pinned);

        s2.append(&Rec::Clear { keep_pinned: true }).unwrap();
        let clips = Store::new(dir.clone(), crypto(1)).load();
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
            let clips = Store::new(dir.clone(), crypto(2)).load();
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
    fn wrong_key_moves_log_aside_and_keeps_blobs() {
        let dir = tmp_dir("key");
        let mut s = Store::new(dir.clone(), crypto(3));
        s.append(&Rec::Put { clip: clip(1, "x") }).unwrap();
        s.write_blob("a.png.enc", b"PNG").unwrap();
        let mut other = Store::new(dir.clone(), crypto(4));
        assert!(other.load().is_empty());
        assert_eq!(names_starting(&dir, "clipboard.log.unreadable-").len(), 1);
        // The compaction that follows a load must not delete the old key's blobs.
        other.rewrite::<Clip>(&[]).unwrap();
        other.gc_blobs(&HashSet::new());
        assert!(dir.join("clips/a.png.enc").exists());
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

        let mut clips = Store::new(dir.clone(), crypto(6)).load();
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
        let back = Store::new(dir.clone(), crypto(9)).load();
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
        let clips = Store::new(dir.clone(), crypto(5)).load();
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
        s.wipe();
        assert!(!s.log_path().exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
