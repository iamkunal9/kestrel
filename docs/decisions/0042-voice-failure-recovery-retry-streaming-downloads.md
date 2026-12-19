# 0042. Voice failure recovery: keep a failed clip 60 s for Retry; streamed, resumable model downloads

- **Status:** Accepted
- **Date:** 2026-12-19
- **Amends:** 0034 (audio retention after a failed transcription), 0021/0032 (model download transport)

## Context
Systems review M7 and M10 (`docs/reviews/2026-12-19-systems-review.md`, code reading):
- **Downloads.** `http_send` had a wall-clock deadline of timeout + 5 s for the whole request, and models asked for 16 MB Range chunks with a 120 s timeout, written only after the chunk completed. Below ~1 Mbit/s every chunk was cancelled at 125 s and thrown away, so the 574 MB model never progressed. The body existed twice in memory (`NSData` + `Vec`). Any network error aborted with no retry, and a server ignoring `Range` would have had the whole file buffered and spliced into a resumed `.part`.
- **Transcription failures.** ADR-0034 drops the PCM "right after transcription". When the engine fails (cloud network error, Apple asset download inside the 30 s finish timeout, a whisper model missing), the user loses what they said and must repeat it. The legacy `SFSpeechRecognizer` session also kept running after its timeout.

## Decision
**Downloads:** a new platform call `voice::http_stream` drives an `NSURLSession` data task through a session delegate (`URLSession:dataTask:didReceiveData:`) and hands each piece to the caller, which appends it to `<model>.part` immediately. There is no total deadline, only an **idle timeout of 30 s** (`NSURLRequest.timeoutInterval` plus our own watch). Each chunk is retried **3 times** with **2/4/8 s** backoff; any progress resets the count. A **200 to a Range request with start > 0 is rejected** without writing; 4xx is fatal; 408/429/5xx and network errors retry. Bytes are never more than one piece in RAM.
**Failed dictations:** the clip stays in RAM for **60 s** after a failed transcription (never on disk), with **Retry** on the error notice (the HUD notice takes clicks only while it shows that button), in the Voice settings pane and as a "Retry last dictation" command. Retry runs the same engine configuration with a fresh session. A new dictation, success, suspend or the 60 s timer drops it. The legacy recognizer task is cancelled on timeout, like the modern one.

## Alternatives considered

### Option A — `NSURLSessionDownloadTask`
- **What:** Let the system write a temp file; resume with `resumeData`.
- **Pros:** No delegate class.
- **Cons:** The partial file is not ours until completion; `resumeData` is opaque and lost on crash; cannot reject a 200 before bytes are written.
- **Why not:** The `.part` + Range design (ADR-0032) already gives crash-safe resume.

### Option B — Longer total timeout
- **What:** Keep buffered chunks, raise the deadline.
- **Why not:** Still double-buffers 16 MB, still discards partial chunks, and any finite total deadline fails on a slow enough link.

### Option C — Persist failed clips to disk
- **What:** Write the failed PCM to the data directory for later retry.
- **Why not:** Breaks the RAM-only promise (ADR-0034) for spoken content.

### Option D — No retention (ADR-0034 as is)
- **Why not:** Losing dictated speech to a transient network error is the main complaint the review recorded for M10.

## Consequences
- Good: downloads complete on slow or flaky links and resume exactly where they stopped; one transient failure no longer costs the user their dictation.
- Bad / tradeoffs: up to 19 MB (a 5-minute clip) can stay in RAM for 60 s after a failure, and spoken audio lives a minute longer than before. One small Objective-C delegate class in `kestrel-platform`.
- Risks: a server that sends 206 with a different range than asked would corrupt `.part`; the SHA-256 check at the end catches it and discards the file.

## Revisit when
- Asset installation for SpeechTranscriber moves to the settings pane (review M10 second half), which would remove the most common Apple-engine failure.
- Users ask for a longer retry window or for retry after relaunch.

## Sources
- `docs/reviews/2026-12-19-systems-review.md` M7, M10, L7.
- Apple: `NSURLSessionDataDelegate`, `NSURLRequest.timeoutInterval` (idle-based), `NSURLSessionConfiguration.timeoutIntervalForRequest`.
- Measured here: `http_stream` against Hugging Face, 300 KB Range in pieces, early stop; `downloads_resumes_and_verifies_tiny` (32 MB, seeded partial, streamed resume + SHA-256) in 3.8 s.
