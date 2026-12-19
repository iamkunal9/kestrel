//! OpenAI-compatible speech-to-text (`POST {base}/audio/transcriptions`, multipart) over
//! the platform HTTP client (NSURLSession on macOS). Works with OpenAI, Groq and local
//! servers by changing the base URL and model (ADR-0032).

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

/// `{base}/audio/transcriptions`, tolerant of a trailing slash.
pub fn endpoint(base: &str) -> String {
    format!("{}/audio/transcriptions", base.trim().trim_end_matches('/'))
}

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
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(200).collect());
    Err(format!("cloud ({status}): {message}"))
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
