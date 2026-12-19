# 0002. One all-in-one menu-bar app instead of separate utilities

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
The user currently runs four separate resident apps: Amphetamine (keep awake), Shottr (screenshots, annotate, OCR), Wispr Flow (hold-fn speech-to-text) and Flycut (clipboard history). Each is its own process with its own status item, runtime, memory baseline and update mechanism. User: "i am done with have multiple apps for my stuffs".

## Decision
Ship one process, one status item ("command deck" popover) hosting feature modules: Clipboard, Capture (screenshot/OCR/annotate), Voice (dictation) and Awake. Each module can be disabled.

## Alternatives considered

### Option A — Keep separate apps
- **What:** Status quo.
- **Pros:** Each app is best-in-class; zero dev effort.
- **Cons:** 4× baseline memory and status items; 4 licences; no unified search or shared history.
- **Why not:** The user explicitly wants to consolidate.

### Option B — Suite of small separate Rust binaries sharing a library
- **What:** One binary per tool, shared crates.
- **Pros:** Crash isolation; each tool unloadable.
- **Cons:** Duplicated GPUI/Metal baseline per process (the dominant memory cost); no single popover; inter-process coordination for paste/clipboard.
- **Why not:** Multiplies the fixed runtime cost that dominates RAM.

## Consequences
- Good: one fixed runtime cost; unified search and mixed history feed (as in `QuipBarMenuPopover`); one permission onboarding.
- Bad / tradeoffs: a crash in one module takes down all; must be disciplined so disabled modules cost ~0.
- Risks: scope creep — mitigated by phases and the module system (ADR-0005).

## Revisit when
- A module needs a privileged helper or heavy dependency (e.g. a large local speech model) that should run out-of-process for stability or memory.

## Sources
- User request (2026-12-19). Reference screenshots of Amphetamine, Shottr and Wispr Flow menus (not redistributed).
