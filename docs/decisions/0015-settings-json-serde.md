# 0015. Settings stored as versioned `settings.json` via serde/serde_json

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
Every module owns a settings pane (ADR-0005) and needs persisted settings (clipboard limits, hotkeys, voice engine, capture folder, keep-awake triggers). `serde` (with `derive`) and `serde_json` 1.0.157 are already compiled into GPUI 0.3.0, so their marginal cost is ≈0. Measured alternatives (report 03, stripped delta over a serde+serde_json baseline of 352,304 B): `toml` 1.2.3 +161 KB, 6 crates. The settings must survive schema changes across releases and must not crash the app if corrupted. Windows/Linux are future targets (ADR-0004).

## Decision
Store all settings in `~/Library/Application Support/Kestrel/settings.json` (directory from `NSFileManager URLsForDirectory:NSApplicationSupportDirectory`, no `dirs` crate), serialized with serde derive + `serde_json`, with a top-level `version` field (starting at 1) and per-module sub-structs. Read with `#[serde(default)]` everywhere (unknown keys ignored); write pretty JSON atomically (temp + rename) debounced 500 ms; migrate via a chain of `fn(&mut Value)` steps keeping `settings.json.bak`; on parse failure rename to `settings.corrupt-<ts>.json`, start from defaults and show a toast.

## Alternatives considered

### Option A — TOML (`toml`)
- **What:** Human-friendly config file.
- **Pros:** Comments, familiar to developers.
- **Cons:** +161 KB; comments are lost on round-trip unless using `toml_edit`, which is bigger.
- **Why not:** Size cost with no benefit for a GUI-edited file.

### Option B — `NSUserDefaults` / plist
- **What:** Native macOS preferences.
- **Pros:** Zero deps, native.
- **Cons:** Not portable to Windows/Linux; awkward for nested structs.
- **Why not:** Conflicts with ADR-0004.

### Option C — Hand-rolled key=value
- **What:** Custom flat format.
- **Pros:** No serde in our code.
- **Cons:** More code and parsing bugs.
- **Why not:** Saves nothing because serde is already linked.

## Consequences
- Good: 0 new crates; nested per-module settings; forward-compatible reads.
- Bad / tradeoffs: JSON has no comments.
- Risks: migration bugs — keep the `.bak` and test each migration step in `kestrel-core`.

## Revisit when
- GPUI drops `serde_json` from its tree (re-evaluate cost).
- Windows/Linux backends need a different settings directory resolution.

## Sources
- `docs/research/03-clipboard-storage.md` §6 (and summary table).
- `docs/research/06-architecture-build.md` §1 (`kestrel-core` owns the settings schema).
