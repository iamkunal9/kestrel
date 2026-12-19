# 0063. dev-cert.sh grants codesign access to its own key only; no partition-list changes

- **Status:** Accepted
- **Date:** 2026-12-20

## Context
`scripts/dev-cert.sh` (ADR-0036) creates the self-signed "Kestrel Dev" identity in the login keychain. To avoid a keychain dialog on first signing it then ran `security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k <password> <keychain>`, with the password from `KESTREL_KEYCHAIN_PASSWORD` or a prompt, and printed the same command for users to run by hand. It also imported the key with `-T /usr/bin/security`.

Pre-release review D (finding 2, `docs/reviews/2026-12-20-prerelease-d.md`) found that `-s` matches every private key that can sign, with no label filter, so the command rewrote the partition lists of unrelated signing keys in the user's login keychain. The password also ended up in process arguments (visible to `ps`) or, on the manual path, in shell history. The README sends every builder to this script.

Tested on 2026-12-20 with a throwaway keychain (macOS 27): a key imported with `-x -T /usr/bin/codesign` signs with `codesign --sign "Kestrel Dev"` without any prompt and without a partition-list change. The private key's keychain label is "Imported Private Key", not the certificate name, so `-l "Kestrel Dev"` cannot narrow `set-key-partition-list` to this key.

## Decision
`dev-cert.sh` imports the key non-extractable (`-x`) with only `/usr/bin/codesign` in its access list, and no longer runs `set-key-partition-list`, prompts for or accepts the keychain password. If macOS still asks on the first `scripts/bundle.sh` run, the user enters the password in the system dialog and clicks "Always Allow", which changes only this key's access. The script header explains this.

## Alternatives considered

### Option A — Keep `set-key-partition-list`, narrowed to this key
- **What:** Filter by label (`-l`) or application label (`-a`, the public-key hash).
- **Pros:** Keeps the no-dialog path.
- **Cons:** The label is the generic "Imported Private Key", shared with every other `security import`; the application label is a binary hash that the `-a` string filter is not documented to accept. The password still has to be passed (`-k` is deprecated but the only non-interactive way).
- **Why not:** No reliable narrow filter, and the dialog it avoids rarely appears with `-T /usr/bin/codesign`.

### Option B — Dedicated signing keychain
- **What:** Create `kestrel-dev.keychain-db` with its own password, put the identity there and let `bundle.sh` unlock it.
- **Pros:** Partition-list changes cannot touch other keys; suits CI.
- **Cons:** Another password to store and pass to `security unlock-keychain`; the keychain must be in the search list; more moving parts for a local dev tool.
- **Why not:** Too much machinery to avoid one optional dialog. Still possible later through `KESTREL_KEYCHAIN`, which both scripts already honour.

### Option C — Allow any application (`security import -A`)
- **What:** No access control on the key.
- **Pros:** Never prompts.
- **Cons:** Any process of the user can sign as "Kestrel Dev", and so can inherit the TCC grants made to that identity.
- **Why not:** Broader than the problem it solves.

## Consequences
- Good: running the documented setup no longer changes other keys in the user's keychain, and the keychain password is never in arguments, environment or history. The key cannot be exported.
- Bad / tradeoffs: on some systems the first signing shows one keychain dialog. Fully non-interactive signing (CI) needs a dedicated keychain set up outside this script.
- Risks: a future macOS may start enforcing partition lists for keys imported by `security`; the dialog then appears on first use and "Always Allow" remains the fix.

## Revisit when
- CI needs to sign with a non-Developer ID identity (then do Option B in a CI-only script).
- macOS prompts on every signing despite "Always Allow".

## Sources
- `docs/reviews/2026-12-20-prerelease-d.md`, finding 2.
- `security help set-key-partition-list` and `security help import` on macOS 27, 2026-12-20.
- Throwaway-keychain test of `dev-cert.sh` and `codesign`, 2026-12-20.
