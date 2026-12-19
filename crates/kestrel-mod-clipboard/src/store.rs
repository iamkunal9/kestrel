//! In-memory clip history (ADR-0018): a recency-ordered ring with pins, a count limit,
//! a RAM byte budget, hash dedupe and fuzzy search. Pure Rust, no GPUI or OS calls.
//!
//! Clips are shared (`Arc<Clip>`) so views can hold rows without copying text, and every
//! change bumps a process-unique generation that views key their memoised rows on
//! (ADR-0048).

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub type ClipId = u64;

/// Content class, decided once on insert (see `classify`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Code,
    Shell,
    Link,
    Image,
    Files,
}

/// Rich representation kept beside the plain text (in an encrypted blob).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rich {
    Rtf,
    Html,
}

impl Rich {
    pub fn ext(self) -> &'static str {
        match self {
            Rich::Rtf => "rtf",
            Rich::Html => "html",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: ClipId,
    /// FNV-1a of the full content; names blob files and drives dedupe.
    pub hash: u64,
    /// Unix seconds.
    pub created: i64,
    pub last_used: i64,
    pub kind: Kind,
    #[serde(default)]
    pub pinned: bool,
    /// Password-manager content: RAM only, never persisted, expires quickly.
    #[serde(skip)]
    pub concealed: bool,
    /// `text` is a prefix; the full text lives in a blob.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub rich: Option<Rich>,
    /// Image pixel size.
    #[serde(default)]
    pub size: Option<(u32, u32)>,
    /// Full content length in bytes (text, image or file list).
    pub byte_len: u64,
    pub app_id: Box<str>,
    pub app_name: Box<str>,
    /// Plain text (≤ inline cap), newline-separated paths for files, empty for images.
    pub text: Box<str>,
    /// `text.chars().count()`, computed once when the clip enters the history (the feed
    /// shows it for every row on every render).
    #[serde(skip)]
    pub chars: u32,
}

impl Clip {
    /// Bytes this clip costs in RAM, counted against the budget.
    pub fn mem_size(&self) -> usize {
        std::mem::size_of::<Self>() + self.text.len() + self.app_id.len() + self.app_name.len()
    }

    /// Number of characters in `text` (cached; counted if the cache is empty).
    pub fn char_count(&self) -> usize {
        if self.chars > 0 || self.text.is_empty() {
            self.chars as usize
        } else {
            self.text.chars().count()
        }
    }

    /// Whether the full content lives in a blob file.
    pub fn has_blob(&self) -> bool {
        self.kind == Kind::Image || self.truncated
    }
}

/// A clip about to be inserted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewClip {
    pub kind: Option<Kind>,
    pub hash: u64,
    pub text: String,
    pub byte_len: u64,
    pub truncated: bool,
    pub rich: Option<Rich>,
    pub size: Option<(u32, u32)>,
    pub app_id: String,
    pub app_name: String,
    pub concealed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_items: usize,
    pub max_pinned: usize,
    pub ram_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_items: 200,
            max_pinned: 10,
            ram_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Quick-paste filter chips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Pinned,
    Code,
    Links,
}

