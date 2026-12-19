//! Tracking-parameter stripping for copied URLs (research 03 §7). Works on the raw
//! string — no URL re-serialisation, so everything else stays byte-for-byte intact.

const PREFIXES: &[&str] = &[
    "utm_",
    "mtm_",
    "ga_",
    "otm_",
    "itm_",
    "hmb_",
    "vero_",
    "oly_",
    "ml_subscriber",
    "__hs",
    "_hs",
    "mc_",
    "pk_",
];

const EXACT: &[&str] = &[
    "fbclid",
    "gclid",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "yclid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "igshid",
    "igsh",
    "srsltid",
    "mkt_tok",
    "_ga",
    "_gl",
    "_openstat",
    "fb_action_ids",
    "fb_action_types",
    "fb_source",
    "fb_ref",
    "action_object_map",
    "action_type_map",
    "action_ref_map",
    "gs_l",
    "cmpid",
    "os_ehash",
    "__twitter_impression",
    "wtrid",
    "spm",
    "tracking_source",
    "rb_clickid",
    "s_cid",
    "wickedid",
    "ref_src",
    "ref_url",
];

/// Hosts where `si` is a share-tracking id.
const SI_HOSTS: &[&str] = &[
    "youtu.be",
    "youtube.com",
    "www.youtube.com",
    "open.spotify.com",
];

fn is_tracking(key: &str, host: &str) -> bool {
    let k = key.to_ascii_lowercase();
    PREFIXES.iter().any(|p| k.starts_with(p))
        || EXACT.contains(&k.as_str())
        || (k == "si" && SI_HOSTS.contains(&host))
}

/// Returns the URL without tracking parameters, or `None` if nothing changed or the URL
/// must not be touched (signed URLs, non-http schemes).
pub fn strip_tracking(url: &str) -> Option<String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || url.len() > 4096
        || url.chars().any(char::is_whitespace)
    {
        return None;
    }
    // Signed URLs break if any parameter changes.
    if ["x-amz-signature", "signature=", "x-goog-signature", "sig="]
        .iter()
        .any(|s| lower.contains(s))
    {
        return None;
    }
    let (before_frag, frag) = match url.find('#') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    let (base, query) = before_frag.split_once('?')?;
    let host = base
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', ':']).next().unwrap_or(""))
        .unwrap_or("")
        .to_ascii_lowercase();
    let parts: Vec<&str> = query.split(['&', ';']).collect();
    let kept: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| !p.is_empty())
        .filter(|p| !is_tracking(p.split('=').next().unwrap_or(""), &host))
        .collect();
    if kept.len() == parts.iter().filter(|p| !p.is_empty()).count() {
        return None;
    }
    let mut out = base.to_owned();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    out.push_str(frag);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_known_trackers_and_keeps_the_rest() {
        assert_eq!(
            strip_tracking("https://example.com/a?id=5&utm_source=x&UTM_Medium=y&fbclid=abc#top")
                .as_deref(),
            Some("https://example.com/a?id=5#top")
        );
        assert_eq!(
            strip_tracking("https://example.com/?gclid=1&mc_eid=2&igshid=3").as_deref(),
            Some("https://example.com/")
        );
    }

    #[test]
    fn leaves_clean_and_signed_urls_alone() {
        assert_eq!(strip_tracking("https://example.com/a?id=5"), None);
        assert_eq!(strip_tracking("https://example.com/a"), None);
        assert_eq!(
            strip_tracking("https://b.s3.amazonaws.com/k?X-Amz-Signature=1&utm_source=x"),
            None
        );
        assert_eq!(strip_tracking("ftp://example.com/?utm_source=x"), None);
    }

    #[test]
    fn si_only_on_share_hosts() {
        assert_eq!(
            strip_tracking("https://youtu.be/abc?si=XYZ&t=10").as_deref(),
            Some("https://youtu.be/abc?t=10")
        );
        assert_eq!(strip_tracking("https://example.com/?si=1"), None);
    }
}
