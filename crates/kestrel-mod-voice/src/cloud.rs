//! OpenAI-compatible speech-to-text (`POST {base}/audio/transcriptions`, multipart) over
//! the platform HTTP client (NSURLSession on macOS). Works with OpenAI, Groq and local
//! servers by changing the base URL and model (ADR-0032).
//!
//! Credentials (ADR-0059): the base URL must be `https://` (plain `http://` only for a
//! loopback server), and the API key is stored bound to the provider's origin, so it is
//! never sent to a different host after the base URL changes.

use std::net::{Ipv4Addr, Ipv6Addr};

/// 16-bit PCM mono WAV at 16 kHz.
pub fn wav(pcm: &[f32]) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let rate = crate::dsp::RATE;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// Multipart body and its Content-Type header value.
pub fn multipart(
    boundary: &str,
    fields: &[(&str, &str)],
    file_name: &str,
    file: &[u8],
) -> (Vec<u8>, String) {
    let mut body = Vec::with_capacity(file.len() + 512);
    for (name, value) in fields {
        let (name, value) = (field_safe(name), field_safe(value));
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(file);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

/// A multipart header or field value with CR, LF, other control characters and quotes
/// removed, so a model or language string cannot inject parts or headers.
fn field_safe(v: &str) -> String {
    v.chars().filter(|c| !c.is_control() && *c != '"').collect()
}

/// Origin (`scheme://host[:port]`, lowercase, default port dropped) of an acceptable
/// provider base URL, or why it is refused: only `https://`, or `http://` to a loopback
/// host (a local server); no credentials, query or fragment in the URL.
pub fn origin(base: &str) -> Result<String, String> {
    let base = base.trim();
    let bad = |why: &str| Err(format!("base URL {why}"));
    if base.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return bad("contains spaces or control characters");
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return bad("must start with https://");
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return bad("must start with https://");
    }
    if rest.contains(['?', '#']) {
        return bad("must not contain a query or fragment");
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') {
        return bad("must not contain a user name or password");
    }
    // Split host and port, keeping an IPv6 literal's brackets.
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let Some((addr, after)) = v6.split_once(']') else {
            return bad("has an invalid IPv6 address");
        };
        if addr.parse::<Ipv6Addr>().is_err() {
            return bad("has an invalid IPv6 address");
        }
        (
            format!("[{}]", addr.to_ascii_lowercase()),
            after.strip_prefix(':'),
        )
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_ascii_lowercase(), Some(p)),
            None => (authority.to_ascii_lowercase(), None),
        }
    };
    let host = host.trim_end_matches('.').to_owned();
    if host.is_empty() {
        return bad("has no host");
    }
    let port = match port {
        None => None,
        Some(p) => match p.parse::<u16>() {
            Ok(n) if n > 0 && !p.starts_with('+') => Some(n),
            _ => return bad("has an invalid port"),
        },
    };
    if scheme == "http" && !is_loopback(&host) {
        return bad("must use https:// (http:// only for a server on this Mac)");
    }
    let default = if scheme == "https" { 443 } else { 80 };
    Ok(match port {
        Some(p) if p != default => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    })
}

fn is_loopback(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return v6.parse::<Ipv6Addr>().is_ok_and(|a| a.is_loopback());
    }
    host.parse::<Ipv4Addr>().is_ok_and(|a| a.is_loopback())
}

/// First line of a Keychain value written by [`bind_key`].
const KEY_TAG: &str = "kestrel-cloud-key-v1";

/// Keychain value for `key`, bound to provider `origin` (from [`origin`]).
pub fn bind_key(origin: &str, key: &str) -> String {
    format!("{KEY_TAG}\n{origin}\n{}", key.trim())
}

/// How a stored Keychain value relates to the configured provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredKey {
    /// Bound to this origin: the key to send.
    Ready(String),
    /// Saved for another provider (or by an older build, unbound): must be entered again.
    OtherProvider,
    Missing,
}

/// The stored value as seen from provider `origin`.
pub fn stored_key(stored: Option<&str>, origin: &str) -> StoredKey {
    let Some(stored) = stored.filter(|s| !s.trim().is_empty()) else {
        return StoredKey::Missing;
    };
    let mut parts = stored.splitn(3, '\n');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(KEY_TAG), Some(o), Some(k)) if o == origin && !k.trim().is_empty() => {
            StoredKey::Ready(k.trim().to_owned())
        }
        _ => StoredKey::OtherProvider,
    }
}

