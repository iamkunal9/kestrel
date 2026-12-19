# 05 — Voice: speech-to-text engines, audio capture, VAD, model management, text insertion

Research date: 2026-12-19. Test machine: **Apple M2, 8 GB**, macOS 27.0.1 (26A434), rustc/cargo 1.100.0, Swift 6.4 (Command Line Tools SDK `MacOSX27.0.sdk`).

Legend: **[measured]** means I ran it on this machine today. **[read]** means it comes from crates.io, GitHub, Codeberg, Hugging Face, SDK headers or docs, linked inline. **[inferred]** means my own reasoning, not verified.

How I measured binary size: each test is a stand-alone crate built with `--release`, `lto="fat"`, `codegen-units=1`, `strip=true` and `panic="abort"`. The baseline `fn main` binary is **302,560 B**. Each "+N" below is the size above that baseline. Scratch crates were in `/tmp/k5meas`. They are not part of the repo.

How I measured latency: one synthetic utterance, 10.45 s long, made with `say` at 16 kHz mono (`/tmp/k5swift/utt.wav`). The text was "The p99 latency spike on the Rust worker settled after we bumped the connection pool to thirty two. Let's ship the fix on Monday and keep an eye on the dashboards." One clip from a TTS voice is an anecdote, not a word-error-rate (WER) benchmark. Published WER figures are cited separately.

---

## 0. Summary

