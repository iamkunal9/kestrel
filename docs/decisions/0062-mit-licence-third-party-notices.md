# 0062. MIT licence for Kestrel; generated third-party notices shipped in the app

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
The repo is about to go public. It had no `LICENSE` file and `[workspace.package] license = "UNLICENSED"`, so it was "all rights reserved": nobody could legally use, fork or contribute to it (pre-release reviews A R2, B P2, C and D, `docs/reviews/2026-12-20-prerelease-{a,b,c,d}.md`). The app also redistributes third-party code without its notices: `cargo metadata` for aarch64-apple-darwin with all features lists 341 crates compiled into the binary plus 40 build tools. Their licences are permissive (MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, Unlicense) plus MPL-2.0 for `option-ext` (unmodified, through `dirs` → font-kit → GPUI). Three bundled fonts are under the SIL OFL 1.1, which requires the licence text to travel with the fonts. No dependency is GPL or AGPL.

The owner chose MIT on 2026-12-20.

## Decision
- Kestrel is licensed under **MIT**: root `LICENSE`, "Copyright (c) 2026 Kunal", and `license = "MIT"` in `[workspace.package]` (inherited by every crate).
- `scripts/notices.sh` generates `THIRD_PARTY_NOTICES` from `cargo metadata` (no new tools; it uses the Command Line Tools' python3). Per crate: licence expression, the licence used where there is a choice (MIT, else Apache-2.0), repository and the crate's own copyright lines. Then the vendored whisper.cpp note, the font and icon notes from `crates/kestrel-ui/assets/NOTICE.md` and the three OFL texts, then each licence text once from `scripts/licenses/`.
- `scripts/bundle.sh` copies `LICENSE`, `THIRD_PARTY_NOTICES` and the OFL texts to `Kestrel.app/Contents/Resources/Licenses/`.

## Alternatives considered

### Option A — Apache-2.0
- **What:** Apache License 2.0 alone, like GPUI.
- **Pros:** Explicit patent grant and patent-retaliation clause; matches GPUI.
- **Cons:** Longer; requires a NOTICE file and stating changes in modified files; not compatible with GPL-2.0-only code.
- **Why not:** The owner chose MIT. A small app has little patent exposure, and the extra conditions add friction for contributors and redistributors.

### Option B — Dual MIT OR Apache-2.0
- **What:** The Rust-ecosystem convention, letting each user pick.
- **Pros:** Patent grant for those who want it, MIT simplicity for the rest; familiar to Rust developers.
- **Cons:** Two licence files, and contributions must be accepted under both.
- **Why not:** The owner chose MIT. Kestrel is an application, not a library other crates depend on, so the main reason for the dual licence (compatibility of the whole crate ecosystem) does not apply.

### Option C — GPL-3.0
- **What:** Strong copyleft.
- **Pros:** Forks and redistributed builds must stay open source.
- **Cons:** Blocks use in closed products and is incompatible with the Mac App Store's terms; discourages some contributors.
- **Why not:** The owner chose MIT. The goal is a widely usable utility, not enforced openness of derivatives.

### Option D — Notices by hand, or with `cargo-about` / `cargo-deny`
- **What:** Maintain the notices file manually, or install a licence tool.
- **Pros:** `cargo-about` emits each crate's own licence file verbatim.
- **Cons:** A manual file drifts with every `Cargo.lock` change; a new tool is a new dependency (ADR-0003). Embedding every crate's own licence files would add several MB of mostly identical Apache text.
- **Why not:** `cargo metadata` plus one licence text per type and the per-crate copyright lines meets the attribution requirement with no new tools, in about 125 KB.

## Consequences
- Good: the repo can be used, forked and contributed to; the app carries the notices its dependencies and fonts require.
- Bad / tradeoffs: no explicit patent grant from Kestrel's contributors. E-mail addresses are dropped from copyright lines, and licence files with non-standard wording are summarised by their copyright line, not copied verbatim; the repository link points to the original.
- Risks: a new dependency with a licence type that has no text in `scripts/licenses/` makes `notices.sh` fail, which is intended; add the text and re-run.

## Revisit when
- A dependency under a copyleft licence other than unmodified MPL-2.0 enters the tree.
- Contributors or a distributor ask for a patent grant (then consider a new ADR moving to MIT OR Apache-2.0).
- Kestrel ships in a store or channel whose terms require a different licence.

## Sources
- Owner's decision, 2026-12-20.
- `docs/reviews/2026-12-20-prerelease-a.md` R2, `docs/reviews/2026-12-20-prerelease-b.md` P2 (with its `cargo metadata` licence survey), and the licence findings in `docs/reviews/2026-12-20-prerelease-c.md` and `docs/reviews/2026-12-20-prerelease-d.md`.
- Mozilla Public License 2.0, section 3.2 (MPL-covered source must be obtainable: the notices link each MPL crate's crates.io source).
- `cargo metadata --format-version 1 --all-features --filter-platform aarch64-apple-darwin`, 2026-12-20.
- SIL Open Font License 1.1, section 2 (licence must accompany the fonts).
