# 0004. macOS first, OS code behind a platform abstraction for Windows/Linux later

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
User: "The future plan is also to make it support Windows and other operating systems also", and "each binary will run on different macOS, having different notches". Today only macOS screens exist. Every feature (clipboard, hotkeys, capture, OCR, mic, power assertions, status item) is OS-specific.

## Decision
Feature modules depend only on platform-neutral traits (e.g. `Clipboard`, `HotkeyService`, `ScreenCapture`, `Ocr`, `PowerAssertion`, `AudioInput`, `StatusItem`, `DisplayInfo`). macOS implementations live in one platform crate/module behind `#[cfg(target_os = "macos")]`; Windows/Linux implementations slot in later without touching module code. Display geometry (notch, safe-area, menu-bar height, scale) is queried at runtime per screen, never hard-coded.

## Alternatives considered

### Option A — macOS-only code everywhere
- **What:** Call AppKit directly from feature code.
- **Pros:** Least code now.
- **Cons:** A Windows port becomes a rewrite.
- **Why not:** Contradicts the stated roadmap.

### Option B — Build all platforms now
- **What:** Implement Windows/Linux in parallel.
- **Pros:** Portability proven early.
- **Cons:** Triples scope; no designs or test machines for other OSes yet.
- **Why not:** User said macOS screens first; other OSes are future.

## Consequences
- Good: ports are additive; traits allow fakes for unit tests.
- Bad / tradeoffs: a thin indirection layer; trait design must avoid leaking AppKit concepts.
- Risks: traits designed only from macOS experience may need revision for Windows — acceptable; revise via new ADR.

## Revisit when
- Windows work starts (re-review trait shapes against Win32/WinRT APIs).

## Sources
- User request (2026-12-19).