| Need | Choice | Version / last release, or "hand-rolled ~N LOC" | Size / RAM impact |
|---|---|---|---|
| Default local engine (macOS 26+) | **Apple `SpeechAnalyzer` + `SpeechTranscriber`**, called through a small Swift static library with a `@_cdecl` C ABI | OS framework (macOS 26+, also on 27). Shim is about 80 Swift LOC + 30 Rust LOC | **+46.6 KB** binary, including `hound` **[measured]**. Model runs **out of process** in `localspeechrecognition.xpc` (~80 MB while transcribing, exits afterwards). App RSS stays low. **0 MB download** for already-installed locales |
| Local engine with model choice ("Local Whisper.cpp", as in the design) | **`whisper-rs` 0.16.0 with the `metal` feature** | 0.16.0, released 2026-03-12. Repo moved to **Codeberg**; the GitHub repo is archived. Bundles whisper.cpp **1.8.3**, while upstream is at **v1.9.6 (2026-11-23)** | **+1.73 MB** binary **[measured]**. RAM while loaded: tiny.en-q5_1 ≈ **127–135 MB**, base.en-q8_0 ≈ **202 MB** peak RSS **[measured]**. Must be unloaded after use |
| Future multi-family local engine | `transcribe-cpp` 0.6.0 (Handy's engine: Whisper, Parakeet, Moonshine and more on ggml/Metal) | 0.6.0, released 2026-12-07, MIT | **+9.1 MB** binary **[measured]**. Too large for v1. Revisit later |
| Cloud engine | **OpenAI-compatible `/v1/audio/transcriptions`** client (Groq, OpenAI and others; configurable base URL and key). The real Wispr Flow API only if Wispr approves us | hand-rolled, about 120 LOC | 0 B on macOS when built on NSURLSession |
| HTTP (cloud calls and model download) | **NSURLSession via `objc2-foundation`** on macOS. `ureq` 3.6.0 with `native-tls` on Windows/Linux later | objc2-foundation 0.3.2 (already in GPUI's tree). ureq 3.6.0 released 2026-12-05 | NSURLSession **+0 TLS code**. ureq+native-tls **+469 KB**, ureq+rustls **+2.65 MB** **[measured]** |
| Audio capture | **`cpal` 0.18.2** (CoreAudio AUHAL, built on the objc2 0.3 crates GPUI already uses). Open the stream on fn-down, **drop it** on fn-up | 0.18.2, released 2026-08-16 (repo pushed 2026-12-18) | **+103 KB**, 22 crates in total (most are shared with GPUI) **[measured]** |
| Resample to 16 kHz mono f32 | **Hand-rolled**: downmix, then a windowed-sinc FIR decimator for 48 kHz → 16 kHz (exactly ÷3), with linear interpolation as fallback for odd rates. The Apple engine path can use `AVAudioConverter` inside the Swift shim instead | hand-rolled, about 60 LOC | 0 B. `rubato` 5.1.1 (released 2026-12-10) is not needed |
| Level meter (HUD waveform bars) | RMS over 50 ms (800 samples at 16 kHz), converted to dBFS and scaled to 0..1, sent to the UI at 20 Hz **only while dictating** | hand-rolled, about 25 LOC | 0 B |
| VAD / silence trimming | **Energy gate** (adaptive noise floor plus hangover) to trim leading and trailing silence and reject empty clips. Upgrade path: `earshot` 2.0.0 | hand-rolled, about 50 LOC. earshot 2.0.0 released 2026-11-28 | 0 B. earshot ≈ 58 KiB, 0 runtime deps **[read]** |
| Model download | NSURLSession download task. **HTTP Range resume** (Hugging Face returns `206`). Write to `models/<name>.part`, verify, then rename | hand-rolled, about 150 LOC | 0 B |
| SHA-256 verification | **CommonCrypto `CC_SHA256_Init/Update/Final`** FFI (not deprecated, unlike MD5/SHA1). `sha2` 0.11.3 on other OSes | hand-rolled, about 20 LOC | 0 B. `sha2` measured at +96 B (hidden by page padding) but adds 10 crates **[measured]** |
| Model storage | `~/Library/Application Support/Kestrel/models/` (the render shows `QuipBar/`, so the brand needs reconciling) | — | Disk only |
| Unloading | `ModelHandle` with an idle timer (default **60 s**, user options: "unload right away", 5 min, "keep warm") and a one-shot GPUI timer. Dropping the context frees the Metal buffers | hand-rolled, about 60 LOC | Back to the idle baseline after the timer fires |
| Post-processing | Engine punctuation (Whisper, Apple), then **hallucination filter**, then **user dictionary** (whole-word, case-aware replace), then smart spacing and capitalization against the text before the cursor | hand-rolled, about 120 LOC | 0 B |
| Insertion | Pasteboard + synthetic ⌘V + clipboard restore (see `02-system-integration.md`). Mark our pasteboard write **transient** and log it to history as a **`Voice`** item directly | shared with module 02 | 0 B |

### Main points

1. **Make Apple SpeechTranscriber the default engine on macOS 26+.** That is a change from the design, whose two cards are "WhisperFlow Wrapper" and "Local Whisper.cpp". Add a third card, "Apple On-Device", and make it the default. Reasons:
   - It adds nothing to the download and only about 47 KB to the binary.
   - It adds no model RAM to our process.
   - Measured tail latency is **0.52 s** after key release while streaming (**0.40 s** warm in batch mode through the Rust FFI).
   - Published English WER is about 2.1% on LibriSpeech test-clean, better than Whisper Small.
   - It fits the "< 25 MB idle" goal exactly, because the model lives in a system XPC service that exits when idle.
2. **Whisper.cpp is the "power" option.** It covers about 100 languages, works offline on older macOS, gives a choice of model, and is the cross-platform path. It costs **+1.7 MB** of binary and **130–200 MB of RAM while loaded**, so it must unload after N seconds.
   - On a fresh install or app update, the **first** model load takes **~8 s** because Metal compiles its shaders [measured twice]. After that, loads take 70–100 ms.
   - Prewarm in the background right after install, update or download.
3. **The model sizes in the design are wrong for the quantized files.** On Hugging Face, `ggml-tiny.en-q5_1.bin` is **32.2 MB** (the design says 75 MB) and `ggml-base.en-q8_0.bin` is **81.8 MB** (the design says 142 MB). `ggml-large-v3-turbo-q5_0.bin` is **574.0 MB**, which is correct. The 75 MB and 142 MB figures belong to the unquantized `tiny.en` (77.7 MB) and `base.en` (148.0 MB) files [read: HF API, below].
4. **Wispr Flow now has a developer API, but access needs approval.** The docs say: "Flow API is only available by exclusive access. Your organization must be approved by the Flow team". It is billed per usage token, takes base64 16 kHz WAV, and offers WebSocket and REST.
   - A "WhisperFlow wrapper" therefore means one of three things: (a) the official API after approval, (b) scraping the consumer app's private API, which breaks its terms and must not be done, or (c) an **OpenAI-compatible cloud transcription** endpoint under our own label.
   - Ship (c), and rename the card "Cloud (OpenAI-compatible)". Add a Wispr provider only if Wispr approves us.
5. **The HUD mic indicator only shows while dictating** if we create the capture stream on fn-down and **drop** it on fn-up.
   - Measured start-to-first-buffer: **~0.41 s** for the first open in a process, **0.17–0.24 s** after that.
   - Show the HUD immediately and start capture on the same fn-down event.
   - Do not keep the mic open to pre-roll audio. It would keep the orange indicator on.

---

## 1. Engines behind one `Transcriber` trait

### 1.0 Trait sketch

```rust
/// 16 kHz mono f32 in [-1, 1]
pub struct Pcm16k<'a>(pub &'a [f32]);

pub struct TranscribeOpts<'a> {
    pub language: Option<&'a str>,   // "en", None = auto (whisper/cloud)
    pub prompt_words: &'a [String],  // user dictionary → whisper initial_prompt / Apple contextualStrings / Wispr dictionary_context
    pub app_hint: Option<&'a str>,   // frontmost app name (cloud only, opt-in)
}

pub trait Transcriber: Send {
    fn id(&self) -> EngineId;                     // AppleOnDevice | WhisperCpp(model) | Cloud(provider)
    fn prepare(&mut self) -> Result<()>;          // load model / reserve locale / warm TLS; idempotent
    /// Optional streaming path (Apple supports it; whisper = buffer then batch)
    fn begin(&mut self) -> Result<Box<dyn Session>> { Ok(Box::new(BufferingSession::new())) }
    fn transcribe(&mut self, pcm: Pcm16k, o: &TranscribeOpts) -> Result<String>;
    fn unload(&mut self);                          // drop model / release resources; must be cheap & safe to call twice
    fn resident_bytes(&self) -> u64 { 0 }          // for the "11.4 MB RAM" footer
}
pub trait Session { fn push(&mut self, pcm: &[f32]); fn finish(self: Box<Self>) -> Result<String>; }
```

Run transcription on a dedicated worker thread, not on GPUI's foreground executor. Send results back through a channel and `cx.spawn`. Batch mode (buffer while fn is held, transcribe on release) is enough for whisper. Apple supports true streaming, which removes most of its post-release latency.

### 1a. Apple on-device: SpeechAnalyzer / SpeechTranscriber (macOS 26+) and SFSpeechRecognizer

**Is it Swift-only? Yes [read: SDK].**
- `Speech.framework/Headers/*.h` in the macOS 27 SDK declares only the legacy `SF*` classes.
- `SpeechAnalyzer`, `SpeechTranscriber`, `DictationTranscriber`, `SpeechDetector`, `AssetInventory` and `AnalyzerInput` appear only in `Speech.swiftmodule/arm64e-apple-macos.swiftinterface`.
- `SpeechAnalyzer` is a Swift `actor`, declared `@available(anyAppleOS 26, *)`. Results arrive as an `AsyncSequence`.
- `objc2-speech` 0.3.2 (2025-10-04) therefore covers only `SFSpeech*`.
- macOS 27 adds `AnalyzerInput(buffer: CMReadySampleBuffer…)` and deprecates `AnalyzerInput.buffer` [read: swiftinterface]. The core API is unchanged from 26.

**Availability on this machine [measured]:**
- `SpeechTranscriber.isAvailable == true`.
- `installedLocales` includes en_US, en_AU, en_CA, en_SG and en_IN.
- `AssetInventory` reported `.supported` for `SpeechTranscriber` and `.installed` for `DictationTranscriber`.
- `assetInstallationRequest` returned nothing to download.
- **No permission prompt appeared** when run from Terminal (which already has mic permission). I did not test whether a bundled `.app` needs `NSSpeechRecognitionUsageDescription` or a Speech Recognition TCC grant for SpeechAnalyzer. Check this in Phase 1, and add the plist key anyway.

**How to call it from Rust:** use a Swift static library with `@_cdecl` exports, built by `swiftc` from `build.rs`. **No `swift-bridge` or `swift-rs` dependency is needed** [measured]. I built and ran this setup:

```swift
// swift/shim.swift  (built: swiftc -O -wmo -parse-as-library -emit-library -static -module-name KestrelSpeech -target arm64-apple-macos26.0)
@_cdecl("kestrel_apple_transcribe")
public func kestrel_apple_transcribe(_ pcm: UnsafePointer<Float>, _ n: Int, _ lang: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>? {
  // copy samples → AVAudioPCMBuffer(16k f32) → AVAudioConverter to SpeechAnalyzer.bestAvailableAudioFormat (16k Int16 here)
  // let st = SpeechTranscriber(locale: loc, preset: .transcription); AssetInventory.assetInstallationRequest(...)?.downloadAndInstall()
  // analyzer.start(inputSequence: stream); yield; finish; finalizeAndFinishThroughEndOfInput(); collect results where isFinal
  // bridged sync via DispatchSemaphore + Task.detached; returns strdup(text)
}
@_cdecl("kestrel_free") public func kestrel_free(_ p: UnsafeMutablePointer<CChar>?) { free(p) }
```
```rust
// build.rs (essentials)
println!("cargo:rustc-link-lib=static=kestrelspeech");
println!("cargo:rustc-link-search=native=/usr/lib/swift");
println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");     // REQUIRED: libswift_Concurrency is @rpath
println!("cargo:rustc-link-search=native={toolchain}/usr/lib/swift/macosx"); // for static compat shims
for f in ["Speech","AVFoundation","AVFAudio","Foundation","CoreMedia"] { println!("cargo:rustc-link-lib=framework={f}"); }
```

- The first link worked but **failed at launch**: `@rpath/libswift_Concurrency.dylib` did not resolve until I added `-rpath /usr/lib/swift` [measured].
- The Swift runtime ships with the OS (`/usr/lib/swift`), so it costs nothing in the binary.
- Weak-link `Speech` (`-weak_framework Speech`) and gate on `#available(macOS 26)` if we ever support macOS < 26.

For production, use a streaming API (`begin`/`push`/`finish`) instead of the blocking one:
- `kestrel_st_begin(locale, ctx, cb)` creates the analyzer, calls `prepareToAnalyze(in:)` and starts a results `Task` that calls a C callback for volatile and final text.
- `kestrel_st_push(h, ptr, n)` yields `AnalyzerInput` into the `AsyncStream`.
- `kestrel_st_finish(h)` calls `finalizeAndFinishThroughEndOfInput()` and delivers the final text through the callback.

**Measurements (M2, 10.45 s utterance):**

| Mode | Setup | Latency after end-of-audio | Output on the test clip | Process RSS |
|---|---|---|---|---|
| `SpeechTranscriber` `.progressiveTranscription`, fed in real time in 100 ms chunks (Swift) | `prepareToAnalyze` 0.62 s | **0.52 s** | "The page 99 latency spike on the rust worker settled after we bumped the connection pool 232. Let's shape the fix…" | 18 MB (Swift CLI) |
| `DictationTranscriber` (`.shortForm`, `.punctuation`), fed in real time | 0.30 s | 2.39 s | "…the connection to 232. Let's ship the fix…" | — |
| `SpeechTranscriber` from Rust through the `@_cdecl` shim, batch | — | **0.98 s cold / 0.40 s warm** | same as row 1 | **22 MB** total (Rust binary 349 KB) |
| System XPC `localspeechrecognition` (a separate per-client instance) during the run | — | — | — | **~80 MB**, gone about 20 s later [measured with `ps`] |

**Accuracy [read]:**
- On LibriSpeech, SpeechAnalyzer scores **2.12% / 4.56%** WER (test-clean / test-other), against 3.74% / 7.95% for Whisper Small, and runs about 3× faster ([get-inscribe benchmark](https://get-inscribe.com/blog/apple-speech-api-benchmark.html), M2 Pro).
- The legacy `SFSpeechRecognizer` scored **9.02% / 16.25%** in the same test.
- On a 25-language test, English WER was Apple **6.7%**, Parakeet v3 **4.5%** and Whisper large-v3-turbo **3.9%**. Apple ran at about 64× real time, against 20× and 13× ([dev.to/yapapp](https://dev.to/yapapp/parakeet-tdt-v3-vs-whisper-large-v3-turbo-vs-apple-speech-25-language-on-device-benchmark-on-apple-3d5n)).
- On Argmax OpenBench earnings22, WER was Apple 17, whisper-large-v3-turbo 15.4 and Parakeet v2 14.69 ([OpenBench](https://github.com/argmaxinc/OpenBench/blob/main/BENCHMARKS.md)).
- Locale coverage is about 42 locales across 22 languages, against about 100 languages for Whisper ([summary](https://news.ycombinator.com/item?id=48894752)).

**Legacy `SFSpeechRecognizer` [read: SDK headers]:**
- It is not deprecated in the macOS 27 SDK.
- `requiresOnDeviceRecognition` is available from macOS 10.15, `addsPunctuation` from 13, and `customizedLanguageModel` from 14.
- It is callable directly through `objc2-speech` 0.3.2, with no Swift needed.
- It requires the Speech Recognition TCC prompt plus `NSSpeechRecognitionUsageDescription`.
- Its accuracy is far worse (above). **Use it only as a fallback for macOS < 26**, if we support those at all.

**Recommended:** use `SpeechTranscriber` (not `DictationTranscriber`, which was 4.6× slower on release in my test and gave a different but similar-quality result) with the `.progressiveTranscription` preset. Feed it live while fn is held. Pass dictionary words through `AnalysisContext` (contextual strings) to bias recognition.

**Risks:**
- It needs a `swiftc` toolchain at build time. Command Line Tools is enough; I verified this. Windows and Linux builds compile the shim out.
- The Swift-concurrency to C callback bridge needs care. Deliver callbacks on a background queue and hop to GPUI.
- The locale asset may need a download the first time on some machines. `AssetInventory.assetInstallationRequest` returns a `Progress` we can show in the Settings pane.
- It does not handle numbers well, for example "thirty two" came out as "232" in my test.

### 1b. whisper.cpp via `whisper-rs`

**Maintenance [read]:**
- `whisper-rs` **0.16.0** and `whisper-rs-sys` **0.15.0** were released **2026-03-12**.
- The crate's repository field points to **Codeberg** (`codeberg.org/tazz4843/whisper-rs`). The last Codeberg commit is 2026-03-14 ("Update PR template"), and the repo has 69 stars.
- The **GitHub repo is archived** (last push 2025-07-30). So the move to Codeberg is confirmed.
- The sys crate **vendors whisper.cpp 1.8.3** (`project("whisper.cpp" VERSION 1.8.3)` in the crate tarball). Upstream `ggml-org/whisper.cpp` is at **v1.9.6 (2026-11-23)**, with its last commit on 2026-12-11.
- So whisper-rs works, with 1.5M downloads in 90 days, but it **lags upstream by about 9 months**. If we need newer upstream code, fork the sys crate or point it at a vendored whisper.cpp; `whisper-rs-sys` supports building against a system or custom source through environment variables [inferred from build.rs; verify].
- The build needs **cmake**, which is installed here. A clean build took 50 s on the M2.

**Binary size [measured]:**
- `whisper-rs` with `metal`, plus `hound`, is **2,034,048 B (+1.73 MB)**.
- It links Accelerate, Metal, MetalKit and libc++ dynamically. The ggml-metal shader source is embedded.
- The CoreML feature (`coreml`) is separate and also needs `*-encoder.mlmodelc` downloads: 15 MB (tiny), 38 MB (base) and **1.17 GB for large-v3-turbo** [read: HF]. Skip CoreML, because Metal is already fast enough (below).

**Latency and RAM [measured]** (M2 GPU, greedy decoding, `single_segment`, `no_context`, 10.45 s audio):

| Model (file size) | Load (Metal shaders cached) | **First load after install or rebuild** | 1st inference | Warm inference | Flash-attn warm | Peak RSS |
|---|---|---|---|---|---|---|
| tiny.en-q5_1 (32.2 MB) | 70 ms | **7.7–8.7 s** | 290–670 ms | **138–143 ms** | **111 ms** | **127–135 MB** |
| base.en-q8_0 (81.8 MB) | 83 ms (660 ms first) | — | 370–430 ms | **249–252 ms** | **199 ms** | **202 MB** |
| tiny.en-q5_1, CPU only | 73 ms | — | 263 ms | 258 ms | — | 189 MB |
| base.en-q8_0, CPU only | 100 ms | — | 730 ms | 592 ms | — | 278 MB |

- Output quality on the clip: tiny gave "…pool to 32. Let's shape the fix…", and base gave the same with "Rust" capitalised. Both handled "32" better than Apple did.
- large-v3-turbo-q5_0 (574 MB) was **not measured** because this machine had only about 1 GB of free disk. Expect peak RSS well above 600 MB and roughly 1–2 s for 10 s of audio on an M2 [inferred]. Label it "best accuracy, multilingual, heavy" in the UI.
- The settings render says "~120ms latency" for tiny. I measured 111–143 ms warm, which is consistent, but the **first** inference after a load is 0.3–0.7 s.

**Recommended settings:** `flash_attn(true)`, `use_gpu(true)`, greedy `best_of=1`, `no_context`, `single_segment` for clips under 30 s, `suppress_blank`, `no_speech_thold`. Set `initial_prompt` to the user's dictionary words.

**Metal cold-compile risk:**
- The first load with a new binary takes about 8 s, measured twice after rebuilds.
- Mitigation 1: call `prepare()` once in the background after first launch, after an app update, and after a model download, while the user is not dictating.
- Mitigation 2: ship a precompiled `default.metallib` (ggml `GGML_METAL_EMBED_LIBRARY=OFF` with the metallib in Resources) [inferred; verify it removes the compile].

### 1c. Other local options (December 2026)

| Option | Status [read] | Size / RAM / speed | Why not for v1 |
|---|---|---|---|
| **`transcribe-cpp`** 0.6.0 (handy-computer/transcribe.cpp, MIT, created 2026-04, 2.3k★, v0.6.0 on 2026-12-07). Used by **Handy** (43k★, v0.10.3 on 2026-12-07), which moved all its models to it | 16 families on ggml with Metal, Vulkan and CUDA: Whisper, Parakeet, Moonshine, Canary, Qwen3-ASR, SenseVoice and more. Includes VAD, streaming, language ID and diarization. GGUFs on HF under `handy-computer/*`. **Also loads legacy whisper.cpp `.bin` files** [measured] | **+9.1 MB** binary [measured]. moonshine-base Q8_0 (77.5 MB): ~500 ms warm, RSS 111–138 MB. whisper base.en via transcribe-cpp: 204 ms warm, RSS 245 MB. Same ~7.6 s Metal first-load [measured] | Five times larger than whisper-rs, and very young. Moonshine was slower than whisper base on Metal in my test. **Strong candidate if we later want Parakeet** |
| **NVIDIA Parakeet TDT 0.6B v2 (English) / v3 (25 languages)** | v3 last modified on HF 2026-08-05, v2 2026-11-19. GGUF Q4_K_M 475 MB, Q8_0 730 MB. ONNX int8 encoder 636 MB + decoder 30 MB | About 30× real time on M4 Max CPU (transcribe-rs). On Argmax earnings22, v2 has the lowest WER of the group (14.69) | Downloads of 0.5–0.7 GB and RSS of 700 MB+ for an accuracy gain over Apple or whisper-base that a dictation user may not notice. Revisit for a "best accuracy" tier as an alternative to large-v3-turbo |
| **Moonshine** (moonshine-ai, v0.1.6 on 2026-11-06). Streaming tiny/small/medium models | moonshine-base Q8 GGUF 77.5 MB. Streaming-small Q8 198 MB | Measured ~0.5 s for 10 s through transcribe-cpp on M2 (above) | Not faster than whisper.cpp base on Metal. Mainly interesting for low-power CPU devices (Linux, ARM) |
| **sherpa-onnx** (k2-fsa, 16.7k★, pushed 2026-12-19; Rust crate `sherpa-onnx` 2.0.4 on 2026-12-09) | Every model family through ONNX Runtime | ONNX Runtime adds **≥ 8 MB** ([earshot README](https://github.com/pykeio/earshot)). `sherpa-rs` (thewh1teagle) is **archived** | Too much binary weight, and ORT is a second ML runtime |
| **`transcribe-rs`** 0.3.12 (2026-10-02, cjpais) | `onnx` (Parakeet, Canary, Moonshine…), `whisper-cpp`, `openai` features | Parakeet int8 about 30× real time on M4 Max | ORT size. Its author has since moved Handy to transcribe-cpp |
| **`candle-transformers`** 0.11.1 (2026-10-31) Whisper | Pure Rust, Metal backend | Big compile, slower than whisper.cpp for Whisper on Metal [inferred], no GGML quant parity | Large dependency tree |
| **Distil-Whisper** | Available as ggml weights | Similar to large-v3-turbo | Turbo already covers this |
| **FluidAudio** (Swift, CoreML/ANE Parakeet; v0.18.7 on 2026-12-12) | Swift package that could go in our Swift shim | ANE inference keeps the GPU free | Pulls a Swift package and models into the shim. Revisit if Apple's own engine falls short |

### 1d. Cloud

**Wispr Flow [read: [api-docs.wisprflow.ai](https://api-docs.wisprflow.ai/quickstart)]:**
- Approval is required ("Flow API is only available by exclusive access…", contact enterprise@).
- Billing is per usage token (see [usage & billing](https://api-docs.wisprflow.ai/usage_billing)).
- Endpoints are WebSocket `wss://platform-api.wisprflow.ai/api/v1/dash/client_ws` (recommended, using client tokens) and a REST API (slower; max 25 MB or 6 min of audio).
- There is also a Warm Up API.
- Audio is **base64 16 kHz PCM WAV**.
- The request `context` supports `dictionary_context`, `app{name,type}`, `textbox_contents{before_text,selected_text,after_text}` and more ([request schema](https://api-docs.wisprflow.ai/request_schema)). This is the "custom dictionary sync" and "auto-formatting" the design's card refers to.
- Unofficial reverse-engineered clients exist (e.g. `flowscribe`, `wisprflow-sdk`). **Do not use them**, because they break the terms of service and can break without warning.
- A separate "Enterprise API" (developers.wisprflow.ai) is read-only meetings data and has nothing to do with dictation.

**Realistic cloud providers [read; prices from third-party summaries in Dec 2026, so check before shipping]:**

| Provider | Endpoint style | Price | Notes |
|---|---|---|---|
| Groq `whisper-large-v3-turbo` | OpenAI-compatible multipart `POST /openai/v1/audio/transcriptions` | **$0.04 per audio hour**, minimum 10 s billed per request ([Groq models](https://console.groq.com/docs/models), [summary](https://costperoutput.com/groq-whisper-pricing)) | Fastest and cheapest. Free tier reportedly cut on 2026-12-14 |
| OpenAI `gpt-transcribe` | Same API | about $0.0045/min. **whisper-1, gpt-4o-transcribe and gpt-4o-mini-transcribe shut down on 2027-02-26** ([costgoat](https://costgoat.com/pricing/openai-transcription)) | Do not hard-code model names. Make the model a setting |
| Deepgram Nova-3 | REST and WebSocket | $0.0043/min pre-recorded, $0.0048 promo / $0.0077 list streaming ([AssemblyAI blog](https://www.assemblyai.com/blog/deepgram-alternatives)) | Streaming gives the lowest tail latency |
| ElevenLabs Scribe v2/v3 | REST and WebSocket | about $0.22–0.39 per hour (sources conflict) | — |

**Recommended:** one `CloudTranscriber` that speaks the **OpenAI-compatible multipart API**, with a configurable base URL, model and key, stored in the Keychain. That covers Groq, OpenAI, local servers and others.
- Send 16 kHz mono 16-bit WAV: 10 s ≈ 320 KB. Encoding WAV is about 20 LOC, so no `hound` is needed.
- Send the dictionary as the `prompt` parameter.
- Add a `WisprTranscriber` (WebSocket) only after Wispr approves us. Until then, rename the design's card from "WhisperFlow Wrapper" to "Cloud (OpenAI-compatible)". Do not use the Wispr name without the API.

**HTTP client [measured / read]:**

| Option | Added size | Notes |
|---|---|---|
| **NSURLSession** (`objc2-foundation` features `NSURLSession`, `NSURLRequest`, `NSURLResponse`, `NSData`) | **0 B of TLS code**, a few KB of glue | Uses the system TLS stack, system proxies and pinning. Has `cancelByProducingResumeData:` for downloads. Completion-handler blocks through `block2`, which is already in GPUI's tree |
| `ureq` 3.6.0 + `native-tls` | **+469 KB** | Security.framework on macOS, SChannel on Windows, OpenSSL on Linux. **Best cross-platform pick** |
| `ureq` 3.6.0 + `rustls` | **+2.65 MB** | Pure-Rust crypto weighs a lot |
| `reqwest` 0.13.5 | not measured. Pulls in tokio and hyper | No |
| GPUI's `http_client` | `gpui_http_client` is **only a trait** (deps: http, http-body, bytes, futures, url, serde). Zed's real implementation is a separate `reqwest_client` crate (rustls) [read: `zed-industries/gpui` `crates/http_client/Cargo.toml`, HEAD 2026-12-19] | Implementing GPUI's `HttpClient` trait on top of NSURLSession is possible, but nothing needs it yet |

---

## 2. Audio capture

**Recommended: `cpal` 0.18.2, opened on fn-down and dropped on fn-up.**
- It is cross-platform (CoreAudio, WASAPI, ALSA/PipeWire).
- On macOS it uses `objc2-core-audio`, `objc2-audio-toolbox` and `objc2-foundation` 0.3, the same family GPUI pins (=0.3.2). It adds only **+103 KB** and 22 crates in total [measured].
- Callbacks run on the CoreAudio IO thread. Push samples into a pre-allocated SPSC ring or `Vec` with capacity for about 60 s. Do no allocation in the callback.
- Use `default_input_config()`. On this M2 the input is **48 kHz mono f32** [measured through AVAudioEngine; cpal reports the same device format].

**Start latency [measured, AVAudioEngine; cpal uses the same AUHAL so should be similar, inferred]:**
- New engine, first in the process: `inputNode` 0.21 s, `start()` 0.10 s, **first buffer 0.41 s**.
- New engine, later in the same process: 0.24 s to the first buffer.
- Reused prepared engine, `start()` after `pause`/`stop`: **0.17–0.21 s**.
- Audio starts flowing from `start()`. Speech before the device starts is lost, so the first ~200 ms after fn-down is not captured.
- Mitigations:
  - (1) Start capture **synchronously in the fn-down event-tap callback**, before showing the HUD.
  - (2) Keep the cpal `Device` handle cached, but **not** a running stream.
  - (3) Show "Listening" only after the first buffer arrives. Users learn to wait for the bars.
  - (4) Bluetooth headsets switching to the HFP profile can add a second or more [inferred from common reports; not measured]. Offer an "Input device" picker that defaults to the built-in mic.

**Mic indicator and idle:** do not keep a running stream to pre-roll audio. An active input unit turns on the orange privacy indicator and burns CPU.
- After fn-up, `drop(stream)` (AudioOutputUnitStop plus dispose) returns to 0 IO threads [inferred; verify with the indicator on a real build].
- Never call `build_input_stream` at launch.

**Permission:**
- `NSMicrophoneUsageDescription` in Info.plist is required, or the process is killed on first capture.
- Check `AVCaptureDevice.authorizationStatus(for: .audio)` up front (`objc2-av-foundation`, or one msg_send). Status 3 means authorized on this machine [measured].
- Request access proactively during onboarding (see module 02's permissions list), not on the first fn press.

**Alternatives considered:**

| Option | Pros | Cons / why not |
|---|---|---|
| AVAudioEngine input tap (`objc2-avf-audio` 0.3.2) | Built-in format conversion to 16 kHz. Voice processing (`setVoiceProcessingEnabled`, AGC/NS) | macOS only. Rebuilding the graph on device changes is fiddly. Start latency is the same (measured above). Keep it as the fallback if cpal has device-switch bugs |
| AudioQueue / AudioUnit raw FFI | No extra crates | About 300 LOC of unsafe code that cpal already maintains. Not worth it |

**Resampling:**
- 48 000 → 16 000 is an exact ÷3. Use a 32–48-tap windowed-sinc low-pass (cutoff about 7.5 kHz) and keep every third sample, about 40 LOC. Use linear interpolation after the low-pass for other rates (44.1 kHz).
- Whisper and Apple are robust to this. `rubato` 5.1.1 is better quality but is a crate we do not need.
- On the Apple path, Swift's `AVAudioConverter` can take 48 kHz directly, and `bestAvailableAudioFormat` was 16 kHz Int16 [measured]. Feeding raw 48 kHz to the shim avoids resampling twice.

**Level meter:**
- For each 50 ms window, compute `rms = sqrt(mean(x²))`, then `db = 20·log10(rms+1e-9)`, then `level = clamp((db+60)/60, 0, 1)`.
- Send it over a channel. The HUD bar animation reads the last 5 values.
- Emit only while capturing. When idle, nothing ticks, which keeps idle CPU near 0%.

---

## 3. VAD / silence trimming

For push-to-talk, the user's fn hold already marks the utterance. VAD only needs to:
- trim leading and trailing silence, which saves whisper compute;
- refuse to transcribe near-silent clips, because Whisper hallucinates "Thank you." or "you" on silence;
- (optionally) auto-stop in a future hands-free mode.

**Recommended: an energy gate, about 50 LOC.**
- Track the noise floor as the 10th percentile of 20 ms frame RMS.
- Mark a frame as speech when it is more than 9 dB above the floor.
- Keep 200 ms of padding before and after speech.
- Discard the clip if total speech is under 250 ms.
- Also set whisper's `no_speech_thold` and filter known hallucination strings.

**Upgrade path:** `earshot` 2.0.0 (pykeio, 2026-11-28), if the gate misfires in noisy rooms.
- It is pure Rust with **zero runtime dependencies**, 19 KiB of weights and about 58 KiB of code.
- It takes 16 kHz frames of 256 samples (16 ms).
- Its AUROC (0.93/0.94) is close to Silero v6 (0.94/0.95) and much better than WebRTC (0.74/0.65) [read: [earshot README](https://github.com/pykeio/earshot)].

**Not chosen:**
- `webrtc-vad` 0.4.0: last release **2019-10-01**, a C build, worst accuracy.
- Silero VAD (`voice_activity_detector` 0.2.1 or `silero-vad-rs`): needs ONNX Runtime (+8 MB or more).
- transcribe.cpp's built-in VAD: only if we adopt that engine.
- Apple's `SpeechDetector` module, which Apple's own path can use for free.

---

## 4. Model management

**Catalogue [read: HF API `ggerganov/whisper.cpp`, revision `5359861c739e955e79d9a303bcbc70fb988958b1`, files last modified 2024-10-29]:**

| UI name | File | Bytes | SHA-256 (= HF `x-linked-etag`) |
|---|---|---|---|
| whisper-tiny.en-q5_1 | `ggml-tiny.en-q5_1.bin` | 32,166,155 (**32.2 MB**, not 75 MB) | `c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b` |
| whisper-base.en-q8_0 | `ggml-base.en-q8_0.bin` | 81,781,811 (**81.8 MB**, not 142 MB) | `a4d4a0768075e13cfd7e19df3ae2dbc4a68d37d36a7dad45e8410c9a34f8c87e` |
| whisper-large-v3-turbo-q5_0 | `ggml-large-v3-turbo-q5_0.bin` | 574,041,195 (574 MB ✓) | `394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2` |
| (option) small.en-q5_1 | `ggml-small.en-q5_1.bin` | 190,098,681 | `bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30` |

Hard-code `{url pinned to revision sha, size, sha256}` in the binary. Use URL `https://huggingface.co/ggerganov/whisper.cpp/resolve/<rev>/<file>`.

**HF behaviour [measured with curl]:**
- `resolve` returns **302** to `us.aws.cdn.hf.co/xet-bridge-us/…`.
- The headers include `x-linked-size` and `x-linked-etag`, which is the file's SHA-256. That lets us cross-check against the hard-coded value.
- A `Range: bytes=100-199` request returns **206** with `content-range: bytes 100-199/32166155`. **Resume works.**

**Download flow (macOS, NSURLSession):**
1. Write to `models/<file>.part`, using `NSURLSessionDataTask` with a `Range: bytes=<len(.part)>-` header.
   - Alternatively use `downloadTask` plus persisted `resumeData`. The data task with Range is simpler to persist across restarts and gives progress from `countOfBytesReceived`.
   - Poll progress with a 250 ms GPUI timer **only while downloading**.
2. Stream each chunk into `CC_SHA256_Update`. If resuming, hash the existing `.part` first.
3. On completion, check `size` and `sha256`. If they match, `rename()` to the final name atomically. If not, delete the file and show an error.
4. Set the `NSURLIsExcludedFromBackupKey` resource value on the models directory. Models are re-downloadable.
5. Check free disk space before starting (`volumeAvailableCapacityForImportantUsage`). The large model needs 574 MB plus headroom.
   - (This machine had only about 1 GB free during testing. Disk-full is a real case: my builds failed with ENOSPC.)

**SHA-256:** `CC_SHA256_Init/Update/Final` from libSystem's CommonCrypto. It is **not deprecated**; only MD2/MD4/MD5/SHA1 carry `API_DEPRECATED` in the macOS 27 `CommonDigest.h` [read]. It takes about 20 LOC of FFI. `sha2` 0.11.3 also measured near zero (+96 B, page padding) but pulls 10 crates (digest, block-buffer, hybrid-array, typenum, cpufeatures, const-oid…) [measured]. Use `sha2` only on Windows and Linux.

**Storage:**
- Store models in `~/Library/Application Support/Kestrel/models/`. The design shows `QuipBar/`, so fix the brand.
- Get the path from `NSFileManager URLsForDirectory:NSApplicationSupportDirectory`. If the app is ever sandboxed, the same call returns the container path.

**Unloading:**
- Hold `Option<WhisperContext>` behind a `ModelHandle`.
- On transcription end, arm a one-shot timer, defaulting to **60 s** ("Keep model warm" options: Off / 60 s / 5 min / Always).
- When the timer fires, drop the context and state. This frees the Metal buffers, so RSS returns to baseline [inferred; verify with `footprint`].
- Also unload on `NSWorkspaceWillSleepNotification` and on memory-pressure warnings (`DISPATCH_SOURCE_TYPE_MEMORYPRESSURE`).
- The Apple engine needs no unload. The system XPC service exits on its own about 20 s later [measured].

---

## 5. Text post-processing and insertion

**Pipeline:**
1. **Engine output.** Whisper and Apple already add punctuation and capitals.
2. **Clean-up:**
   - Trim the text.
   - Remove whisper artefacts: `[BLANK_AUDIO]`, `(music)`, and a leading space.
   - Drop the whole result if it is only "Thank you." or "you" **and** the VAD saw little speech.
3. **User dictionary:**
   - A list of `{from, to, case_sensitive}`. Apply whole-word, Unicode-aware replacement in about 40 LOC, with no regex crate.
   - Also pass the `to` words as bias: whisper `initial_prompt`, Apple `AnalysisContext` contextual strings, OpenAI `prompt`, Wispr `dictionary_context`.
4. **Context-aware spacing and casing.** Read text before the cursor through the AX API (`kAXSelectedTextRangeAttribute`, `kAXValueAttribute`) where it is available. If the previous character is not whitespace, prepend a space. If we are mid-sentence, lower-case the first letter. Wispr's `textbox_contents` does the same thing on the server side.
5. **Insert** using module 02's pasteboard + ⌘V method.

**Coordination with the clipboard module:**
- The design's popover has a **"Voice Transcript"** item kind ("Kestrel Voice · 86 chars"), and the menu has "Copy Last Dictation".
- The dictation module therefore calls `clipboard_history.insert(Item::Voice{ text, engine, duration })` **directly**.
- It then writes the pasteboard with `org.nspasteboard.TransientType` (plus `ConcealedType`) set, so that our own pasteboard watcher and third-party managers (Maccy, Raycast) **skip** the paste.
- It also records the resulting `changeCount` so our watcher ignores that exact change even if the transient marker is stripped.
- After pasting, restore the previous pasteboard contents. Restore on a confirmed timer (≥150–300 ms), not a fixed short delay. Handy's issue #502 shows old clipboard contents getting pasted under load.
- The restore write must also be marked transient, so it does not create a duplicate history entry.
- "RAM-only buffer" in the HUD means audio is never written to disk. Keep PCM in memory and zero it after transcription.

**Fallback when there is no focused text field** (AX focused element is not editable): leave the text on the clipboard and show "Copied — no text field focused".

---

## 6. Windows / Linux, briefly

| | Windows | Linux |
|---|---|---|
| OS engine | Legacy `Windows.Media.SpeechRecognition` (WinRT; dictation quality is poor). **New Windows AI "Speech Recognition API"** announced at Build 2026: on-device, CPU or NPU, **public preview, English first** ([Windows dev blog](https://blogs.windows.com/windowsdeveloper/2026/06/02/build-2026-furthering-windows-as-the-trusted-platform-for-development/), [heise](https://www.heise.de/en/news/Local-speech-recognition-for-Windows-without-cloud-11318683.html)). Revisit at GA | None. Use whisper.cpp |
| Local | whisper-rs with CPU, or Vulkan through ggml | whisper-rs with CPU or Vulkan |
| Capture | cpal (WASAPI) | cpal (ALSA; PipeWire is optional in 0.18) |
| HTTP | ureq + native-tls (SChannel) | ureq + native-tls (OpenSSL) or rustls |
| Hash | `sha2` | `sha2` |
| Insert | `SendInput` Ctrl+V + clipboard restore. Exclude the write from history with `ExcludeClipboardContentFromMonitorProcessing` | `wtype` / `ydotool` / XTest, and the primary selection (Handy uses Shift+Insert) |

---

## 7. Phases

1. **Phase 1 (MVP):**
   - cpal capture, the resampler, the RMS meter for the HUD and the energy gate.
   - Apple `SpeechTranscriber` through the Swift `@_cdecl` shim, in batch mode first, then streaming.
   - Insertion through module 02 and a Voice history item.
   - This needs **no network and no model download**, so dictation works on first launch.
2. **Phase 2:**
   - `whisper-rs` (Metal, flash-attn) plus the model manager: NSURLSession, Range resume, CC_SHA256, revision-pinned catalogue, idle unload, background prewarm after install or update.
   - Fix the design's size labels.
3. **Phase 3:**
   - Cloud `OpenAI-compatible` transcriber (Groq default suggestion) with the key in the Keychain and dictionary-as-prompt.
   - Apply for Wispr API access. If approved, add a `WisprTranscriber` over WebSocket with `dictionary_context` and `textbox_contents`.
4. **Phase 4:**
   - Windows/Linux: ureq+native-tls, sha2, whisper-rs CPU/Vulkan.
   - Evaluate transcribe-cpp or Parakeet for an "accuracy" tier.

---

## 8. Risks

- **Swift toolchain in the build.** Build machines need Xcode or Command Line Tools. The `-rpath /usr/lib/swift` is mandatory. Gate the shim with `cfg(target_os = "macos")` and a build-time check for `swiftc`.
- **SpeechAnalyzer permission model** inside a signed `.app` is unverified (see 1a). Test in Phase 1.
- **Metal first-load stall** (~8 s) on whisper.cpp and transcribe.cpp. Prewarm, or ship a precompiled metallib.
- **whisper-rs lag.** Vendored whisper.cpp 1.8.3 against 1.9.6 upstream, a small Codeberg project, and the GitHub repo archived. Be ready to fork the sys crate.
- **OpenAI model churn.** Several transcription models shut down on 2027-02-26. Make the cloud model name a configurable string.
- **Memory.** Loaded whisper uses 130–200 MB or more, which breaks the "< 25 MB" idle goal unless unload works. The settings footer should show live RSS, so a model left warm is visible.
- **First ~200 ms of speech lost** on device start. Wispr and Handy have the same limit. Make the HUD state clear about when listening has started.

## 9. Revisit when

- whisper-rs publishes a release on whisper.cpp ≥ 1.9, or goes quiet past mid-2027. If it goes quiet, fork the sys crate or move to transcribe-cpp.
- transcribe-cpp lets you build with only the families you enable and its binary falls under about 3 MB. Then it could replace whisper-rs and add Parakeet.
- Apple adds new SpeechTranscriber locales, or ships an ObjC or C API for SpeechAnalyzer. An ObjC API would remove the Swift shim.
- Wispr opens its API to self-serve access.
- The Windows AI Speech Recognition API reaches GA.
- Users report bad accuracy in noise with the energy gate. Then switch to `earshot`.
- `objc2-*` framework crates move past 0.3.2 in lock-step with GPUI.

## Sources (beyond the inline links)

- crates.io API (queried 2026-12-19):
  - whisper-rs 0.16.0 / whisper-rs-sys 0.15.0 (2026-03-12)
  - cpal 0.18.2 (2026-08-16)
  - rubato 5.1.1 (2026-12-10)
  - ureq 3.6.0 (2026-12-05)
  - reqwest 0.13.5 (2026-09-08)
  - sha2 0.11.3 (2026-11-30)
  - earshot 2.0.0 (2026-11-28)
  - webrtc-vad 0.4.0 (2019-10-01)
  - voice_activity_detector 0.2.1 (2025-08-04)
  - sherpa-onnx 2.0.4 (2026-12-09)
  - sherpa-rs 0.6.8 (2025-10-05, repo archived)
  - transcribe-rs 0.3.12 (2026-10-02)
  - transcribe-cpp 0.6.0 (2026-12-07)
  - candle-transformers 0.11.1 (2026-10-31)
  - ort 2.0.0-rc.15 (2026-10-19)
  - swift-rs 1.0.9 (2026-10-10)
  - swift-bridge 0.1.59 (2026-01-06)
  - objc2 0.6.5 (2026-10-05)
  - objc2-speech / objc2-avf-audio / objc2-foundation 0.3.2 (2025-10-04)
  - gpui 0.3.0 (2026-12-09)
- Codeberg API `tazz4843/whisper-rs` (last commit 2026-03-14). GitHub API `tazz4843/whisper-rs` (archived).
- GitHub `ggml-org/whisper.cpp` releases (v1.9.6, 2026-11-23).
- Hugging Face API trees for `ggerganov/whisper.cpp`, `handy-computer/*` and `istupakov/parakeet-tdt-0.6b-v3-onnx`.
- macOS 27 SDK: `Speech.framework` headers and swiftinterface, `CommonCrypto/CommonDigest.h`.
- Wispr: [quickstart](https://api-docs.wisprflow.ai/quickstart), [llms.txt](https://api-docs.wisprflow.ai/llms.txt), [request schema](https://api-docs.wisprflow.ai/request_schema).
- [Handy README](https://github.com/cjpais/Handy), [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp), [transcribe-rs](https://github.com/cjpais/transcribe-rs).
