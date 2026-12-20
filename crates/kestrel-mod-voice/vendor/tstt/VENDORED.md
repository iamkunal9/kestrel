# Vendored: tstt

- Upstream: https://github.com/spelabs-ai/tstt
- Commit: e4b3532156410f89113f1e747192b065ac9b84c3 (2026-12-11); models from release v0.3.0
- License: MIT (`LICENSE`); see ADR-0068.
- Copied unchanged: `src/` library files only (no CLI, server, WAV reader, WASM or tools).
- Built by `../../build.rs` with the `cc` crate, mirroring upstream's Makefile `libtstt.a`
  rule: one object per kernel instruction set, picked at runtime by `dispatch.c`.

To update: copy the same files from a newer upstream commit, update the commit above, run
`cargo test -p kestrel-mod-voice` and the ignored `local_engine_transcribes` test, and
re-check model hashes in `src/models.rs` if the model format changed.
