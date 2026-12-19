# Security policy

## Reporting a vulnerability

Please report security issues privately, not in public issues or pull requests.

Use GitHub's private vulnerability reporting: open the repository's **Security** tab and click **Report a vulnerability**. Include:

- what is affected (component, file or setting) and the Kestrel version or commit;
- steps to reproduce, or a proof of concept;
- the impact you expect (for example: clipboard history readable by another user, audio sent to the wrong provider, a permission used beyond its purpose).

You should get an acknowledgement within 7 days. Please allow up to 90 days for a fix before disclosing publicly; we will agree on a date with you and credit you in the release notes unless you prefer otherwise.

## Scope

In scope: the Kestrel app and the scripts in this repository (`scripts/`), including how they handle clipboard history, its encryption key, screenshots, dictation audio, API keys and macOS permissions. See the privacy section of [README.md](README.md) for what is stored where.

Out of scope: vulnerabilities in macOS itself, in third-party services you configure (such as a cloud transcription provider), and builds signed with someone else's identity.

## Supported versions

Kestrel is pre-release. Only the latest commit on the default branch receives fixes.
