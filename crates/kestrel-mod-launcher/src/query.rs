//! Query parsing, matching and ranking (ADR-0072).
//!
//! The query is split on whitespace; every token must match (AND, case-insensitive).
//! The longest token is found in the names section with `memchr::memmem`; the others
//! are checked inside the same name. A token with `/` also matches against the parent
//! path; a `.ext` token matches the extension. When fewer than [`FUZZY_BELOW`] results
//! come back, a fuzzy subsequence pass runs behind a 64-bit letters-present mask.

use crate::index::{Index, lower_name};
use crate::overlay::View;
use kestrel_platform::fsindex::EntryKind;
use memchr::memmem;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Score units: one match tier. Everything below a tier is a tie-breaker.
pub const TIER: i64 = 100_000_000;
/// Run the fuzzy pass when the exact pass found fewer results than this.
pub const FUZZY_BELOW: usize = 20;
/// Default number of results.
pub const DEFAULT_LIMIT: usize = 50;
/// 1–2 character queries stop after this many accepted matches (entries are in
/// breadth-first order, so the shallowest ones are kept).
const SHORT_CAP: usize = 2_000;
/// Hidden entries (dotfiles inside indexed folders) are demoted two tiers, not excluded.
const HIDDEN_PENALTY: i64 = 2 * TIER;
/// The fuzzy pass stops after this many matches (shallowest first, BFS order).
const FUZZY_CAP: usize = 5_000;
/// Check the cancel flag every this many candidates.
const CANCEL_EVERY: usize = 1024;

/// How well a token matched a name, best last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Fuzzy = 0,
    Substring = 1,
    /// Starts at a word boundary (after space `-` `_` `.` or a camelCase hump).
    Boundary = 2,
    Prefix = 3,
    /// The name without its extension equals the token (`readme` → `README.md`).
    StemExact = 4,
    Exact = 5,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// Lowercase bytes the name must contain.
    pub needle: Vec<u8>,
    /// With `/`: the parent path (lowercase, `/`-terminated) must contain this.
    pub dir: Option<Vec<u8>>,
    /// Token ended in `/`: only directories and bundles match.
    pub dir_only: bool,
    /// `.ext` token: the name must end with it (or start with it, for dotfiles).
    pub ext: bool,
}

/// A parsed query.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub tokens: Vec<Token>,
    /// Index of the token scanned for (the longest).
    primary: usize,
}

impl Query {
    pub fn parse(s: &str) -> Self {
        let lower = lower_name(s);
        let mut tokens = Vec::new();
        for t in lower.split_whitespace() {
            if t.contains('/') {
                let dir_only = t.ends_with('/');
                let t = t.trim_end_matches('/');
                let (dir, name) = match t.rsplit_once('/') {
                    Some((d, n)) => (d, n),
                    None => ("", t),
                };
                if name.is_empty() {
                    continue;
                }
                tokens.push(Token {
                    needle: name.as_bytes().to_vec(),
                    dir: (!dir.is_empty()).then(|| format!("{dir}/").into_bytes()),
                    dir_only,
                    ext: false,
                });
            } else {
                let ext = t.len() >= 2 && t.starts_with('.') && !t[1..].contains('.');
                tokens.push(Token {
                    needle: t.as_bytes().to_vec(),
                    dir: None,
                    dir_only: false,
                    ext,
                });
            }
        }
        // Longest needle; on a tie prefer a name token over an extension.
        let primary = tokens
            .iter()
            .enumerate()
            .max_by_key(|(i, t)| (t.needle.len(), !t.ext, Reverse(*i)))
            .map_or(0, |(i, _)| i);
        Self { tokens, primary }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// One token of 1–2 characters: only prefix and word-boundary matches, bounded.
    pub fn is_short(&self) -> bool {
        self.tokens.len() == 1 && self.tokens[0].needle.len() <= 2
    }

    fn fuzzy_token(&self) -> Option<&Token> {
        let names: Vec<&Token> = self.tokens.iter().filter(|t| !t.ext).collect();
        match names.as_slice() {
            [t] if t.dir.is_none() && !t.dir_only && t.needle.len() >= 3 => Some(t),
            _ => None,
        }
    }
}

// --------------------------------------------------------------------- matching helpers

fn is_separator(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'-'
            | b'_'
            | b'.'
            | b'('
            | b')'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'+'
            | b','
            | b'@'
            | b'#'
            | b'&'
            | b'/'
    )
}

