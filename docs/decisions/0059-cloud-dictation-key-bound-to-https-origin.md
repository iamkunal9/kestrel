# 0059. Cloud dictation: HTTPS-only base URL, API key bound to its origin, ephemeral session

- **Status:** Proposed
- **Date:** 2026-12-20
- **Amends:** 0032 (cloud provider)

## Context
ADR-0032 lets the user point cloud dictation at any OpenAI-compatible base URL. Pre-release reviews (pre-release reviews A–D) found these problems:

- The Keychain holds one API key (`dev.kestrel.voice` / `cloud-api-key`), and it was sent as `Authorization: Bearer` to whatever base URL was set. No scheme check was done, so `http://remote-host` sent the key and the audio in cleartext. A user who pastes a different URL (a "free Whisper proxy" from a guide, or a typo) silently hands their key to that host.
- Retry reused the failed attempt's snapshot of the engine config and read the key fresh. Say provider A fails, then the user switches to B and saves B's key. Retry sent B's key and the audio to A. Switching to an offline engine still left the cloud retry in place.
- Cloud requests used `NSURLSession.sharedSession`, which has an on-disk cache, cookies and credential storage.
- Multipart field values (`model`, `language`) were not sanitized, so CR/LF or `"` could inject parts.
- Provider error bodies (up to 200 characters, or an unbounded JSON message) and the raw URL reached the HUD and the warning log.
- `KESTREL_NO_KEYCHAIN` isolated the clipboard key but not the voice secret calls.

## Decision
1. **Base URL:** `https://` only, or `http://` to a loopback host (`localhost`, `127.0.0.0/8`, `[::1]`). No user info, query or fragment. Settings refuses anything else and keeps the old value. The engine checks again at `begin`, because `settings.json` can be edited by hand.
2. **The key is bound to an origin.** The Keychain value is `kestrel-cloud-key-v1\n<origin>\n<key>`. The origin is the lowercase `scheme://host[:port]` with the default port dropped. A key is used only when its origin equals the current base URL's origin. A key bound to another origin, or an unbound key from an older build, must be entered again. The pane shows "Saved for another URL" with Remove. Keys with whitespace or control characters are refused.
3. **Retry uses the current settings.** It snapshots the engine config again, so the endpoint and key always match what is configured now. Origin binding then stops an old key from reaching a new host.
4. **Ephemeral session per request** for `http_send`, invalidated after the request.
5. **Smaller fixes:** CR, LF, other control characters and `"` are stripped from multipart field values. Provider error text is single-line and capped at 160 characters. HTTP errors no longer echo the URL. `KESTREL_NO_KEYCHAIN` makes voice `secret_get` return nothing and makes set and delete fail.

## Alternatives considered

### Option A — One Keychain item per origin (account = origin)
- **What:** Store each provider's key separately, so switching back does not need re-entry.
- **Pros:** Convenient for users who switch between providers.
- **Cons:** Keys pile up with no UI to list or remove them. Uninstall has to find every item.
- **Why not:** One slot with an origin check is simpler and enough before release.

### Option B — Store the bound origin in `settings.json`
- **Why not:** Anyone who can edit `settings.json` could change both the URL and the binding. The binding belongs next to the secret.

### Option C — Allow `http://` to LAN hosts with a warning
- **Why not:** The key would cross the network in cleartext. A LAN server can use HTTPS or an SSH tunnel to loopback.

### Option D — Migrate an unbound key to the current base URL's origin
- **Why not:** If that URL is already the wrong one, migrating ratifies the leak. Builds before release have few users, so re-entering a key once costs little.

## Consequences
- Good: The key goes only to the HTTPS (or local) origin it was saved for. Retry cannot send audio or a key to a provider the user has left. Cloud requests leave no cache or cookies behind. A provider's echo is cut down before it reaches the log.
- Bad / tradeoffs: Users with a key saved by an earlier build must paste it again once. Switching provider means pasting that provider's key again. Plain-HTTP local servers still need `NSAllowsLocalNetworking` in the bundle's Info.plist (Reviewer A M11), which belongs to `scripts/bundle.sh`, outside this change.
- Risks: The origin parser is hand-written (no `url` crate, ADR-0003). It is strict and refuses rather than guesses, and unit tests cover the cases above.

## Revisit when
- Users ask to keep keys for several providers: Option A, with a list in the pane.
- A provider needs a query parameter in the base URL.

## Sources
- pre-release review C C5; pre-release review B P6; pre-release review D #4, #12, #24; pre-release review A M11.