impl Filter {
    pub const ALL: [Filter; 4] = [Filter::All, Filter::Pinned, Filter::Code, Filter::Links];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Pinned => "Pinned",
            Filter::Code => "Code",
            Filter::Links => "Links",
        }
    }

    pub fn accepts(self, c: &Clip) -> bool {
        match self {
            Filter::All => true,
            Filter::Pinned => c.pinned,
            Filter::Code => matches!(c.kind, Kind::Code | Kind::Shell),
            Filter::Links => c.kind == Kind::Link,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Pushed {
    pub id: ClipId,
    /// The content was already in history and moved to the top.
    pub bumped: bool,
    /// Clips dropped to honour the limits (their blobs can be deleted).
    pub evicted: Vec<Arc<Clip>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PinsFull;

#[derive(Default)]
pub struct History {
    /// Newest (most recently used) first.
    clips: VecDeque<Arc<Clip>>,
    next_id: ClipId,
    bytes: usize,
    pub limits: Limits,
    generation: u64,
}

/// Source of history generations: unique across `History` instances, so a view never
/// mistakes a re-created history (module re-enabled) for the one it cached.
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// FNV-1a: stable across Rust versions (unlike `DefaultHasher`), so persisted hashes
/// and blob names stay valid.
pub fn hash_bytes(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in *part {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Cut `text` to at most `cap` bytes on a char boundary. Returns whether it was cut.
pub fn truncate_inline(text: &mut String, cap: usize) -> bool {
    if text.len() <= cap {
        return false;
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

impl History {
    pub fn new(limits: Limits) -> Self {
        let mut h = Self {
            limits,
            next_id: 1,
            ..Default::default()
        };
        h.touch();
        h
    }

    /// Changes whenever the clips (or anything about them) may have changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn touch(&mut self) {
        self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Replace contents with previously persisted clips (any order).
    pub fn restore(&mut self, mut clips: Vec<Clip>) -> Vec<Arc<Clip>> {
        self.touch();
        clips.sort_by_key(|c| std::cmp::Reverse((c.last_used, c.id)));
        self.next_id = clips
            .iter()
            .map(|c| c.id + 1)
            .max()
            .unwrap_or(1)
            .max(self.next_id);
        self.bytes = clips.iter().map(Clip::mem_size).sum();
        for c in &mut clips {
            c.chars = c.text.chars().count() as u32;
        }
        // Honour pin slots in case limits shrank while we were not running.
        let mut pins = 0;
        for c in clips.iter_mut() {
            if c.pinned {
                pins += 1;
                c.pinned = pins <= self.limits.max_pinned;
            }
        }
        self.clips = clips.into_iter().map(Arc::new).collect();
        self.enforce()
    }

    pub fn len(&self) -> usize {
        self.clips.len()
    }
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn pinned_count(&self) -> usize {
        self.clips.iter().filter(|c| c.pinned).count()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Clip>> {
        self.clips.iter()
    }
    pub fn get(&self, id: ClipId) -> Option<&Arc<Clip>> {
        self.clips.iter().find(|c| c.id == id)
    }
    pub fn latest(&self) -> Option<&Arc<Clip>> {
        self.clips.front()
    }

    fn position(&self, id: ClipId) -> Option<usize> {
        self.clips.iter().position(|c| c.id == id)
    }

    /// Insert, or move an identical existing clip to the top.
    pub fn push(&mut self, new: NewClip, now: i64) -> Pushed {
        self.touch();
        let kind = new.kind.unwrap_or(Kind::Text);
        if let Some(i) = self
            .clips
            .iter()
            .position(|c| c.hash == new.hash && c.kind == kind && *c.text == *new.text)
        {
            let mut c = self.clips.remove(i).expect("index in range");
            Arc::make_mut(&mut c).last_used = now;
            let id = c.id;
            self.clips.push_front(c);
            return Pushed {
                id,
                bumped: true,
                evicted: Vec::new(),
            };
        }
        let id = self.next_id;
        self.next_id += 1;
        let clip = Clip {
            id,
            hash: new.hash,
            created: now,
            last_used: now,
            kind,
            pinned: false,
            concealed: new.concealed,
            truncated: new.truncated,
            rich: new.rich,
            size: new.size,
            byte_len: new.byte_len,
            app_id: new.app_id.into(),
            app_name: new.app_name.into(),
            chars: new.text.chars().count() as u32,
            text: new.text.into(),
        };
        self.bytes += clip.mem_size();
        self.clips.push_front(Arc::new(clip));
        Pushed {
            id,
            bumped: false,
            evicted: self.enforce(),
        }
    }

    /// Mark as just used (pasted) and move to the top.
    pub fn bump(&mut self, id: ClipId, now: i64) -> bool {
        let Some(i) = self.position(id) else {
            return false;
        };
        self.touch();
        let mut c = self.clips.remove(i).expect("index in range");
        Arc::make_mut(&mut c).last_used = now;
        self.clips.push_front(c);
        true
    }

    pub fn set_pinned(&mut self, id: ClipId, on: bool) -> Result<Vec<Arc<Clip>>, PinsFull> {
        if on && self.pinned_count() >= self.limits.max_pinned {
            return Err(PinsFull);
        }
        self.touch();
        if let Some(c) = self.clips.iter_mut().find(|c| c.id == id) {
            Arc::make_mut(c).pinned = on;
        }
        Ok(if on { Vec::new() } else { self.enforce() })
    }

    pub fn remove(&mut self, id: ClipId) -> Option<Arc<Clip>> {
        let c = self.clips.remove(self.position(id)?)?;
        self.touch();
        self.bytes -= c.mem_size();
        Some(c)
    }

    /// Remove everything except (optionally) pinned clips.
    pub fn clear(&mut self, keep_pinned: bool) -> Vec<Arc<Clip>> {
        self.touch();
        let (keep, gone): (Vec<Arc<Clip>>, Vec<Arc<Clip>>) = std::mem::take(&mut self.clips)
            .into_iter()
            .partition(|c| keep_pinned && c.pinned);
        self.bytes = keep.iter().map(|c| c.mem_size()).sum();
        self.clips = keep.into();
        gone
    }

    /// Drop unpinned clips unused for `retention_secs` and concealed clips older than
    /// `concealed_ttl` seconds.
    pub fn prune(
        &mut self,
        now: i64,
        retention_secs: Option<i64>,
        concealed_ttl: i64,
    ) -> Vec<Arc<Clip>> {
        let expired = |c: &Clip| {
            (c.concealed && now - c.created >= concealed_ttl)
                || (!c.pinned && retention_secs.is_some_and(|r| now - c.last_used >= r))
        };
        if !self.clips.iter().any(|c| expired(c)) {
            return Vec::new();
        }
        self.touch();
        let (gone, keep): (Vec<Arc<Clip>>, Vec<Arc<Clip>>) = std::mem::take(&mut self.clips)
            .into_iter()
            .partition(|c| expired(c));
        self.bytes = keep.iter().map(|c| c.mem_size()).sum();
        self.clips = keep.into();
        gone
    }

    pub fn set_limits(&mut self, limits: Limits) -> Vec<Arc<Clip>> {
        self.limits = limits;
        self.enforce()
    }

    /// Evict the oldest unpinned clips while over the count or byte budget.
    fn enforce(&mut self) -> Vec<Arc<Clip>> {
        let mut evicted = Vec::new();
        if self.clips.len() > self.limits.max_items || self.bytes > self.limits.ram_bytes {
            self.touch();
        }
        while self.clips.len() > self.limits.max_items || self.bytes > self.limits.ram_bytes {
            let Some(i) = self.clips.iter().rposition(|c| !c.pinned) else {
                break;
            };
            let c = self.clips.remove(i).expect("index in range");
            self.bytes -= c.mem_size();
            evicted.push(c);
        }
        evicted
    }

    /// Clips passing `filter`, best fuzzy match first (recency order when `query` is empty).
    pub fn search(&self, filter: Filter, query: &str) -> Vec<&Arc<Clip>> {
        let q = kestrel_core::PreparedQuery::new(query);
        let candidates = self.clips.iter().filter(|c| filter.accepts(c));
        if q.is_empty() {
            return candidates.collect();
        }
        let mut hits: Vec<(i32, usize, &Arc<Clip>)> = candidates
            .enumerate()
            .filter_map(|(i, c)| {
                let body = if c.concealed {
                    ""
                } else {
                    let mut end = c.text.len().min(2048);
                    while !c.text.is_char_boundary(end) {
                        end -= 1;
                    }
                    &c.text[..end]
                };
                let best = [q.score(body), q.score(&c.app_name)]
                    .into_iter()
                    .flatten()
                    .map(|m| m.score)
                    .max()?;
                Some((best, i, c))
            })
            .collect();
        hits.sort_by_key(|(score, i, _)| (std::cmp::Reverse(*score), *i));
        hits.into_iter().map(|(_, _, c)| c).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> NewClip {
        NewClip {
            kind: Some(Kind::Text),
            hash: hash_bytes(&[s.as_bytes()]),
            text: s.into(),
            byte_len: s.len() as u64,
            app_id: "com.example".into(),
            app_name: "Example".into(),
            ..Default::default()
        }
    }

    fn texts(h: &History) -> Vec<&str> {
        h.iter().map(|c| &*c.text).collect()
    }

    #[test]
    fn newest_first_and_dedupe_moves_to_top() {
        let mut h = History::new(Limits::default());
        let a = h.push(text("a"), 1).id;
        h.push(text("b"), 2);
        let again = h.push(text("a"), 3);
        assert!(again.bumped);
        assert_eq!(again.id, a);
        assert_eq!(texts(&h), ["a", "b"]);
        assert_eq!(h.get(a).unwrap().last_used, 3);
    }

    #[test]
    fn count_limit_evicts_oldest_unpinned() {
        let mut h = History::new(Limits {
            max_items: 3,
            ..Limits::default()
        });
        let first = h.push(text("1"), 1).id;
        h.set_pinned(first, true).unwrap();
        h.push(text("2"), 2);
        h.push(text("3"), 3);
        let r = h.push(text("4"), 4);
        assert_eq!(r.evicted.len(), 1);
        assert_eq!(&*r.evicted[0].text, "2");
        assert_eq!(texts(&h), ["4", "3", "1"]);
    }

    #[test]
    fn byte_budget_is_enforced() {
        let one = History::new(Limits::default()).push(text("x"), 0);
        assert!(one.evicted.is_empty());
        let big = "y".repeat(1000);
        let mut h = History::new(Limits {
            ram_bytes: 3000,
            ..Limits::default()
        });
        for i in 0..10 {
            h.push(text(&format!("{big}{i}")), i);
        }
        assert!(h.bytes() <= 3000);
        assert!(h.len() >= 2);
        let total: usize = h.iter().map(|c| c.mem_size()).sum();
        assert_eq!(total, h.bytes());
    }

    #[test]
    fn pin_slots_are_limited() {
        let mut h = History::new(Limits {
            max_pinned: 1,
            ..Limits::default()
        });
        let a = h.push(text("a"), 1).id;
        let b = h.push(text("b"), 2).id;
        assert!(h.set_pinned(a, true).is_ok());
        assert_eq!(h.set_pinned(b, true), Err(PinsFull));
        assert!(h.set_pinned(a, false).is_ok());
        assert!(h.set_pinned(b, true).is_ok());
        assert_eq!(h.pinned_count(), 1);
    }

    #[test]
    fn prune_respects_pins_and_concealed_ttl() {
        let mut h = History::new(Limits::default());
        let old = h.push(text("old"), 0).id;
        let pinned = h.push(text("pinned"), 0).id;
        h.set_pinned(pinned, true).unwrap();
        let mut secret = text("hunter2");
        secret.concealed = true;
        h.push(secret, 100);
        h.push(text("fresh"), 100);
        let gone = h.prune(120, Some(50), 60);
        assert_eq!(gone.iter().map(|c| c.id).collect::<Vec<_>>(), [old]);
        let gone = h.prune(161, Some(500), 60);
        assert_eq!(&*gone[0].text, "hunter2");
        assert_eq!(texts(&h), ["fresh", "pinned"]);
    }

    #[test]
    fn clear_keeps_pins_and_resets_bytes() {
        let mut h = History::new(Limits::default());
        let a = h.push(text("a"), 1).id;
        h.push(text("b"), 2);
        h.set_pinned(a, true).unwrap();
        assert_eq!(h.clear(true).len(), 1);
        assert_eq!(texts(&h), ["a"]);
        assert_eq!(h.bytes(), h.get(a).unwrap().mem_size());
        h.clear(false);
        assert!(h.is_empty());
        assert_eq!(h.bytes(), 0);
    }

    #[test]
    fn search_filters_and_ranks() {
        let mut h = History::new(Limits::default());
        h.push(text("cargo build --release"), 1);
        let mut link = text("https://github.com/zed-industries/zed");
        link.kind = Some(Kind::Link);
        h.push(link, 2);
        h.push(text("something else"), 3);
        let hits = h.search(Filter::All, "cargo rel");
        assert_eq!(&*hits[0].text, "cargo build --release");
        assert_eq!(h.search(Filter::Links, "").len(), 1);
        assert!(h.search(Filter::All, "zzzz").is_empty());
        assert_eq!(h.search(Filter::All, "").len(), 3);
    }

    #[test]
    fn generation_changes_on_every_mutation() {
        let mut h = History::new(Limits::default());
        let mut last = h.generation();
        let mut changed = |h: &History| {
            let g = h.generation();
            let moved = g != last;
            last = g;
            moved
        };
        let a = h.push(text("a"), 1).id;
        assert!(changed(&h));
        h.bump(a, 2);
        assert!(changed(&h));
        h.set_pinned(a, true).unwrap();
        assert!(changed(&h));
        assert!(h.get(a).unwrap().pinned);
        let _ = h.search(Filter::All, "a");
        assert!(!changed(&h));
        h.remove(a);
        assert!(changed(&h));
        assert_ne!(History::new(Limits::default()).generation(), last);
    }

    #[test]
    fn restore_orders_by_recency_and_continues_ids() {
        let mut src = History::new(Limits::default());
        src.push(text("a"), 5);
        src.push(text("b"), 9);
        let mut saved: Vec<Clip> = src.iter().map(|c| (**c).clone()).collect();
        saved.reverse();
        let mut h = History::new(Limits::default());
        h.restore(saved);
        assert_eq!(texts(&h), ["b", "a"]);
        let id = h.push(text("c"), 10).id;
        assert_eq!(id, 3);
    }

    #[test]
    fn truncation_is_char_safe() {
        let mut s = "ééé".to_string();
        assert!(truncate_inline(&mut s, 3));
        assert_eq!(s, "é");
        let mut short = "ok".to_string();
        assert!(!truncate_inline(&mut short, 10));
    }
}