/// True when position `p` of the lowercase `name` starts a word. `orig` is the
/// original-case name, used for camelCase humps when it lines up byte for byte.
pub(crate) fn is_boundary(name: &[u8], orig: Option<&str>, p: usize) -> bool {
    if p == 0 {
        return true;
    }
    if is_separator(name[p - 1]) {
        return true;
    }
    if let Some(o) = orig.map(str::as_bytes)
        && o.len() == name.len()
    {
        let (prev, cur) = (o[p - 1], o[p]);
        if cur.is_ascii_uppercase() && (prev.is_ascii_lowercase() || prev.is_ascii_digit()) {
            return true;
        }
    }
    // Letter after a digit run ("2024report").
    name[p - 1].is_ascii_digit() && name[p].is_ascii_alphabetic()
}

/// Tier of `needle` in `name`, or `None` when it does not occur. `orig` (the
/// original-case name, for camelCase humps) is only fetched when it can matter.
pub(crate) fn tier_of<'a>(
    name: &[u8],
    orig: impl FnOnce() -> Option<&'a str>,
    needle: &[u8],
    finder: &memmem::Finder<'_>,
) -> Option<Tier> {
    if name == needle {
        return Some(Tier::Exact);
    }
    if name.starts_with(needle) {
        let rest = &name[needle.len()..];
        if rest.first() == Some(&b'.') && !rest[1..].contains(&b'.') && rest.len() > 1 {
            return Some(Tier::StemExact);
        }
        return Some(Tier::Prefix);
    }
    let mut first = None;
    for p in finder.find_iter(name) {
        if is_boundary(name, None, p) {
            return Some(Tier::Boundary);
        }
        first.get_or_insert(p);
    }
    let first = first?;
    let orig = orig();
    if orig.is_some()
        && finder
            .find_iter(&name[first..])
            .any(|p| is_boundary(name, orig, first + p))
    {
        return Some(Tier::Boundary);
    }
    Some(Tier::Substring)
}

/// Fuzzy subsequence score of `needle` in `name` (higher is better), or `None` when
/// `needle` is not a subsequence. Rewards word starts and consecutive runs.
pub(crate) fn fuzzy_score(name: &[u8], orig: Option<&str>, needle: &[u8]) -> Option<i64> {
    if needle.is_empty() || needle.len() > name.len() {
        return None;
    }
    let mut score = 0i64;
    let mut pos = 0usize;
    let mut prev: Option<usize> = None;
    for (k, &c) in needle.iter().enumerate() {
        // Continue a run if possible, else prefer a later occurrence at a word start as
        // long as the rest of the needle still fits after it; else the first occurrence.
        let first = name[pos..].iter().position(|&b| b == c)? + pos;
        let rest = &needle[k + 1..];
        let boundary = name[first..]
            .iter()
            .enumerate()
            .filter(|&(_, &b)| b == c)
            .map(|(i, _)| first + i)
            .find(|&i| is_boundary(name, orig, i) && is_subsequence(&name[i + 1..], rest));
        let at = match (prev, boundary) {
            (Some(p), _) if first == p + 1 => first,
            (_, Some(b)) => b,
            _ => first,
        };
        score += 10;
        if is_boundary(name, orig, at) {
            score += 30;
        }
        if prev.is_some_and(|p| at == p + 1) {
            score += 20;
        }
        if let Some(p) = prev {
            score -= ((at - p - 1) as i64).min(10);
        }
        prev = Some(at);
        pos = at + 1;
    }
    Some(score.max(1))
}

fn is_subsequence(hay: &[u8], needle: &[u8]) -> bool {
    let mut it = hay.iter();
    needle.iter().all(|c| it.any(|b| b == c))
}

