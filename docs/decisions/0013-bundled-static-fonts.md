# 0013. Bundle four static OFL fonts; Menlo as mono fallback

- **Status:** Superseded by 0076
- **Date:** 2026-12-19

## Context
The Stitch design system (ADR-0006) uses DM Sans, Geist and DM Mono. GPUI loads fonts with `cx.text_system().add_fonts(...)` from bytes, and cannot load woff2 (Geist woff2 is 45 KB but unusable). In GPUI 0.3.0 the macOS text system draws variable fonts only at their named instances; the fix (gpui#419, PR #477, 2026-12-15) is unreleased.

Measured (report 01): embedding DM Sans Medium + SemiBold, Geist Regular and DM Mono Medium (333 KB raw) with `include_bytes!` grew the binary by +330 KB; physical footprint did not change (28.2 MB with and without) because font pages are file-backed. All three families rendered. The family name "SF Mono" did not resolve (it is not a public system font) and fell back to the proportional system font.

File sizes: DM Sans Medium 78,124 B, SemiBold 78,404 B; Geist Regular 126,048 B; DM Mono Medium 50,360 B; DM Sans variable 240,164 B; Geist variable 169,056 B. All OFL 1.1, which allows embedding.

## Decision
Embed four static TTFs — DM Sans Medium, DM Sans SemiBold, Geist Regular, DM Mono Medium (~333 KB, +330 KB binary) — and register them in `kestrel_ui::init`; offer a "Use system font" setting that uses the system UI font and `Menlo` for mono. Ship each family's `OFL.txt` in `Kestrel.app/Contents/Resources/` or the About panel.

## Alternatives considered

### Option A — Variable fonts
- **What:** One DM Sans variable (240 KB) and Geist variable (169 KB).
- **Pros:** Every weight from one file.
- **Cons:** GPUI 0.3.0 renders variable fonts only at named instances; fix unreleased.
- **Why not:** Doesn't work correctly today; even after the fix, one variable DM Sans (240 KB) vs three statics (235 KB) is not worth it.

### Option B — System fonts only (no bundling)
- **What:** `.SystemUIFont` + a system mono.
- **Pros:** 0 KB.
- **Cons:** Doesn't match the design; "SF Mono" doesn't resolve as a public font.
- **Why not:** Kept only as the user-selectable fallback, with `Menlo` as mono.

### Option C — Subset fonts at build time (`pyftsubset`, Latin + punctuation + arrows)
- **What:** Strip unused glyphs.
- **Pros:** About 120 KB total (estimate, not measured; fontTools not installed).
- **Cons:** Adds a build-time Python tool; risk of missing glyphs.
- **Why not:** Deferred until the binary-size budget gets tight.

## Consequences
- Good: designs render as specified; no RAM cost measured.
- Bad / tradeoffs: +330 KB binary.
- Risks: font registration on the cold-start path — measure; if `add_fonts` costs > 5 ms, defer it to the first popover open. `⌘⇧` glyphs fall back to the system font (acceptable).

## Revisit when
- GPUI releases PR #477 (variable-font rendering).
- The binary-size budget gets tight (then subset).
- Font registration adds > 5 ms to startup.

## Sources
- `docs/research/01-ui-shell.md` §6.
- `docs/research/06-architecture-build.md` §4 ("Where the memory goes", fonts).
- https://github.com/zed-industries/gpui/issues/419 ; https://github.com/zed-industries/gpui/pull/477
- Font sources named in report 01: `googlefonts/dm-fonts`, `google/fonts ofl/dmsans`, `vercel/geist-font` v1.10.0, `google/fonts ofl/dmmono`.
