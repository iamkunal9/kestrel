<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.webp">
    <img src="docs/assets/hero-dark.webp" width="100%" alt="Kestrel's launcher finding apps, a file and commands for “cal”, next to its menu-bar panel with Keep Awake, capture and dictation buttons and recent clips">
  </picture>
</p>

<h1 align="center">Kestrel</h1>

<p align="center">
  <b>One menu-bar app instead of five.</b><br>
  Launcher, keep-awake, screenshots, dictation and clipboard history for your Mac.
</p>

<p align="center">
  <a href="https://github.com/iamkunal9/kestrel/releases/latest"><b>Download</b></a>
  &nbsp;·&nbsp; macOS 14+ &nbsp;·&nbsp; Apple silicon &nbsp;·&nbsp; free and open source
</p>

<p align="center">
  <a href="https://github.com/iamkunal9/kestrel/releases/latest"><img src="https://img.shields.io/github/v/release/iamkunal9/kestrel?label=release&color=2563EB" alt="Latest release"></a>
  <a href="https://github.com/iamkunal9/kestrel/actions/workflows/ci.yml"><img src="https://github.com/iamkunal9/kestrel/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

About 12 MB of memory. No CPU while idle. No account, no telemetry, no webview: just native Rust and [GPUI](https://github.com/zed-industries/gpui).

## Five tools, one icon

| Tool | What it does |
|---|---|
| **Launcher**<br><kbd>⌘ Space</kbd> | Finds apps, files, folders and commands as you type. It has its own index of file names (never contents), so it works even with Spotlight indexing off. |
| **Keep awake**<br>from the panel | For 15 minutes, an hour, forever, while an app runs or until a download finishes. The screen dims, or turns off, while you’re away, and an optional mode keeps going with the lid shut. |
| **Screenshots**<br><kbd>⇧ ⌘ 2</kbd> area<br><kbd>⇧ ⌘ 1</kbd> screen<br><kbd>⌃ ⌥ ⌘ O</kbd> text | Annotate, pin, and blur API keys and emails before you share. Copy text or QR codes straight off the screen, read on your Mac. |
| **Dictation**<br>hold <kbd>fn</kbd> | Speak, let go, and the text lands where you were typing. Use Apple's on-device engine, offline Parakeet or Cohere models, or your own OpenAI-compatible key. |
| **Clipboard history**<br><kbd>⇧ ⌘ V</kbd> | Text, links, images and files: searchable, pinnable, encrypted on disk. Password-manager copies are never written to disk. |

<kbd>⌥ Space</kbd> opens the panel; start typing to search all of it. Every shortcut can be changed in Settings.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/clipboard-light.webp">
    <img src="docs/assets/clipboard-dark.webp" width="100%" alt="Clipboard history: a searchable list of recent clips with the app each came from, a preview, and paste, pin and delete actions">
  </picture>
</p>

## Install

1. [Download the latest zip](https://github.com/iamkunal9/kestrel/releases/latest) and move **Kestrel.app** to Applications.
2. Open it. macOS blocks the first launch because the app isn't notarized yet: go to **System Settings › Privacy & Security** and click **Open Anyway**.
3. Done. Kestrel updates itself, and every update is signature-checked before it installs.

To use <kbd>⌘ Space</kbd>, turn off Spotlight's shortcut first. The launcher skips hidden files and build folders, and searches Desktop, Documents and Downloads only once you allow it.

## Privacy

Nothing leaves your Mac unless you choose cloud dictation. The only other traffic is a daily update check, which you can turn off, and speech model downloads you start yourself. Permissions, what is stored where, and how to uninstall: [docs/privacy.md](docs/privacy.md).

## Build from source

```sh
git clone https://github.com/iamkunal9/kestrel && cd kestrel
scripts/dev-cert.sh     # once: local signing identity, keeps permissions across rebuilds
scripts/bundle.sh       # → "dist/Kestrel Dev.app" (runs next to an installed Kestrel)
open "dist/Kestrel Dev.app"
```

Rust 1.100 and the Xcode Command Line Tools. `cargo test --workspace` runs the tests. Contributor notes are in [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md); design decisions in [docs/decisions/](docs/decisions/).

## Licence

MIT. Third-party licences: [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES). Security issues: [SECURITY.md](SECURITY.md).