/// An API key as typed: no control characters or spaces (it goes into a header).
pub fn valid_key(key: &str) -> bool {
    let key = key.trim();
    !key.is_empty() && !key.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// `{base}/audio/transcriptions`, tolerant of a trailing slash.
pub fn endpoint(base: &str) -> String {
    format!("{}/audio/transcriptions", base.trim().trim_end_matches('/'))
}

/// Longest provider error message kept (characters).
const MAX_ERROR: usize = 160;

/// Text from a success body, or the provider's error message.
pub fn parse_response(status: u16, body: &[u8]) -> Result<String, String> {
    let json: Option<serde_json::Value> = serde_json::from_slice(body).ok();
    if (200..300).contains(&status) {
        return json
            .as_ref()
            .and_then(|j| j.get("text"))
            .and_then(|t| t.as_str())
            .map(|t| t.trim().to_owned())
            .ok_or_else(|| "cloud: response has no text".to_owned());
    }
    let message = json
        .as_ref()
        .and_then(|j| j.pointer("/error/message").or_else(|| j.get("error")))
        .and_then(|m| m.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| String::from_utf8_lossy(body).into_owned());
    // Bounded and single-line: this text reaches the HUD and the warning log.
    let message: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_ERROR)
        .collect();
    Err(format!("cloud ({status}): {}", message.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid() {
        let w = wav(&[0.0, 1.0, -1.0]);
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(i16::from_le_bytes([w[46], w[47]]), 32767);
        assert_eq!(i16::from_le_bytes([w[48], w[49]]), -32767);
    }

    #[test]
    fn multipart_body_layout() {
        let (body, ct) = multipart(
            "XyZ",
            &[("model", "m1"), ("response_format", "json")],
            "a.wav",
            b"RIFFDATA",
        );
        assert_eq!(ct, "multipart/form-data; boundary=XyZ");
        let text = String::from_utf8(body).unwrap();
        assert_eq!(
            text,
            "--XyZ\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nm1\r\n\
             --XyZ\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n\
             --XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n\
             RIFFDATA\r\n--XyZ--\r\n"
        );
    }

    #[test]
    fn multipart_fields_cannot_inject_parts() {
        let (body, _) = multipart("B", &[("model", "m\r\n--B\r\nX: \"y\"")], "a.wav", b"");
        let text = String::from_utf8(body).unwrap();
        assert!(text.starts_with(
            "--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nm--BX: y\r\n"
        ));
        assert_eq!(
            text.matches("--B\r\n").count(),
            2,
            "one field part, one file part"
        );
    }

    #[test]
    fn base_url_origins() {
        assert_eq!(
            origin("https://api.groq.com/openai/v1/").as_deref(),
            Ok("https://api.groq.com")
        );
        assert_eq!(
            origin(" HTTPS://API.OpenAI.com:443/v1").as_deref(),
            Ok("https://api.openai.com")
        );
        assert_eq!(
            origin("https://example.com:8443/v1").as_deref(),
            Ok("https://example.com:8443")
        );
        // Plain http only to this Mac.
        assert_eq!(
            origin("http://localhost:8000/v1").as_deref(),
            Ok("http://localhost:8000")
        );
        assert_eq!(
            origin("http://127.0.0.1/v1").as_deref(),
            Ok("http://127.0.0.1")
        );
        assert_eq!(
            origin("http://[::1]:9000").as_deref(),
            Ok("http://[::1]:9000")
        );
        for bad in [
            "http://api.openai.com/v1",
            "http://192.168.1.5:8000/v1",
            "http://localhost.evil.com/v1",
            "file:///etc/passwd",
            "ftp://example.com",
            "api.openai.com/v1",
            "https://user:pw@example.com/v1",
            "https://example.com/v1?x=1",
            "https://exa mple.com",
            "https://",
            "https://example.com:0",
            "https://example.com:99999",
            "https://[::1",
        ] {
            assert!(origin(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn keys_are_bound_to_their_origin() {
        let groq = "https://api.groq.com";
        let stored = bind_key(groq, " gsk_123 ");
        assert_eq!(
            stored_key(Some(&stored), groq),
            StoredKey::Ready("gsk_123".into())
        );
        assert_eq!(
            stored_key(Some(&stored), "https://evil.example"),
            StoredKey::OtherProvider
        );
        // A key saved by an older build has no origin: it must be entered again.
        assert_eq!(
            stored_key(Some("sk-legacy"), groq),
            StoredKey::OtherProvider
        );
        assert_eq!(stored_key(None, groq), StoredKey::Missing);
        assert_eq!(stored_key(Some(""), groq), StoredKey::Missing);
        assert!(valid_key("sk-abc_123"));
        assert!(!valid_key("sk abc"));
        assert!(!valid_key("sk\r\nX-Evil: 1"));
        assert!(!valid_key("  "));
    }

    #[test]
    fn provider_errors_are_bounded_and_single_line() {
        let long = "x".repeat(10_000);
        let e = parse_response(500, long.as_bytes()).unwrap_err();
        assert!(e.len() < 200, "{}", e.len());
        let e = parse_response(400, b"{\"error\":{\"message\":\"bad\\nline\"}}").unwrap_err();
        assert_eq!(e, "cloud (400): bad line");
    }

    #[test]
    fn endpoint_and_responses() {
        assert_eq!(
            endpoint("https://api.groq.com/openai/v1/"),
            "https://api.groq.com/openai/v1/audio/transcriptions"
        );
        assert_eq!(
            parse_response(200, br#"{"text":" hi there "}"#),
            Ok("hi there".into())
        );
        assert_eq!(
            parse_response(401, br#"{"error":{"message":"Invalid API key"}}"#),
            Err("cloud (401): Invalid API key".into())
        );
        assert!(parse_response(500, b"oops").unwrap_err().contains("oops"));
    }
}
