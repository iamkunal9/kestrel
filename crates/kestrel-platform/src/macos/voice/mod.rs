//! macOS services for voice dictation (ADR-0021, ADR-0032). Only compiled with the
//! `voice` feature. Every item here backs the portable `crate::voice` API.

mod capture;
mod focus;
mod globe;
mod http;
mod keychain;
mod sha256;
mod speech;
mod window;

pub use capture::AudioInput;
pub use focus::focused_display;
pub use globe::{apply_fn_usage, read_fn_usage, write_fn_usage};
pub use http::{send as http_send, stream as http_stream};
pub use keychain::{secret_delete, secret_get, secret_set};
pub use sha256::{sha256, sha256_file};
pub use speech::{SpeechSession, speech_engine};
pub use window::set_overlay_clickable;

#[cfg(test)]
mod tests {
    use crate::voice::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let path = std::env::temp_dir().join(format!("kestrel-sha-{}", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        assert_eq!(
            hex(&sha256_file(&path).unwrap()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn speech_engine_is_reported() {
        // Any answer is fine; the call must not crash on any macOS version.
        let _ = speech_engine();
    }

    /// Touches the login keychain; run manually with `--ignored`.
    #[test]
    #[ignore]
    fn keychain_round_trip() {
        let service = format!("dev.kestrel.test-{}", std::process::id());
        secret_set(&service, "k", "one").unwrap();
        secret_set(&service, "k", "two").unwrap();
        assert_eq!(secret_get(&service, "k").as_deref(), Some("two"));
        secret_delete(&service, "k").unwrap();
        assert_eq!(secret_get(&service, "k"), None);
    }

    /// Needs network; run manually with `--ignored`.
    #[test]
    #[ignore]
    fn http_stream_delivers_pieces() {
        let req = HttpRequest {
            method: "GET",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.en-q5_1.bin".into(),
            headers: vec![("Range".into(), "bytes=0-299999".into())],
            body: Vec::new(),
            timeout: std::time::Duration::from_secs(30),
        };
        let (mut total, mut pieces) = (0, 0);
        let status = http_stream(
            &req,
            std::time::Duration::from_secs(30),
            None,
            &mut |s, b| {
                assert_eq!(s, 206);
                total += b.len();
                pieces += 1;
                true
            },
        )
        .unwrap();
        assert_eq!((status, total), (206, 300_000));
        eprintln!("{pieces} pieces");
        // Stopping early cancels the transfer and still reports the status.
        let status = http_stream(
            &req,
            std::time::Duration::from_secs(30),
            None,
            &mut |_, _| false,
        )
        .unwrap();
        assert_eq!(status, 206);
    }

    /// Needs network; run manually with `--ignored`.
    #[test]
    #[ignore]
    fn http_range_request() {
        let req = HttpRequest {
            method: "GET",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.en-q5_1.bin".into(),
            headers: vec![("Range".into(), "bytes=0-99".into())],
            body: Vec::new(),
            timeout: std::time::Duration::from_secs(30),
        };
        let resp = http_send(&req, None, None).unwrap();
        assert_eq!(resp.status, 206);
        assert_eq!(resp.body.len(), 100);
    }
}
