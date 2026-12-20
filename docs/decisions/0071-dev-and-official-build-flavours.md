# 0071. Separate "Kestrel Dev" build flavour that runs next to the installed app

- **Status:** Accepted
- **Date:** 2026-12-21
- **Supersedes:** the single bundle id of ADR-0036 for dev builds (official builds keep it)

## Context
Since ADR-0069 the user runs the official release from /Applications and keeps
developing locally. Both used bundle id `dev.kestrel.Kestrel`, the same data folder,
Keychain items and single-instance lock, so a dev build could not run alongside the
installed app; macOS ties permission grants to one signer per bundle id, so switching
between them reset Accessibility, Screen Recording and the other grants each time. The
user asked for a dev tag on the icon and binary so both can run at once.

## Decision
A compile-time flavour, `kestrel_platform::flavor`. Only `KESTREL_FLAVOR=release`
(exported by `scripts/release.sh`, which the release workflow runs) builds the official
app; every other build (`cargo run`, `scripts/bundle.sh`) is **Kestrel Dev**:

| | Official | Dev |
|---|---|---|
| Bundle | `dist/Kestrel.app`, `dev.kestrel.Kestrel` | `dist/Kestrel Dev.app`, `dev.kestrel.Kestrel.dev` |
| Icon / menu bar | normal | amber mark + DEV badge (`AppIcon-dev.svg`); "dev" next to the menu-bar icon |
| Data, logs, update cache | `…/Kestrel` | `…/Kestrel Dev` |
| Keychain services | `Kestrel Clipboard History`, `dev.kestrel.voice` | `Kestrel Dev Clipboard History`, `dev.kestrel.voice.dev` |
| Single-instance notification | `dev.kestrel.Kestrel.activate` | `dev.kestrel.Kestrel.dev.activate` |
| Auto-update | on | off ("Dev builds don't update themselves") |

`release.sh` fails if the bundle id is not `dev.kestrel.Kestrel`; a release built without
the flag would also fail the updater's designated-requirement check (different
identifier), so a mistake cannot ship an update.

## Alternatives considered

### Option A — Runtime switch (environment variable or Info.plist key)
- **Why not:** A release binary could then be relabelled at run time; a compile-time
  constant also lets the compiler drop dev-only branches.

### Option B — Dev builds default to the official identity, opt in to "dev"
- **Why not:** Easy to forget; the safe default is that only the release pipeline makes
  an official build.

## Consequences
- Good: Dev and official run side by side with their own permissions, settings,
  clipboard history and keys; grants survive switching.
- Bad / tradeoffs: Global shortcuts are first-come: while both run, the second gets
  "already used" for shared chords (change them in the dev build's settings). The
  closed-lid sudoers rule (ADR-0066) is shared; running closed-lid sessions in both at
  once can let one re-enable sleep while the other wants it off.
- Risks: Existing dev data in `…/Kestrel` stays with the official app; a fresh dev
  profile starts empty.

## Revisit when
- More flavours are needed (e.g. beta channel).

## Sources
- User request 2026-12-21; ADR-0036, ADR-0063, ADR-0064, ADR-0069.
