//! Feed a 16-bit PCM WAV through the Apple on-device speech shim and print the transcript
//! with timings. Dev check for ADR-0032:
//!   say -o /tmp/t.wav --data-format=LEI16@16000 "hello kestrel test"
//!   cargo run -p kestrel-platform --features voice --example speech_file -- /tmp/t.wav

#[cfg(feature = "voice")]
fn main() {
    use kestrel_platform::voice::{SpeechSession, speech_engine};
    use std::time::{Duration, Instant};
    let path = std::env::args()
        .nth(1)
        .expect("usage: speech_file <16k mono s16 wav>");
    let bytes = std::fs::read(&path).expect("read wav");
    let data = bytes
        .windows(4)
        .position(|w| w == b"data")
        .map(|i| i + 8)
        .expect("no data chunk");
    let pcm: Vec<f32> = bytes[data..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
        .collect();
    println!(
        "engine: {:?}; audio {:.2} s",
        speech_engine(),
        pcm.len() as f32 / 16000.0
    );
    for run in 0..2 {
        let t = Instant::now();
        let mut s = SpeechSession::begin(None).expect("begin");
        s.feed(&pcm);
        let fed = t.elapsed();
        let text = s.finish(Duration::from_secs(30));
        println!(
            "run {run}: fed in {fed:.1?}, total {:.1?}: {text:?}",
            t.elapsed()
        );
    }
    let fp = kestrel_platform::ProcessSample::now().footprint_bytes;
    println!("footprint after: {:.1} MB", fp as f64 / 1048576.0);
}

#[cfg(not(feature = "voice"))]
fn main() {}
