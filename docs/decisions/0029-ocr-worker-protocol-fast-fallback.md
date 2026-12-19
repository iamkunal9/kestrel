# 0029. OCR helper protocol: one `--ocr-worker` process per request, fast-mode fallback via a fresh process and a 24 h marker

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
ADR-0020 puts Vision in a helper process and asks for a fallback when accurate recognition stalls in unsigned builds. Measured on this host with the unsigned debug/release binary (macOS 27.0.1):
- Accurate (`VNRequestTextRecognitionLevelAccurate`, default revision) never finished within 8 s; a fast request issued in the same process afterwards waited behind it, and the whole run took 62 s.
- Fast recognition alone: 2–3 s cold on a 2940×1912 screenshot (149 lines), 0.31 s on a 1280×720 image; QR payload decoded correctly; worker peak footprint 31–111 MB, all returned to the OS when it exits.
- Re-running fast in a fresh child after the 8 s timeout: 9–25 s total (the stalled model compile still competes for the ANE/CPU).

## Decision
The app spawns `kestrel --ocr-worker [--pii]` per request (no keep-alive), writes PNG bytes to stdin and reads one JSON object (`level`, `lines[{text, conf, bbox}]`, `codes[{payload, bbox}]`, `pii[bbox]`, optional `error`; boxes normalized, top-left origin); a watchdog kills the helper after 30 s. The worker runs barcode detection, then accurate text recognition on a thread with an 8 s timeout; on timeout or error it writes `ocr-accurate-stalled` in the data dir and re-runs in a fresh `--fast` child, and while that marker is younger than 24 h workers go straight to fast mode. PII patterns run in the worker (`regex`, ADR-0020) and tolerate single spaces that fast OCR inserts into long tokens.

## Alternatives considered

### Option A — Keep the worker alive 30–60 s (ADR-0020 suggestion)
- **Pros:** Warm second request.
- **Cons:** IPC framing, idle process, more code.
- **Why not:** Fast mode is already 0.3–3 s cold; Kestrel's OCR is user-triggered and rare.

### Option B — Fall back inside the same process
- **Why not:** Measured: fast waits behind the stalled accurate request (62 s).

### Option C — Always fast
- **Pros:** Predictable.
- **Cons:** Lower quality and no language correction once the signed `.app` can run accurate.
- **Why not:** The marker retries accurate daily, so signed builds get accurate automatically.

## Consequences
- Good: zero Vision memory in the menu-bar process; bounded latency (≤ ~10 s worst case, ~0.3–3 s normally).
- Bad / tradeoffs: one cold start per request; first OCR after a stall costs ~9–25 s.
- Risks: whether accurate works in the signed, notarized `.app` is still unverified (ADR-0020).

## Revisit when
- Accurate recognition succeeds in the signed `.app` (then drop the marker or shorten the timeout).
- Users run OCR repeatedly in a row (then add keep-alive).

## Sources
- `docs/research/04-screenshot-ocr.md` §4, §7; ADR-0020.
- Measurements: `/usr/bin/time -l kestrel --ocr-worker …` on 2026-12-19.
