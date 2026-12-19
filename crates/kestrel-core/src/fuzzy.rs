//! Tiny subsequence fuzzy scorer (ADR-0003: hand-rolled instead of a matcher crate).
//!
//! Scores reward consecutive matches, word-boundary starts and prefix matches, which is
//! what makes "ka1" find "Keep Awake · 1 hour". Case-insensitive for ASCII; allocation-free.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    /// Higher is better. Comparable only between results of the same query.
    pub score: i32,
}

/// Returns `None` when `query` is not a subsequence of `text`.
pub fn score(query: &str, text: &str) -> Option<Match> {
    let q = query.trim();
    if q.is_empty() {
        return Some(Match { score: 0 });
    }
    let mut qi = q
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .peekable();
    let mut total = 0i32;
    let mut run = 0i32;
    let mut prev: Option<char> = None;
    let mut first_hit: Option<usize> = None;
    for (idx, ch) in text.chars().enumerate() {
        let Some(&want) = qi.peek() else { break };
        let lower = ch.to_ascii_lowercase();
        if lower == want {
            qi.next();
            first_hit.get_or_insert(idx);
            let boundary = prev.is_none_or(|p| !p.is_alphanumeric())
                || (p_is_lower(prev) && ch.is_uppercase());
            run += 1;
            total += 1 + run * 2 + if boundary { 6 } else { 0 };
        } else {
            run = 0;
        }
        prev = Some(ch);
    }
    if qi.peek().is_some() {
        return None;
    }
    let start_bonus = match first_hit {
        Some(0) => 8,
        Some(i) => 4 - (i as i32).min(4),
        None => 0,
    };
    // Prefer shorter candidates for equal matches.
    let len_penalty = (text.chars().count() as i32) / 16;
    Some(Match {
        score: total + start_bonus - len_penalty,
    })
}

fn p_is_lower(p: Option<char>) -> bool {
    p.is_some_and(|c| c.is_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_subsequence_case_insensitively() {
        assert!(score("kaw", "Keep Awake").is_some());
        assert!(score("KEEP", "keep awake").is_some());
        assert!(score("xyz", "Keep Awake").is_none());
        assert_eq!(score("", "anything").unwrap().score, 0);
    }

    #[test]
    fn prefers_word_starts_and_runs() {
        let words = score("ka", "Keep Awake").unwrap().score;
        let inner = score("ka", "sneaky ok bad").unwrap().score;
        assert!(words > inner, "{words} <= {inner}");
        let prefix = score("set", "Settings").unwrap().score;
        let scattered = score("set", "Start a session today").unwrap().score;
        assert!(prefix > scattered);
    }
}
