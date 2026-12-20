# 0074. Launcher: hidden files off by default, settle before re-indexing, in-launcher folder hint

- **Status:** Accepted
- **Date:** 2026-12-21

## Context
After first use of the launcher (ADR-0072, ADR-0073) the user reported that Desktop files
were missing and asked whether hidden files such as `.env` and folders such as
`node_modules` are indexed. Findings:

- Desktop, Documents and Downloads were opt-in in Settings only, so the launcher looked
  broken for the folders people search most.
- Hidden *folders* were already skipped, but hidden *files* (`.gitignore`, `.env`,
  `.DS_Store` in nearly every folder) were indexed by name and only ranked lower. Their
  contents were never read.
- Every settings switch restarted indexing at once, so turning on three folders started
  three rebuilds.

## Decision
- **Hidden files** (names starting with `.`) are not indexed by default; a switch,
  "Include hidden files", turns them on. `.DS_Store`, `.localized`, `Icon\r` and
  `.com.apple.timemachine.donotpresent` are never indexed. Rules version 2 (existing
  indexes rebuild once). Only names are ever indexed, never contents.
- **Settle:** a settings change re-indexes 2.5 s after the last change, and only if
  the effective configuration still differs.
- **Folder hint:** while none of Desktop, Documents and Downloads is searched, the
  launcher shows "Desktop, Documents and Downloads aren't searched yet" with **Search
  them** (turns the three on; macOS prompts then, at the user's request) and **Not now**
  (hides the hint for good). Defaults stay off so the launcher never triggers a prompt
  by itself (ADR-0073).

## Alternatives considered

### Option A — Keep hidden files, ranked lower
- **Why not:** They still fill results for short queries, reveal names such as
  `.env.production` on screen, and Spotlight, Finder and Raycast hide them by default.

### Option B — Turn Desktop, Documents and Downloads on by default
- **Why not:** Three permission prompts at launch, before the user has asked for
  anything.

## Consequences
- Good: Cleaner results; one rebuild per batch of changes; the common folders are one
  click away from the launcher itself.
- Bad / tradeoffs: Dotfile users must turn the switch on.

## Revisit when
- Users ask for per-pattern include lists (e.g. only `.zshrc`).

## Sources
- User feedback 2026-12-21; ADR-0072, ADR-0073.
