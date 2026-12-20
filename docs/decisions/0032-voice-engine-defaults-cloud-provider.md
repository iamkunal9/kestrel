# 0032. Voice engine defaults, cloud provider, and how the speech shim is built

- **Status:** Accepted (local whisper engine superseded by 0068)
- **Date:** 2026-12-19

## Context
ADR-0021 proposed the voice stack but left two choices open (README "Known decisions"): what the design's "WhisperFlow Wrapper" card means, and which cloud provider is the default. The user delegated the choice: Apple on-device as the default, an optional local whisper.cpp engine, and an OpenAI-compatible cloud engine with the card renamed "Cloud (OpenAI-compatible)". Building Phase 4 also forced choices ADR-0021 did not cover. These were measured on this machine (M2, macOS 27.0.1, Command Line Tools only, Swift 6.4):
- The Swift shim compiles with `swiftc -emit-library -static` in about 4.5 s. The static library is 107 KB before linking.
- Apple `SpeechTranscriber` through the shim (`examples/speech_file.rs`): a 1.4 s clip took 0.60 s cold and 0.08 s warm. An 8.5 s clip took 0.30 s cold and 0.22 s warm. Process footprint afterwards was 6.4 MB. The output was "Hello, Kestrel Test." Like the research run, it turned "thirty two" into "232".
- The full app pipeline (`KESTREL_OPEN=voice-file:`) used a 48 kHz stereo WAV, which went through downmix, the hand-rolled resampler, the energy gate and Apple. 4.1 s of audio was transcribed in 263–270 ms.
- The SDK's `libswift_Concurrency.tbd` redirects to `@rpath/libswift_Concurrency.dylib` (`$ld$previous`) for deployment targets below macOS 15, and rustc links for macOS 11 by default. The first build failed at launch with `Library not loaded: @rpath/libswift_Concurrency.dylib`. A dependency's build script cannot add `-rpath` to the final binary (`cargo:rustc-link-arg` applies only to the package's own targets).
- Size and memory (release build, ADR-0014 profile): 5,046,576 B with the voice module vs 4,839,760 B without it, so **+206,816 B** for cpal, the Swift shim and the module. whisper-rs is not in the default build; research measured it at +1.73 MB. Footprint is 11 MB idle; it peaks at 25 MB while transcribing (HUD window plus buffer) and settles at 17–19 MB afterwards.
- whisper tiny.en-q5_1 through the `whisper` feature: 8 s on the first load (Metal shader compile), 117 ms warm. A download through the Range/SHA-256 downloader resumed from a 1 MB partial and verified in 2.6 s.
- No Speech Recognition prompt appeared for `SpeechTranscriber` when run from a terminal (same as research 05). The legacy `SFSpeechRecognizer` does need that permission.

## Decision
The **Apple on-device engine is the default**: `SpeechAnalyzer`/`SpeechTranscriber` (`.transcription` preset) on macOS 26+, and on-device `SFSpeechRecognizer` on older systems. Both run in one Swift file (`crates/kestrel-platform/swift/SpeechShim.swift`), exposed through a C ABI (`begin`/`feed`/`finish`/`cancel`). It is built by kestrel-platform's `build.rs` only when the `voice` feature is on and the target is macOS, with target `macos14.0`, so the macOS 26 API is weak-linked behind `#available`. The build script stages a copy of the SDK's Concurrency `.tbd` with the `@rpath` redirect replaced by `/usr/lib/swift`, so every binary, test and example links without an rpath.

The session starts on key-down, so locale and model setup overlap with speaking, and the whole trimmed clip is fed on key-up (batch). Per-chunk streaming is not used.

**Local whisper.cpp** (`whisper-rs` 0.16.0 with `metal`) sits behind the cargo feature `whisper` (`kestrel-app/whisper`, which turns on `kestrel-mod-voice/whisper`). It is **off by default**. The loaded model is dropped 60 s after its last use.

The **cloud engine** is one OpenAI-compatible `POST {base}/audio/transcriptions` client:
- multipart form with a 16-bit 16 kHz WAV; the multipart builder and WAV encoder are hand-rolled
- default base URL `https://api.openai.com/v1`, default model `gpt-4o-mini-transcribe`; both are settings, and Groq works by changing them
- the API key is stored in the login Keychain (Security.framework `SecItem*` FFI) and never in settings.json
- HTTP goes over NSURLSession via `msg_send!`, so no new objc2-foundation features are needed

The settings card is named "Cloud (OpenAI-compatible)". Model downloads use sequential 16 MB HTTP `Range` requests appended to `models/<file>.part`, so resume works across restarts. They are verified with CommonCrypto SHA-256 against revision-pinned hashes, then renamed into place.

`cpal` 0.18.2 (approved in ADR-0021) is added as an optional dependency of kestrel-platform under its new `voice` feature. All voice OS code lives in `kestrel-platform/src/macos/voice/`, with a stub in `src/fallback/voice.rs`.

## Alternatives considered

### Option A — whisper.cpp as the default, or compiled in by default
- **What:** Ship whisper-rs in every build.
- **Pros:** About 100 languages; handles numbers better ("32").
- **Cons:** +1.73 MB binary; 127–202 MB RAM while loaded; about 8 s first Metal load; needs cmake at build time.
- **Why not:** It conflicts with the size and RAM budgets for a feature most users will not need. Users who want it can build with `--features whisper`.

### Option B — Wispr Flow API for the cloud card
- **What:** Keep "WhisperFlow Wrapper" and call Wispr's API.
- **Pros:** Matches the design text; Wispr does server-side formatting.
- **Cons:** Its API needs approval ("exclusive access"). Unofficial clients break its terms.
- **Why not:** Not available to us. It can be added as a second provider if Wispr approves access.

### Option C — Groq as the default cloud provider
- **What:** Default base URL `https://api.groq.com/openai/v1` with `whisper-large-v3-turbo`.
- **Pros:** Cheapest ($0.04/audio hour) and fastest.
- **Cons:** Its free tier was reportedly cut on 2026-12-14. A second account and key is less common than an OpenAI key.
- **Why not:** The user chose OpenAI as the default. Groq is one settings change away, and the pane shows its URL and model as a hint.

### Option D — True streaming into SpeechAnalyzer while the key is held
- **What:** Feed 100 ms chunks during capture (research 05: 0.52 s tail on a 10 s clip).
- **Pros:** Slightly lower latency on long dictations.
- **Cons:** It needs a worker that drains audio while recording, and silence trimming no longer applies to the Apple path.
- **Why not:** Batch with early `begin` already measures 0.08–0.30 s after release on clips up to 8.5 s. The shim's `feed` can be called repeatedly, so streaming can be added later without an ABI change.

### Option E — `-rpath /usr/lib/swift` from the app, or `MACOSX_DEPLOYMENT_TARGET=14.0` in `.cargo/config.toml`
- **What:** Fix the Concurrency `@rpath` reference globally.
- **Pros:** No patched stub.
- **Cons:** An app `build.rs` would not cover kestrel-platform's or kestrel-mod-voice's test and example binaries. A config `[env]` change rebuilds the whole workspace under new fingerprints, which doubles target-dir disk use, and conflicts with parallel worktrees.
- **Why not:** The patched stub is contained in one build script and is correct for our macOS 14 floor (the dylib ships in the OS since macOS 12).

### Option F — `objc2-speech` for the legacy fallback; `security-framework`, `keyring`, `ureq`, `sha2` crates
- **Why not:** The shim already contains the fallback (≈60 Swift LOC). Raw FFI covers the Keychain (≈80 LOC), NSURLSession (≈100 LOC) and SHA-256 (≈60 LOC) with no new crates (ADR-0003).

## Consequences
- Good: dictation works on first launch with no download or network. The default engine keeps model RAM out of our process. No new crates except cpal, plus whisper-rs when opted in.
- Bad / tradeoffs:
  - Builds with the `voice` feature need `swiftc` (Command Line Tools are enough).
  - The `.tbd` patch depends on the SDK file layout.
  - A dev rebuild changes the code signature, so the Keychain may ask once to allow access to the stored API key.
- Risks:
  - Apple's number handling ("232").
  - SpeechAnalyzer's permission behaviour inside a signed `.app` is still unverified (ADR-0021).
  - OpenAI's older transcription models shut down 2027-02-26, which is why the model is a setting.
  - The cloud engine sends audio only for the clip being transcribed.

## Revisit when
- Apple ships an Objective-C or C API for SpeechAnalyzer (drop the Swift shim), or a future SDK changes the Concurrency stub.
- Dictations regularly exceed ~15 s, or users report tail latency: switch the Apple path to streaming.
- Wispr approves API access; or Groq or OpenAI pricing or models change.

## Sources
- ADR-0021; `docs/research/05-voice.md` §1a, §1d, §2, §4.
- `crates/kestrel-platform/examples/speech_file.rs` (latency run above); `KESTREL_OPEN=voice-file:` app log.
- macOS 27 SDK `usr/lib/swift/libswift_Concurrency.tbd` (`$ld$previous$@rpath/...$$1$10.9$12.0$$`).
- https://doc.rust-lang.org/cargo/reference/build-scripts.html#rustc-link-arg