/// Bit set of the byte classes present in `s` (letters, digits, a few separators).
pub fn letter_mask(s: &[u8]) -> u64 {
    let mut m = 0u64;
    for &b in s {
        let bit = match b {
            b'a'..=b'z' => b - b'a',
            b'0'..=b'9' => 26 + (b - b'0'),
            b'.' => 36,
            b'-' => 37,
            b'_' => 38,
            b' ' => 39,
            0x80.. => 63,
            _ => 40 + b % 23,
        };
        m |= 1 << bit;
    }
    m
}

/// Letters-present masks for every base entry, for the fuzzy pass. Optional and
/// droppable: 8 bytes per entry of heap, built on the first fuzzy query.
pub struct FuzzyMasks(Vec<u64>);

impl FuzzyMasks {
    pub fn build(index: &Index) -> Self {
        Self(
            (0..index.len())
                .map(|id| letter_mask(index.name_lower(id)))
                .collect(),
        )
    }

    pub fn heap_bytes(&self) -> usize {
        self.0.len() * 8
    }
}

// -------------------------------------------------------------------------- scoring

fn is_dirish(kind: EntryKind) -> bool {
    matches!(kind, EntryKind::Dir | EntryKind::Bundle)
}

/// Tie-breakers below a tier: shallower path, then directory/bundle, then recency,
/// then shorter name. Always in `0..1_000_000`.
fn minor(view: &View<'_>, id: u32, now: u64, extra_len: usize) -> i64 {
    let depth = i64::from(view.depth(id).min(30));
    let mut m = (30 - depth) * 30_000;
    if is_dirish(view.kind(id)) {
        m += 15_000;
    }
    let mtime = u64::from(view.mtime(id));
    if mtime > 0 && now > 0 {
        // Halves every 30 days (a step function: no float math in the hot loop).
        let periods = now.saturating_sub(mtime) / (30 * 86_400);
        m += 9_999 >> periods.min(14);
    }
    m += 4_999 - (extra_len as i64 * 100).min(4_999);
    m
}

/// A file-index match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHit {
    pub id: u32,
    pub score: i64,
    pub tier: Tier,
}

/// Options for [`search`].
#[derive(Clone, Copy, Debug)]
pub struct SearchOpts {
    pub limit: usize,
    /// Seconds since the epoch, for recency (0 disables it).
    pub now: u64,
}

impl Default for SearchOpts {
    fn default() -> Self {
        Self {
            limit: DEFAULT_LIMIT,
            now: 0,
        }
    }
}

struct Matcher<'q> {
    q: &'q Query,
    finders: Vec<memmem::Finder<'q>>,
    has_dir: bool,
    /// Per `dir` token: directory id → whether its path + `/` contains the token.
    dir_memo: Vec<HashMap<u32, bool>>,
}

/// Whether the lowercase path of directory `dir` plus `/` contains `d`. Memoised per
/// directory: a directory matches when its parent does, or when an occurrence ends in
/// its own name, so each directory costs one short tail check.
fn dir_match(memo: &mut HashMap<u32, bool>, view: &View<'_>, d: &[u8], dir: u32) -> bool {
    let mut chain = Vec::new();
    let mut cur = Some(dir);
    let mut known = false;
    while let Some(c) = cur {
        if let Some(&v) = memo.get(&c) {
            known = v;
            break;
        }
        chain.push(c);
        cur = view.parent(c);
    }
    for &c in chain.iter().rev() {
        known = known || tail_contains(view, c, d);
        memo.insert(c, known);
    }
    known
}

