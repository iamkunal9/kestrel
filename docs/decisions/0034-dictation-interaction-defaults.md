# 0034. Dictation interaction defaults: tap threshold, toggle shortcut, no pre-roll, RAM-only history

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
Phase 4 needs concrete behaviour around the fn tap (ADR-0016) and the engines (ADR-0021, ADR-0032):
- **Mic start.** The mic takes about 0.17–0.41 s to deliver its first buffer (research 05 §2).
- **Short taps.** A short fn tap usually means the Globe key's own action.
- **Keyboards without fn.** External keyboards often have no fn key.
- **Privacy promise.** The design promises a "RAM-only buffer".
- **Idle budget.** Idle memory must stay ≤ 25 MB and nothing may run while idle.

## Decision
- **Tap threshold.** fn presses shorter than **250 ms** are discarded silently.
- **Cancel.** Esc while fn is held, or the HUD's Esc keycap, cancels. A chord (fn used as a modifier) aborts silently.
- **Toggle shortcut.** A global toggle hotkey `voice.toggle` defaults to **⌃⌥Space** and can be rebound in General. The popover's "Dictate" action and the "Start dictation" command do the same.
- **Mic lifetime.** The cpal stream opens on key-down and is dropped on key-up. There is **no pre-roll**: keeping the mic open would keep the orange indicator on and cost CPU while idle. The HUD appears at once with dim bars, which turn live when the first buffer arrives, so users learn when to start speaking.
- **Audio processing.** Audio is downmixed and resampled to 16 kHz in the audio callback (windowed-sinc FIR plus linear interpolation, hand-rolled). Silence is trimmed by an energy gate: a noise floor at the 10th percentile, +9 dB clamped to −55…−38 dBFS, 200 ms padding, and a 250 ms minimum of speech. Clips are capped at 5 minutes. The buffer lives in RAM and is dropped right after transcription.
- **Insertion.** Text is pasted through `shell::paste_text`. **Restore clipboard is off by default**, so the dictation stays on the clipboard. Without Accessibility, the text is copied and a notice explains it.
- **History.** The last **50** transcripts are kept **in memory only** and appear as Voice items in the feed; choosing one pastes it again.
- **Errors.** Errors and "No speech detected" appear as a 1.8 s pill under the menu bar.

## Alternatives considered

### Option A — Pre-roll by keeping the mic open
- **Pros:** No lost first syllable.
- **Cons:** The mic indicator stays on permanently and CPU is used while idle; it contradicts the privacy promise.
- **Why not:** Fails the idle budget and privacy goals.

### Option B — Persist dictation history
- **Pros:** History survives restarts.
- **Cons:** Transcripts can contain sensitive speech; the design says RAM-only.
- **Why not:** The clipboard module owns persistence decisions (ADR-0018). Voice stays RAM-only.

### Option C — Restore the clipboard by default
- **Pros:** The clipboard is unchanged after dictating.
- **Cons:** Racy with lazy readers (ADR-0016); users often paste the dictation again elsewhere.
- **Why not:** Keep is the safer default. It is one checkbox away.

### Option D — Right ⌥ as the fallback hold key
- **Pros:** Hold-to-talk on any keyboard.
- **Cons:** It needs a second flagsChanged tap mode in shared platform code, and it conflicts with typing accented characters.
- **Why not:** The Carbon toggle hotkey reuses existing infrastructure. Revisit if users ask.

## Consequences
- Good: zero idle cost; nothing written to disk; works without fn.
- Bad / tradeoffs:
  - The first ~0.2–0.4 s after key-down is not captured.
  - In toggle mode, Esc cannot cancel (the fn tap reports Esc only while fn is held); users click the HUD's Esc or press the toggle again.
- Risks: the energy gate may misfire in noisy rooms (upgrade path: `earshot`, ADR-0021).

## Revisit when
- Users report clipped first words → consider AVAudioEngine prepared-but-stopped warm-up.
- Users ask for hold-to-talk on external keyboards → add a configurable hold modifier.

## Sources
- ADR-0016, ADR-0021, ADR-0032; `docs/research/05-voice.md` §2, §3, §5.
