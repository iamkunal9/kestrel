# 0021. Voice: Apple SpeechTranscriber default, optional whisper-rs, OpenAI-compatible cloud, cpal while dictating

- **Status:** Accepted (local whisper engine superseded by 0068)
- **Date:** 2026-12-19

## Context
Hold-fn dictation (replacing Wispr Flow) needs a speech engine, mic capture, silence trimming, model downloads and insertion. The Voice settings design shows two engine cards: "WhisperFlow Wrapper" and "Local Whisper.cpp". Measured on an M2 8 GB (report 05, 10.45 s TTS clip):
- **Apple `SpeechTranscriber`** (macOS 26+, Swift-only, called through a ~80-LOC Swift static lib with `@_cdecl` C ABI, no swift-bridge): +46.6 KB binary; 0.52 s after end of audio streaming, 0.98 s cold / 0.40 s warm batch via Rust; app RSS 22 MB; the model runs in system XPC `localspeechrecognition` (~80 MB, exits ~20 s later); 0 MB download for installed locales. Published WER 2.12%/4.56% (LibriSpeech clean/other) vs Whisper Small 3.74%/7.95%; ~42 locales vs ~100 languages for Whisper. It turned "thirty two" into "232".
- **`whisper-rs` 0.16.0** (`metal`): +1.73 MB; tiny.en-q5_1 warm 138–143 ms, peak RSS 127–135 MB; base.en-q8_0 249–252 ms, 202 MB; first load after install/rebuild 7.7–8.7 s (Metal shader compile). It vendors whisper.cpp 1.8.3 vs upstream 1.9.6; GitHub repo archived, now on Codeberg.
- **Wispr Flow API** requires approval ("only available by exclusive access"); unofficial clients break its terms.
- **HTTP:** NSURLSession 0 B TLS code; `ureq`+native-tls +469 KB; `ureq`+rustls +2.65 MB.
- **`cpal` 0.18.2:** +103 KB, 22 crates (mostly shared with GPUI). First buffer ~0.41 s on first open, 0.17–0.24 s after; a running input stream keeps the orange mic indicator on.
- **SHA-256:** CommonCrypto `CC_SHA256_*` is not deprecated, ~20 LOC; `sha2` adds 10 crates.

## Decision
Default engine on macOS 26+ is Apple `SpeechTranscriber` (`.progressiveTranscription`, streaming) through a small Swift static library with a C ABI; optional local engine is `whisper-rs` with Metal, unloaded after an idle timer (default 60 s) with background prewarm; the cloud engine is one OpenAI-compatible `/v1/audio/transcriptions` client over NSURLSession with configurable base URL, model and Keychain-stored key (a Wispr provider only if Wispr approves us). Capture with `cpal`, opening the stream on fn-down and dropping it on fn-up; trim silence with a hand-rolled energy gate (~50 LOC); download models over NSURLSession with HTTP Range resume and verify with CommonCrypto SHA-256 against revision-pinned hashes; insert via ADR-0016's paste path with a transient-marked pasteboard write and a direct `Voice` history item.

## Alternatives considered

### Option A — whisper.cpp as default
- **Pros:** ~100 languages; model choice; cross-platform; handled "32" correctly.
- **Cons:** +1.73 MB; 127–202 MB RSS while loaded; ~8 s first load; 9 months behind upstream.
- **Why not:** Kept as the optional "power" engine (phase 2).

### Option B — Legacy `SFSpeechRecognizer` via `objc2-speech`
- **Pros:** No Swift shim; not deprecated.
- **Cons:** WER 9.02%/16.25%; Speech Recognition TCC prompt.
- **Why not:** Fallback for macOS < 26 only, if supported.

### Option C — `transcribe-cpp` 0.6.0 / sherpa-onnx / Parakeet / candle
- **Cons:** transcribe-cpp +9.1 MB; ONNX Runtime ≥ 8 MB; Parakeet downloads 0.5–0.7 GB, RSS 700 MB+; candle has a large tree.
- **Why not:** Too large for v1; transcribe-cpp is the candidate if Parakeet is wanted later.

### Option D — Wispr Flow consumer API scraping
- **Why not:** Breaks terms of service and can break without warning.

### Option E — `ureq`/`reqwest` for HTTP; `sha2`; `rubato`; `earshot` / Silero / webrtc-vad
- **Why not:** +469 KB–2.65 MB (reqwest pulls tokio, ADR-0011); `sha2` +10 crates; `rubato` unneeded (48→16 kHz is exact ÷3, ~60 LOC); `earshot` 2.0.0 is the upgrade path if the gate misfires; Silero needs ONNX Runtime (+8 MB); webrtc-vad last released 2019.

### Option F — AVAudioEngine tap / raw AudioUnit
- **Pros:** Built-in conversion and voice processing / no crate.
- **Cons:** macOS only, fiddly on device changes / ~300 LOC unsafe.
- **Why not:** AVAudioEngine kept as fallback if cpal has device-switch bugs.

## Consequences
- Good: dictation works on first launch with no network or download; no model RAM in our process for the default engine.
- Bad / tradeoffs: the first ~200 ms after fn-down is not captured; builds need `swiftc` (Command Line Tools suffice) and `-rpath /usr/lib/swift`.
- Risks: SpeechAnalyzer's permission model inside a signed `.app` is unverified — add `NSSpeechRecognitionUsageDescription` and test in phase 1. On macOS 14–25 the default engine is unavailable. OpenAI transcription models shut down 2027-02-26 — model name must be a setting. Design model sizes are wrong (tiny.en-q5_1 is 32.2 MB, not 75 MB; base.en-q8_0 81.8 MB, not 142 MB). What the user means by "WhisperFlow wrapper" and which cloud provider to default to need the user's confirmation (README open question).

## Revisit when
- whisper-rs releases on whisper.cpp ≥ 1.9, or goes quiet past mid-2027.
- transcribe-cpp builds per-family under ~3 MB.
- Apple ships an ObjC/C API for SpeechAnalyzer, or new locales.
- Wispr opens self-serve API access; users report poor accuracy in noise (switch to `earshot`).

## Sources
- `docs/research/05-voice.md` §0–§5, §7–§9.
- https://get-inscribe.com/blog/apple-speech-api-benchmark.html ; https://dev.to/yapapp/parakeet-tdt-v3-vs-whisper-large-v3-turbo-vs-apple-speech-25-language-on-device-benchmark-on-apple-3d5n ; https://github.com/argmaxinc/OpenBench/blob/main/BENCHMARKS.md ; https://news.ycombinator.com/item?id=48894752
- https://api-docs.wisprflow.ai/quickstart ; https://api-docs.wisprflow.ai/usage_billing ; https://api-docs.wisprflow.ai/request_schema ; https://api-docs.wisprflow.ai/llms.txt
- https://console.groq.com/docs/models ; https://costperoutput.com/groq-whisper-pricing ; https://costgoat.com/pricing/openai-transcription ; https://www.assemblyai.com/blog/deepgram-alternatives
- https://github.com/pykeio/earshot ; https://github.com/cjpais/Handy ; https://github.com/handy-computer/transcribe.cpp ; https://github.com/cjpais/transcribe-rs