/// Does `d` occur in the path of `c` + `/` ending inside `c`'s own name + `/`?
fn tail_contains(view: &View<'_>, c: u32, d: &[u8]) -> bool {
    let name = view.name_lower(c);
    let need = d.len().saturating_sub(1);
    let mut parts = Vec::new();
    let mut have = 0;
    let mut cur = view.parent(c);
    while have < need {
        let Some(a) = cur else { break };
        have += view.name_lower(a).len() + 1;
        parts.push(a);
        cur = view.parent(a);
    }
    let mut buf = Vec::with_capacity(have + name.len() + 1);
    for &a in parts.iter().rev() {
        buf.extend_from_slice(view.name_lower(a));
        if buf.last() != Some(&b'/') {
            buf.push(b'/');
        }
    }
    buf.extend_from_slice(name);
    if buf.last() != Some(&b'/') {
        buf.push(b'/');
    }
    let tail = &buf[buf.len().saturating_sub(need + name.len() + 1)..];
    memmem::find(tail, d).is_some()
}

/// Outcome of matching one entry.
enum Eval {
    NoMatch,
    /// Matches, but cannot beat the current top-K floor; not scored further.
    Dominated(Tier),
    Scored(i64, Tier),
}

/// Largest value of [`minor`] beyond its depth part.
const MINOR_REST_MAX: i64 = 15_000 + 9_999 + 4_999;

impl<'q> Matcher<'q> {
    fn new(q: &'q Query) -> Self {
        let finders = q
            .tokens
            .iter()
            .map(|t| memmem::Finder::new(&t.needle))
            .collect();
        Self {
            q,
            finders,
            has_dir: q.tokens.iter().any(|t| t.dir.is_some()),
            dir_memo: vec![HashMap::new(); q.tokens.iter().filter(|t| t.dir.is_some()).count()],
        }
    }

    fn dir_ok(&mut self, view: &View<'_>, id: u32) -> bool {
        let Some(parent) = view.parent(id) else {
            return false;
        };
        let mut k = 0;
        for t in &self.q.tokens {
            if let Some(d) = &t.dir {
                if !dir_match(&mut self.dir_memo[k], view, d, parent) {
                    return false;
                }
                k += 1;
            }
        }
        true
    }

    /// Match entry `id` against every token. `floor`: the score to beat when the
    /// top-K is full.
    fn eval(&mut self, view: &View<'_>, id: u32, now: u64, floor: Option<i64>) -> Eval {
        let name = view.name_lower(id);
        let kind = view.kind(id);
        let mut tmin = Tier::Exact;
        let mut tsum = 0i64;
        let mut any = false;
        for (t, f) in self.q.tokens.iter().zip(&self.finders) {
            if t.ext {
                if !(name.ends_with(&t.needle) || name.starts_with(&t.needle)) {
                    return Eval::NoMatch;
                }
                continue;
            }
            if t.dir_only && !is_dirish(kind) {
                return Eval::NoMatch;
            }
            let Some(tier) = tier_of(name, || view.original_name(id), &t.needle, f) else {
                return Eval::NoMatch;
            };
            any = true;
            tmin = tmin.min(tier);
            tsum += tier as i64;
        }
        if !any {
            tmin = Tier::Substring;
            tsum = Tier::Substring as i64;
        }
        if self.has_dir && !self.dir_ok(view, id) {
            return Eval::NoMatch;
        }
        let mut major = tmin as i64 * TIER + tsum.min(99) * 1_000_000;
        if view.hidden(id) {
            major -= HIDDEN_PENALTY;
        }
        // Upper bound of `minor` from the depth alone (cheap), to skip the rest.
        let depth_part = (30 - i64::from(view.depth(id).min(30))) * 30_000;
        if floor.is_some_and(|f| major + depth_part + MINOR_REST_MAX <= f) {
            return Eval::Dominated(tmin);
        }
        let extra = name
            .len()
            .saturating_sub(self.q.tokens[self.q.primary].needle.len());
        Eval::Scored(major + minor(view, id, now, extra), tmin)
    }
}

/// Keeps the best `limit` hits.
struct TopK {
    limit: usize,
    heap: BinaryHeap<Reverse<(i64, Reverse<u32>, Tier)>>,
}

