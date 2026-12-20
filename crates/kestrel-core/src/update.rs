//! Update manifest (`latest.json`) parsing and the rules an update must meet before it is
//! downloaded (ADR-0064). Pure logic; the network, signature and install steps live in
//! the app and platform crates.

use serde::Deserialize;

/// Largest update archive we will download (the zipped app is ~4 MB today).
pub const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

/// `latest.json`, published next to each release and signed as a whole
/// (`latest.json.sig`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    /// Plain `MAJOR.MINOR.PATCH`.
    pub version: String,
    /// The zipped `Kestrel.app` (`ditto -c -k --keepParent`).
    pub url: String,
    /// Lowercase hex SHA-256 of the archive.
    pub sha256: String,
    /// Archive size in bytes.
    pub size: u64,
    /// One-paragraph release notes for the banner.
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ManifestError {
    Parse(String),
    Version,
    Url,
    Digest,
    Size,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(e) => write!(f, "unreadable update manifest: {e}"),
            Self::Version => f.write_str("update manifest has a malformed version"),
            Self::Url => f.write_str("update manifest URL is not HTTPS"),
            Self::Digest => f.write_str("update manifest has a malformed SHA-256"),
            Self::Size => f.write_str("update archive size is out of range"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    /// Parses and validates the manifest. Call only after its signature was verified.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        let m: Self =
            serde_json::from_slice(bytes).map_err(|e| ManifestError::Parse(e.to_string()))?;
        if parse_version(&m.version).is_none() {
            return Err(ManifestError::Version);
        }
        if !allowed_url(&m.url) {
            return Err(ManifestError::Url);
        }
        if decode_hex32(&m.sha256).is_none() {
            return Err(ManifestError::Digest);
        }
        if m.size == 0 || m.size > MAX_ARCHIVE_BYTES {
            return Err(ManifestError::Size);
        }
        Ok(m)
    }

    pub fn digest(&self) -> [u8; 32] {
        decode_hex32(&self.sha256).unwrap_or([0; 32])
    }

    /// True if this manifest offers a strictly newer version than `current`.
    pub fn is_newer_than(&self, current: &str) -> bool {
        match (parse_version(&self.version), parse_version(current)) {
            (Some(new), Some(cur)) => new > cur,
            _ => false,
        }
    }
}

/// `MAJOR.MINOR.PATCH`, digits only (no pre-release tags, no leading `v`).
pub fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut parts = v.split('.');
    let mut next = || -> Option<u32> {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// HTTPS anywhere; plain HTTP only to this machine (local end-to-end tests). The
/// signature, not the transport, is what makes an update trusted.
pub fn allowed_url(url: &str) -> bool {
    if let Some(rest) = url.strip_prefix("https://") {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

pub fn decode_hex32(s: &str) -> Option<[u8; 32]> {
    let b = s.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let nib = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (i, pair) in b.chunks(2).enumerate() {
        out[i] = nib(pair[0])? << 4 | nib(pair[1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn manifest(version: &str, url: &str, sha: &str, size: u64) -> Vec<u8> {
        format!(
            r#"{{"version":"{version}","url":"{url}","sha256":"{sha}","size":{size},"notes":"n"}}"#
        )
        .into_bytes()
    }

    #[test]
    fn parses_a_valid_manifest() {
        let m = Manifest::parse(&manifest("0.2.0", "https://e.x/K.zip", DIGEST, 10)).unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.digest()[0], 0xba);
        assert!(m.is_newer_than("0.1.9"));
        assert!(!m.is_newer_than("0.2.0"));
        assert!(!m.is_newer_than("0.10.0"));
        assert!(!m.is_newer_than("garbage"));
    }

    #[test]
    fn rejects_bad_fields() {
        let bad =
            |v: &str, u: &str, s: &str, n: u64| Manifest::parse(&manifest(v, u, s, n)).unwrap_err();
        assert_eq!(
            bad("v0.2.0", "https://e.x/a", DIGEST, 1),
            ManifestError::Version
        );
        assert_eq!(
            bad("0.2", "https://e.x/a", DIGEST, 1),
            ManifestError::Version
        );
        assert_eq!(
            bad("0.2.0-beta", "https://e.x/a", DIGEST, 1),
            ManifestError::Version
        );
        assert_eq!(bad("0.2.0", "http://e.x/a", DIGEST, 1), ManifestError::Url);
        assert_eq!(bad("0.2.0", "file:///tmp/a", DIGEST, 1), ManifestError::Url);
        assert_eq!(
            bad("0.2.0", "https://e.x/a", "ABC", 1),
            ManifestError::Digest
        );
        let upper = DIGEST.to_uppercase();
        assert_eq!(
            bad("0.2.0", "https://e.x/a", &upper, 1),
            ManifestError::Digest
        );
        assert_eq!(
            bad("0.2.0", "https://e.x/a", DIGEST, 0),
            ManifestError::Size
        );
        assert_eq!(
            bad("0.2.0", "https://e.x/a", DIGEST, MAX_ARCHIVE_BYTES + 1),
            ManifestError::Size
        );
        assert!(matches!(
            Manifest::parse(b"{}").unwrap_err(),
            ManifestError::Parse(_)
        ));
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(parse_version("1.10.0") > parse_version("1.9.9"));
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1..3"), None);
        assert_eq!(parse_version("+1.2.3"), None);
    }

    #[test]
    fn plain_http_only_to_loopback() {
        assert!(allowed_url("http://127.0.0.1:8765/latest.json"));
        assert!(allowed_url("http://localhost/x"));
        assert!(!allowed_url("http://127.0.0.1.evil.example/x"));
        assert!(!allowed_url("http://localhost@evil.example/x"));
        assert!(!allowed_url("https:///nohost"));
    }
}
