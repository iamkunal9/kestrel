//! Matching over installed apps (a few hundred): prefix, word prefix, acronym
//! ("vsc" → Visual Studio Code), substring and fuzzy. Scores use the same tier scale as
//! file results ([`crate::query::TIER`]).

use crate::index::lower_name;
use crate::query::{TIER, Tier, fuzzy_score, is_boundary};
use kestrel_platform::fsindex::AppInfo;

struct Prepared {
    /// Lowercase display name, and lowercase bundle file stem when it differs.
    names: Vec<(String, Option<String>)>,
    /// Initials of the words of the display name ("vsc").
    acronym: String,
}

fn prepare(app: &AppInfo) -> Prepared {
    let mut names = Vec::with_capacity(2);
    let mut push = |orig: &str| {
        let lower = lower_name(orig);
        if !names.iter().any(|(l, _)| *l == lower) {
            names.push((lower.clone(), (lower != orig).then(|| orig.to_owned())));
        }
    };
    push(&app.name);
    if let Some(stem) = app.path.file_stem().and_then(|s| s.to_str()) {
        push(stem);
    }
    let (lower, orig) = &names[0];
    let acronym = word_starts(lower.as_bytes(), orig.as_deref())
        .into_iter()
        .filter_map(|p| lower.as_bytes().get(p).copied())
        .filter(u8::is_ascii_alphanumeric)
        .map(char::from)
        .collect();
    Prepared { names, acronym }
}

fn word_starts(lower: &[u8], orig: Option<&str>) -> Vec<usize> {
    (0..lower.len())
        .filter(|&p| {
            lower[p].is_ascii_alphanumeric()
                && is_boundary(lower, orig, p)
                && !(p > 0 && lower[p - 1].is_ascii_digit() && lower[p].is_ascii_digit())
        })
        .collect()
}

/// An app match: `index` into [`AppIndex::apps`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppHit {
    pub index: usize,
    pub score: i64,
    pub tier: Tier,
}

/// The installed apps, prepared for matching.
pub struct AppIndex {
    apps: Vec<AppInfo>,
    prepared: Vec<Prepared>,
}

impl AppIndex {
    pub fn new(apps: Vec<AppInfo>) -> Self {
        let prepared = apps.iter().map(prepare).collect();
        Self { apps, prepared }
    }

    pub fn apps(&self) -> &[AppInfo] {
        &self.apps
    }

    /// Apps matching `query`, best first, at most `limit`.
    pub fn search(&self, query: &str, limit: usize) -> Vec<AppHit> {
        let q = lower_name(query.trim());
        if q.is_empty() {
            return Vec::new();
        }
        let tokens: Vec<&str> = q.split_whitespace().collect();
        let mut hits: Vec<AppHit> = self
            .prepared
            .iter()
            .enumerate()
            .filter_map(|(index, p)| {
                let (tier, quality) = p
                    .names
                    .iter()
                    .filter_map(|(lower, orig)| match_name(lower, orig.as_deref(), &q, &tokens))
                    .chain(match_acronym(&p.acronym, &q))
                    .max()?;
                let len = p.names[0].0.len() as i64;
                let score = tier as i64 * TIER + quality * 1_000_000 + (1_000 - len * 10).max(0);
                Some(AppHit { index, score, tier })
            })
            .collect();
        hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
        hits.truncate(limit);
        hits
    }
}

/// `(tier, quality 0..=99)` of `q` against one lowercase name.
fn match_name(lower: &str, orig: Option<&str>, q: &str, tokens: &[&str]) -> Option<(Tier, i64)> {
    let name = lower.as_bytes();
    if lower == q {
        return Some((Tier::Exact, 99));
    }
    if lower.starts_with(q) {
        return Some((Tier::Prefix, 90));
    }
    let starts = word_starts(name, orig);
    if starts.iter().any(|&p| name[p..].starts_with(q.as_bytes())) {
        return Some((Tier::Boundary, 80));
    }
    // Every token starts a word ("stu code" → Visual Studio Code).
    if tokens.len() > 1
        && tokens
            .iter()
            .all(|t| starts.iter().any(|&p| name[p..].starts_with(t.as_bytes())))
    {
        return Some((Tier::Boundary, 70));
    }
    if lower.contains(q) {
        return Some((Tier::Substring, 50));
    }
    let compact: String = tokens.concat();
    fuzzy_score(name, orig, compact.as_bytes()).map(|s| (Tier::Fuzzy, s.min(99)))
}

fn match_acronym(acronym: &str, q: &str) -> Option<(Tier, i64)> {
    if q.len() < 2 || q.contains(' ') {
        return None;
    }
    if acronym == q {
        Some((Tier::Boundary, 75))
    } else if acronym.starts_with(q) {
        Some((Tier::Boundary, 60))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn app(name: &str) -> AppInfo {
        AppInfo {
            name: name.into(),
            bundle_id: None,
            path: PathBuf::from(format!("/Applications/{name}.app")),
        }
    }

    fn idx() -> AppIndex {
        AppIndex::new(vec![
            app("Visual Studio Code"),
            app("Google Chrome"),
            app("Chess"),
            app("Calculator"),
            app("Calendar"),
            app("System Settings"),
            app("Safari"),
            app("Terminal"),
            app("iTerm"),
            app("Screenshot"),
        ])
    }

    fn names(i: &AppIndex, q: &str) -> Vec<String> {
        i.search(q, 10)
            .into_iter()
            .map(|h| i.apps()[h.index].name.clone())
            .collect()
    }

    #[test]
    fn acronyms_and_word_prefixes() {
        let i = idx();
        assert_eq!(names(&i, "vsc")[0], "Visual Studio Code");
        assert_eq!(names(&i, "chr")[0], "Google Chrome");
        assert_eq!(names(&i, "gc")[0], "Google Chrome");
        assert_eq!(names(&i, "ss")[0], "System Settings");
        assert_eq!(names(&i, "studio code")[0], "Visual Studio Code");
        assert_eq!(names(&i, "term")[0], "Terminal", "prefix beats camel hump");
        assert!(names(&i, "term").contains(&"iTerm".to_string()));
    }

    #[test]
    fn prefix_beats_fuzzy() {
        let i = idx();
        let r = names(&i, "cal");
        assert_eq!(
            r[..2],
            ["Calendar", "Calculator"],
            "both prefix; shorter first"
        );
        let r = names(&i, "sfr");
        assert_eq!(r[0], "Safari", "fuzzy still finds it");
        let hits = i.search("saf", 10);
        assert_eq!(hits[0].tier, Tier::Prefix);
        assert!(i.search("zzz", 10).is_empty());
        assert!(i.search("  ", 10).is_empty());
        assert_eq!(names(&i, "SAFARI"), ["Safari"]);
    }
}
