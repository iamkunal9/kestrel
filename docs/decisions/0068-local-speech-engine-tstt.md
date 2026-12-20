# 0068. Local speech engine: vendored tstt (Parakeet, Cohere Nano) replaces whisper-rs

- **Status:** Accepted
- **Date:** 2026-12-20
- **Supersedes:** the local whisper.cpp engine of ADR-0021 and ADR-0032 (their Apple and
  cloud engine decisions stay in force)

## Context
The optional local engine was whisper.cpp through `whisper-rs` with Metal, behind the
off-by-default `whisper` feature: +~1.7 MB binary, 130–200 MB RAM while loaded, a CMake
build, and an idle-unload timer because loading was slow. The user proposed
[tstt](https://github.com/spelabs-ai/tstt): plain C99, no dependencies, int8 kernels with
runtime CPU dispatch, memory-mapped models, MIT. It runs NVIDIA Parakeet (English) and
Cohere Transcribe 2 Nano (14 languages).

Trial on this Mac (M-series, 4 threads), 9 synthetic English clips of 3–19 s in US, UK
and Indian voices plus one Spanish clip; models warm:

| Engine | WER | Time per clip | Peak RSS | Download |
|---|---|---|---|---|
| tstt Parakeet 110M q8 | 1.8% | 0.02–0.07 s | 128 MB | 117 MB |
| tstt Cohere Nano q8 | 1.8% (Spanish exact) | 0.06–0.30 s | 447 MB | 446 MB |
| Apple SpeechTranscriber | 2.9% | 0.09–0.37 s | (system daemon) | 0 |
| whisper base.en q8 (previous default) | 2.9% | 0.18–0.34 s | 292 MB | 82 MB |
| whisper large-v3-turbo q5 | ~same | 1.8–2.2 s | 794 MB | 574 MB |
| tstt Tiny (conformer-ctc-small) | 10.5% | 0.01–0.10 s | 28 MB | 14 MB |

Most remaining "errors" are formatting ("4.30" vs "four thirty"). A first call after the
model's pages are cold took ~1 s (Parakeet) / ~2.4 s (Cohere). In the app (debug build),
an 18.7 s clip transcribed in 102 ms after a 0.74 s load-and-warm-up.

## Decision
Vendor tstt's library sources (commit e4b3532, `crates/kestrel-mod-voice/vendor/tstt/`)
and build them with the `cc` crate (already in the tree) from `build.rs`, mirroring the
upstream Makefile's per-ISA kernel objects. Remove `whisper-rs`. The engine sits behind
the `local` feature of kestrel-mod-voice, which the app's `voice` feature now turns on
(+231,760 B release binary: 7,953,680 B).

Catalogue: Parakeet TDT-CTC 110M q8 (default) and Cohere Nano q8, downloaded from tstt's
GitHub release v0.3.0 with the existing Range-resume downloader and verified against
pinned SHA-256 hashes. Tiny is left out (too many errors for dictation).

Runtime: `tstt_load` (mmap) once, up to 4 threads, then one 0.5 s silent pass so the
weights are paged in while the user is still speaking (`begin` runs on key-down). Clips
over 30 s use `tstt_transcribe_chunked`. The language setting maps to a two-letter code
for Cohere ("auto" when unset or unsupported). The model is freed 60 s after last use, as
before. Settings migrate: engine "whisper" reads as "local", `whisper_model` as
`local_model`, an unknown id falls back to Parakeet; the Metal toggle is gone (CPU only).

## Alternatives considered

### Option A — Keep whisper-rs
- **Pros:** Mature, GPU (Metal), many languages in one model.
- **Cons:** 7× larger in the binary, 2–6× slower on dictation-length clips in the trial,
  more RAM, slower load (needed the 60 s unload to be worth it), CMake build.
- **Why not:** tstt beat it on every measure that matters for dictation.

### Option B — Link tstt as a prebuilt library or call its CLI/server
- **Why not:** A prebuilt binary is an unreviewed supply-chain input; the CLI/server
  would be an extra process and a localhost socket. Vendored source is ~330 KB of C.

### Option C — Ship Tiny too
- **Why not:** 10.5% WER in the trial; Parakeet is only 117 MB.

## Consequences
- Good: Local engine in every default build; faster, smaller, less RAM; English
  transcripts come cased and punctuated; Cohere adds 14 languages with detection. No new
  crate; one fewer large dependency tree (whisper-rs-sys, bindgen, cmake).
- Bad / tradeoffs: CPU only (no GPU/ANE); no streaming (dictation is batch anyway);
  young upstream (~25 commits): we pin a commit and update deliberately; NVIDIA weights
  are CC-BY-4.0 (credited in THIRD_PARTY_NOTICES and in Settings).
- Risks: The release binary is now 47 KB under the 8 MB budget in PLAN.md. Model files
  come from tstt's release; a moved tag fails the hash check rather than loading.
  Windows needs a non-MSVC C compiler (tstt has no native Windows build yet).

## Revisit when
- tstt ships a streaming model, a GPU path, or a new model format.
- A cold first dictation is noticeably slow in daily use (consider prewarming at
  module start for users of the local engine).

## Sources
- https://github.com/spelabs-ai/tstt (README benchmarks, `src/tstt.h`, Makefile)
- Trial scripts and results: this ADR's table (run 2026-12-20).