impl TopK {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            heap: BinaryHeap::with_capacity(limit + 1),
        }
    }
    fn push(&mut self, id: u32, score: i64, tier: Tier) {
        if self.limit == 0 {
            return;
        }
        if self.heap.len() == self.limit {
            let Some(Reverse((worst, _, _))) = self.heap.peek() else {
                return;
            };
            if score <= *worst {
                return;
            }
            self.heap.pop();
        }
        self.heap.push(Reverse((score, Reverse(id), tier)));
    }
    /// The score a new hit must beat, once full.
    fn floor(&self) -> Option<i64> {
        if self.heap.len() < self.limit {
            return None;
        }
        self.heap.peek().map(|Reverse((s, _, _))| *s)
    }
    fn into_sorted(self) -> Vec<FileHit> {
        let mut v: Vec<FileHit> = self
            .heap
            .into_iter()
            .map(|Reverse((score, Reverse(id), tier))| FileHit { id, score, tier })
            .collect();
        v.sort_by(|a, b| b.score.cmp(&a.score).then(a.id.cmp(&b.id)));
        v
    }
}

/// Search base + overlay. `masks`: `None` disables the fuzzy pass; otherwise the masks
/// are built in the lock on first need. Returns hits best first; empty when cancelled.
pub fn search(
    view: View<'_>,
    q: &Query,
    opts: &SearchOpts,
    masks: Option<&OnceLock<FuzzyMasks>>,
    cancel: &AtomicBool,
) -> Vec<FileHit> {
    if q.is_empty() || opts.limit == 0 {
        return Vec::new();
    }
    let mut m = Matcher::new(q);
    let short = q.is_short();
    let cap = if short {
        SHORT_CAP.max(opts.limit)
    } else {
        usize::MAX
    };
    let mut top = TopK::new(opts.limit);
    let mut accepted = 0usize;
    let mut seen = 0usize;
    // Only needed (to skip them in the fuzzy pass) while there are few.
    let mut found: Vec<u32> = Vec::new();
    let mut consider = |id: u32, top: &mut TopK| -> bool {
        seen += 1;
        if seen.is_multiple_of(CANCEL_EVERY) && cancel.load(Ordering::Relaxed) {
            return false;
        }
        if !view.is_alive(id) || view.is_root(id) {
            return true;
        }
        let tier = match m.eval(&view, id, opts.now, top.floor()) {
            Eval::NoMatch => return true,
            Eval::Dominated(t) => t,
            Eval::Scored(score, t) => {
                if !(short && t < Tier::Boundary) {
                    top.push(id, score, t);
                }
                t
            }
        };
        if short && tier < Tier::Boundary {
            return true;
        }
        accepted += 1;
        if found.len() < FUZZY_BELOW {
            found.push(id);
        }
        accepted < cap
    };

    // Base: scan the names section for the primary token.
    let base = view.base;
    let blob = base.names_blob();
    let primary = &q.tokens[q.primary].needle;
    let finder = memmem::Finder::new(primary);
    let mut pos = 0usize;
    let mut lo = 0u32;
    let mut go = true;
    while go && pos < blob.len() {
        let Some(rel) = finder.find(&blob[pos..]) else {
            break;
        };
        let id = base.entry_at(pos + rel, lo);
        lo = id;
        pos = base.name_range(id).end + 1;
        go = consider(id, &mut top);
    }
    // Overlay entries.
    let mut id = base.len();
    while go && id < view.id_end() {
        if finder.find(view.name_lower(id)).is_some() {
            go = consider(id, &mut top);
        }
        id += 1;
    }
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    // Fuzzy fallback.
    if found.len() < FUZZY_BELOW
        && let (Some(lock), Some(tok)) = (masks, q.fuzzy_token())
    {
        let masks = lock.get_or_init(|| FuzzyMasks::build(base));
        let qmask = letter_mask(&tok.needle);
        let exts: Vec<&Token> = q.tokens.iter().filter(|t| t.ext).collect();
        let mut matched = 0usize;
        for id in 0..view.id_end() {
            if matched >= FUZZY_CAP {
                break;
            }
            if id.is_multiple_of(CANCEL_EVERY as u32) && cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let mask = match masks.0.get(id as usize) {
                Some(&m) if id < base.len() => m,
                _ => letter_mask(view.name_lower(id)),
            };
            if mask & qmask != qmask {
                continue;
            }
            let name = view.name_lower(id);
            if found.contains(&id) || !view.is_alive(id) || view.is_root(id) {
                continue;
            }
            if !is_subsequence(name, &tok.needle)
                || !exts
                    .iter()
                    .all(|t| name.ends_with(&t.needle) || name.starts_with(&t.needle))
            {
                continue;
            }
            let Some(fs) = fuzzy_score(name, view.original_name(id), &tok.needle) else {
                continue;
            };
            matched += 1;
            let extra = name.len().saturating_sub(tok.needle.len());
            let mut score = fs.min(999) * 100_000 + minor(&view, id, opts.now, extra);
            if view.hidden(id) {
                score -= HIDDEN_PENALTY;
            }
            top.push(id, score, Tier::Fuzzy);
        }
    }
    top.into_sorted()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{Rng, e, tempdir::TempDir};
    use crate::index::{self, IndexMeta};
    use crate::overlay::Overlay;
    use EntryKind::*;
    use kestrel_platform::fsindex::{NO_PARENT, WalkEntry};
    use std::path::Path;
    use std::time::Instant;

    fn fixture() -> (TempDir, Index) {
        let entries = vec![
            e(NO_PARENT, "/r", Dir, 0),              // 0
            e(0, "README.md", File, 100),            // 1
            e(0, "src", Dir, 100),                   // 2
            e(2, "thread_pool.rs", File, 100),       // 3
            e(2, "main.rs", File, 100),              // 4
            e(0, "Docs", Dir, 100),                  // 5
            e(5, "old", Dir, 100),                   // 6
            e(6, "README.md", File, 100),            // 7 deeper duplicate
            e(5, "my-reading-list.txt", File, 100),  // 8 word boundary
            e(5, "MyReadingNotes.txt", File, 100),   // 9 camel hump
            e(0, "read", Dir, 100),                  // 10 exact
            e(0, ".readrc", File, 100),              // 11 hidden
            e(5, "Quarterly Report.pdf", File, 100), // 12
            e(5, "notes.md", File, 100),             // 13
            e(2, "lib.rs", File, 100),               // 14
            e(0, "Projects", Dir, 100),              // 15
            e(15, "kestrel", Dir, 100),              // 16
            e(16, "notes.md", File, 100),            // 17
        ];
        let d = TempDir::new();
        let p = d.path().join("idx");
        index::write(&p, &entries, &IndexMeta::default()).unwrap();
        let idx = Index::open(&p).unwrap();
        (d, idx)
    }

    fn run(idx: &Index, q: &str) -> Vec<String> {
        let ov = Overlay::new(idx);
        let v = View::new(idx, &ov);
        let masks = OnceLock::new();
        search(
            v,
            &Query::parse(q),
            &SearchOpts::default(),
            Some(&masks),
            &AtomicBool::new(false),
        )
        .into_iter()
        .map(|h| v.full_path(h.id).to_string_lossy().into_owned())
        .collect()
    }

    #[test]
    fn parse_tokens() {
        let q = Query::parse("  Docs/Rea  .MD x ");
        assert_eq!(q.tokens.len(), 3);
        assert_eq!(q.tokens[0].needle, b"rea");
        assert_eq!(q.tokens[0].dir.as_deref(), Some(&b"docs/"[..]));
        assert!(q.tokens[1].ext);
        assert_eq!(q.tokens[q.primary].needle, b"rea");
        assert!(Query::parse("ab").is_short());
        assert!(!Query::parse("abc").is_short());
        assert!(Query::parse("   ").is_empty());
        let q = Query::parse("src/");
        assert!(q.tokens[0].dir_only);
        assert_eq!(q.tokens[0].needle, b"src");
    }

    #[test]
    fn ranking_order() {
        let (_d, idx) = fixture();
        let r = run(&idx, "read");
        assert_eq!(
            r,
            [
                "/r/read",                     // exact
                "/r/README.md",                // stem exact, shallow
                "/r/Docs/old/README.md",       // stem exact, deeper
                "/r/Docs/MyReadingNotes.txt",  // camel hump (shorter name)
                "/r/Docs/my-reading-list.txt", // word boundary
                "/r/src/thread_pool.rs",       // substring
                "/r/.readrc",                  // hidden: demoted
            ]
        );
    }

    #[test]
    fn multi_token_path_and_ext() {
        let (_d, idx) = fixture();
        assert_eq!(run(&idx, "rep quart"), ["/r/Docs/Quarterly Report.pdf"]);
        assert_eq!(run(&idx, "kestrel/notes"), ["/r/Projects/kestrel/notes.md"]);
        assert_eq!(
            run(&idx, "notes .md"),
            ["/r/Docs/notes.md", "/r/Projects/kestrel/notes.md"]
        );
        let rs = run(&idx, ".rs");
        assert_eq!(rs.len(), 3);
        assert!(rs.iter().all(|p| p.ends_with(".rs")));
        assert_eq!(run(&idx, "src/"), ["/r/src"]);
        assert!(run(&idx, "zzz").is_empty());
    }

    #[test]
    fn short_queries_only_boundaries() {
        let (_d, idx) = fixture();
        let r = run(&idx, "re");
        // "thread" contains "re" mid-word: excluded for short queries.
        assert!(!r.iter().any(|p| p.contains("thread")));
        assert!(r.iter().any(|p| p.ends_with("Quarterly Report.pdf")));
        assert_eq!(
            r[..2],
            ["/r/read", "/r/README.md"],
            "prefix; folder first at equal depth"
        );
    }

    #[test]
    fn fuzzy_fallback() {
        let (_d, idx) = fixture();
        let r = run(&idx, "thpl");
        assert_eq!(r.first().map(String::as_str), Some("/r/src/thread_pool.rs"));
        let r = run(&idx, "qrtrpt");
        assert_eq!(r, ["/r/Docs/Quarterly Report.pdf"]);
    }

    #[test]
    fn sees_overlay_and_tombstones() {
        let (_d, idx) = fixture();
        let mut ov = Overlay::new(&idx);
        let src = 2;
        ov.add(&idx, src, "Reader.rs", File, 1);
        ov.tombstone(&idx, 1); // /r/README.md
        let v = View::new(&idx, &ov);
        let hits = search(
            v,
            &Query::parse("read"),
            &SearchOpts::default(),
            None,
            &AtomicBool::new(false),
        );
        let paths: Vec<_> = hits.iter().map(|h| v.full_path(h.id)).collect();
        assert!(paths.contains(&Path::new("/r/src/Reader.rs").to_path_buf()));
        assert!(!paths.contains(&Path::new("/r/README.md").to_path_buf()));
    }

    #[test]
    fn limit_and_cancel() {
        let (_d, idx) = fixture();
        let ov = Overlay::new(&idx);
        let v = View::new(&idx, &ov);
        let q = Query::parse("r");
        let opts = SearchOpts { limit: 2, now: 0 };
        assert_eq!(search(v, &q, &opts, None, &AtomicBool::new(false)).len(), 2);
        assert!(search(v, &q, &opts, None, &AtomicBool::new(true)).is_empty());
    }

    #[test]
    fn helpers() {
        assert!(is_boundary(b"myreading", Some("MyReading"), 2));
        assert!(!is_boundary(b"thread", None, 2));
        assert!(is_boundary(b"a-b", None, 2));
        assert!(fuzzy_score(b"visual studio code", None, b"vsc").is_some());
        assert!(fuzzy_score(b"abc", None, b"abd").is_none());
        assert!(
            fuzzy_score(b"xab_a", None, b"ab").is_some(),
            "boundary jump keeps the rest"
        );
        let a = fuzzy_score(b"thread_pool", None, b"tp").unwrap();
        let b = fuzzy_score(b"tempfile", None, b"tp").unwrap();
        assert!(a > b, "word starts beat scattered letters");
        assert_eq!(letter_mask(b"ab") & letter_mask(b"b"), letter_mask(b"b"));
    }

    /// Synthetic tree of about 600k entries for the timing test (no real file names).
    fn synthetic(n: usize) -> Vec<WalkEntry> {
        const WORDS: &[&str] = &[
            "alpha", "report", "notes", "draft", "invoice", "photo", "project", "budget",
            "summary", "meeting", "design", "final", "backup", "client", "data", "export", "image",
            "video", "music", "script", "config", "readme", "test", "build", "plan", "letter",
            "resume", "travel", "receipt", "scan", "chart", "model",
        ];
        const EXTS: &[&str] = &[
            "txt", "md", "pdf", "png", "jpg", "rs", "py", "js", "docx", "xlsx", "mov", "zip",
        ];
        let mut rng = Rng(0x1234_5678_9abc_def1);
        let mut out = vec![WalkEntry {
            parent: NO_PARENT,
            name: "/Users/synthetic".into(),
            kind: Dir,
            mtime: 1_700_000_000,
        }];
        let mut dirs = vec![0u32];
        while out.len() < n {
            let parent = dirs[rng.below(dirs.len())];
            let mut name = String::new();
            for k in 0..1 + rng.below(3) {
                if k > 0 {
                    name.push(['_', '-', ' '][rng.below(3)]);
                }
                let w = WORDS[rng.below(WORDS.len())];
                if rng.below(4) == 0 {
                    let mut c = w.chars();
                    let first = c.next().unwrap().to_ascii_uppercase();
                    name.push(first);
                    name.push_str(c.as_str());
                } else {
                    name.push_str(w);
                }
            }
            name.push_str(&rng.below(1000).to_string());
            let is_dir = rng.below(7) == 0;
            if !is_dir {
                name.push('.');
                name.push_str(EXTS[rng.below(EXTS.len())]);
            }
            out.push(WalkEntry {
                parent,
                name,
                kind: if is_dir { Dir } else { File },
                mtime: 1_600_000_000 + rng.below(100_000_000) as u32,
            });
            if is_dir {
                dirs.push(out.len() as u32 - 1);
            }
        }
        out
    }

    /// `cargo test --release -p kestrel-mod-launcher -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_600k() {
        let n = 600_000;
        let entries = synthetic(n);
        let d = TempDir::new();
        let p = d.path().join("idx");
        let t = Instant::now();
        index::write(&p, &entries, &IndexMeta::default()).unwrap();
        let write_ms = t.elapsed().as_secs_f64() * 1e3;
        drop(entries);
        let t = Instant::now();
        let idx = Index::open(&p).unwrap();
        let open_ms = t.elapsed().as_secs_f64() * 1e3;
        println!(
            "entries {} file {} bytes ({:.1} B/entry) names {} bytes; write {write_ms:.0} ms, open+validate {open_ms:.1} ms",
            idx.len(),
            idx.byte_len(),
            idx.byte_len() as f64 / f64::from(idx.len()),
            idx.names_blob().len()
        );
        let ov = Overlay::new(&idx);
        let v = View::new(&idx, &ov);
        let masks = OnceLock::new();
        let t = Instant::now();
        let _ = masks.get_or_init(|| FuzzyMasks::build(&idx));
        println!("fuzzy masks: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        let cancel = AtomicBool::new(false);
        let opts = SearchOpts {
            limit: 50,
            now: 1_700_000_000,
        };
        for q in [
            "r",
            "re",
            "rep",
            "repo",
            "repor",
            "report",
            "invoice 12",
            "notes .md",
            "budget/final",
            "xqz",
            "qzvkw",
            "rprt",
            "fnlbdg",
        ] {
            let query = Query::parse(q);
            let mut best = f64::MAX;
            let mut count = 0;
            for _ in 0..5 {
                let t = Instant::now();
                count = search(v, &query, &opts, Some(&masks), &cancel).len();
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
            }
            println!(
                "query {:>2} chars, {} tokens: {best:6.2} ms ({count} hits)",
                q.len(),
                query.tokens.len()
            );
        }
    }
}
