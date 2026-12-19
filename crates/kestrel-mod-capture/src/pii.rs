//! Secrets and emails worth blurring before a screenshot is shared (ADR-0020).
//!
//! Patterns run over OCR lines in the `--ocr-worker` helper. Each returns the byte range
//! to hide; where a recognizable prefix is harmless (`sk_live_`, `ghp_`) the prefix stays
//! visible, as in the annotator design. Fast OCR sometimes inserts a space inside long
//! tokens ("ghp_1234 abcd…", "sarah. k@…"), so token bodies tolerate single spaces.

use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

/// When a pattern has a capture group 1, only that group is hidden; otherwise the whole
/// match is.
const PATTERNS: &[&str] = &[
    // Stripe-style keys: keep `sk_live_` visible.
    r"\b[sr]k_(?:live|test)_([A-Za-z0-9](?: ?[A-Za-z0-9]){7,})",
    // Other `sk_…` / `sk-…` keys (OpenAI, Anthropic, generic).
    r"\bsk_([A-Za-z0-9]{16,})",
    r"\bsk-(?:proj-|ant-[a-z0-9]+-)?([A-Za-z0-9_\-]{20,})",
    // GitHub tokens.
    r"\bgh[pousr]_([A-Za-z0-9](?: ?[A-Za-z0-9]){19,})",
    r"\bgithub_pat_([A-Za-z0-9_]{20,})",
    // AWS access key ids.
    r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
    // Slack tokens.
    r"\bxox[abprs]-([A-Za-z0-9\-]{10,})",
    // Google API keys.
    r"\bAIza([0-9A-Za-z_\-]{30,})",
    // JWT-ish: three base64url segments starting with a JSON header.
    r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
    // Email addresses.
    r"[A-Za-z0-9_%+\-]+(?:\. ?[A-Za-z0-9_%+\-]+)*@[A-Za-z0-9\-]+(?:\. ?[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}",
];

fn compiled() -> &'static [Regex] {
    static RE: OnceLock<Vec<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        PATTERNS
            .iter()
            .filter_map(|p| match Regex::new(p) {
                Ok(r) => Some(r),
                Err(e) => {
                    log::error!("pii pattern {p}: {e}");
                    None
                }
            })
            .collect()
    })
}

/// Byte ranges of `text` to redact, sorted and merged.
pub fn find(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for re in compiled() {
        for caps in re.captures_iter(text) {
            let m = caps.get(1).or_else(|| caps.get(0));
            if let Some(m) = m {
                out.push(m.start()..m.end());
            }
        }
    }
    out.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(out.len());
    for r in out {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hidden(text: &str) -> Vec<&str> {
        find(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn stripe_keeps_prefix() {
        assert_eq!(
            hidden("WHISPERFLOW_API_KEY  sk_live_51HxQe2LkT8a9ZpQ"),
            ["51HxQe2LkT8a9ZpQ"]
        );
        assert_eq!(hidden("rk_test_abcdefgh12"), ["abcdefgh12"]);
    }

    #[test]
    fn common_tokens() {
        assert_eq!(
            hidden("token ghp_1234567890abcdefghijABCDEFGHIJ123456"),
            ["1234567890abcdefghijABCDEFGHIJ123456"]
        );
        assert_eq!(
            hidden("github_pat_11ABCDEFG0123456789_abcdefghijklmnop"),
            ["11ABCDEFG0123456789_abcdefghijklmnop"]
        );
        assert_eq!(hidden("AKIAIOSFODNN7EXAMPLE x"), ["AKIAIOSFODNN7EXAMPLE"]);
        assert_eq!(
            hidden("xoxb-123456789012-abcdefABCDEF"),
            ["123456789012-abcdefABCDEF"]
        );
        assert_eq!(
            hidden("OPENAI=sk-proj-abcdefghijklmnopqrstuvwxyz012345"),
            ["abcdefghijklmnopqrstuvwxyz012345"]
        );
        assert_eq!(hidden("sk_9f8e7d6c5b4a39281706"), ["9f8e7d6c5b4a39281706"]);
    }

    #[test]
    fn tolerates_ocr_spaces() {
        assert_eq!(
            hidden("ghp_1234567890abcdef ghijABCDEFGHIJ123456"),
            ["1234567890abcdef ghijABCDEFGHIJ123456"]
        );
        assert_eq!(
            hidden("CONTACT sarah. k@example.com"),
            ["sarah. k@example.com"]
        );
        assert!(find("Mr. Smith went home. Then he left").is_empty());
    }

    #[test]
    fn jwt_and_email() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert_eq!(hidden(&format!("Bearer {jwt}")), [jwt]);
        assert_eq!(
            hidden("mail sarah.k+ops@example.co.uk now"),
            ["sarah.k+ops@example.co.uk"]
        );
    }

    #[test]
    fn ignores_ordinary_text_and_merges_overlaps() {
        assert!(find("RESIDENT_MEMORY_FOOTPRINT 11.4 MB · 0.2% CPU").is_empty());
        assert!(find("task_list skeleton sketch").is_empty());
        // `sk_live_…` matches two patterns; the result is one merged range.
        assert_eq!(find("sk_live_abcdefghijklmnopqrst").len(), 1);
        // Non-ASCII text keeps byte ranges on char boundaries.
        let t = "café → bob@example.com";
        assert_eq!(hidden(t), ["bob@example.com"]);
    }
}
