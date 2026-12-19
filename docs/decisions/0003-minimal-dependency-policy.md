# 0003. Minimal-dependency policy: system frameworks and small hand-rolled code first

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
User: "Think of using the latest library with active maintainers, or try to do the things which can be done more easily in fewer lines of code over here without using libs. The fewer libs, the smaller the size of our binary would be." Targets: small binary, low RAM, ~0% idle CPU. macOS already ships the heavy machinery we need (ImageIO, Vision, ScreenCaptureKit, IOKit, AVFoundation, Speech) at zero binary cost.

## Decision
Before adding a crate, prefer in order: (1) a crate already in GPUI's dependency tree, (2) an OS framework via `objc2`/raw FFI, (3) hand-rolled code when it is roughly ≤150 LOC and well-understood, (4) an actively maintained crate (release or commit within ~6 months), with `default-features = false` and only needed features. Each new dependency needs an ADR (per `AGENTS.md`) stating its size impact.

## Alternatives considered

### Option A — Use the best crate for every job
- **What:** e.g. `image`, `reqwest`+`tokio`, `rusqlite`, `sysinfo`, `regex`, `enigo`.
- **Pros:** Less code to write; portable.
- **Cons:** Each adds hundreds of KB–MB and transitive deps (tokio runtime, bundled SQLite ~1 MB, image codecs); duplicate functionality the OS provides.
- **Why not:** Conflicts with the user's size/resource goals.

### Option B — Zero third-party crates
- **What:** Write everything including FFI bindings by hand.
- **Pros:** Smallest possible.
- **Cons:** Hand-writing Objective-C bindings is error-prone; GPUI itself already pulls in many crates.
- **Why not:** Diminishing returns; `objc2` bindings are generated, safe-ish and feature-gated so they cost only what we use.

## Consequences
- Good: binary and RSS stay small; fewer supply-chain risks.
- Bad / tradeoffs: more platform-specific code to port when adding Windows/Linux (contained by ADR-0004).
- Risks: hand-rolled code bugs — require unit tests for every hand-rolled component.

## Revisit when
- A hand-rolled component exceeds ~400 LOC or accumulates repeated bugs → reconsider a crate.
- Release binary exceeds 25 MB stripped.

## Sources
- User request (2026-12-19).
