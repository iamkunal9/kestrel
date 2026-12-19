# 0039. First-run welcome window and the `onboarded` settings flag

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
Kestrel has no Dock icon (LSUIElement), so a first launch shows nothing but a small menu-bar icon — users may not find it. Modules need TCC permissions (Accessibility, Screen Recording, Microphone) that macOS grants only from System Settings; the General pane already lists them, but nobody opens settings on day one. There is no Stitch design for onboarding; the settings window's design language (pane header, list groups, bordered cards) is the closest reference.

## Decision
On the first launch (new `Settings.onboarded: bool`, default `false`, set to `true` when the window opens) open a 560×640 welcome window (`crates/kestrel-app/src/onboarding.rs`) built from the existing `kestrel-ui` components: a "Kestrel lives in your menu bar" hint with the current ⌥Space binding, every registered module with a one-line description and an enable checkbox, and the permissions the *enabled* modules declare (`Module::permissions()`) with Grant buttons (`permissions::request` + `open_settings`) re-checked on window activation (no polling). It is created on demand and destroyed on close (ADR-0012). `KESTREL_OPEN=onboarding` opens it for QA; `KESTREL_OPEN=…` suppresses the automatic first-run window.

## Alternatives considered

### Option A — Open the settings window on first launch
- **Pros:** No new surface.
- **Cons:** 900×600 window on the first module pane; doesn't explain the menu-bar icon.
- **Why not:** Too much at once.

### Option B — Store the flag in `modules.<id>` free-form JSON
- **Pros:** No schema field.
- **Cons:** The flag belongs to the shell, not a module.
- **Why not:** A typed `#[serde(default)]` field is backward compatible (missing → `false`).

## Consequences
- Good: discoverability; permissions asked in context, only for enabled modules.
- Bad / tradeoffs: existing development settings files show the window once.
- Risks: module descriptions live in `onboarding.rs` keyed by module id (no `Module::description` yet).

## Revisit when
- Stitch gets an onboarding design, or a module needs a multi-step setup (fn key, models).

## Sources
- `docs/PLAN.md` Phase 5; ADR-0012, ADR-0016.
