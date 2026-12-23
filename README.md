<p align="center">
  <img src="docs/assets/hero.svg" alt="Kestrel: launcher, keep awake, screenshots and OCR, hold-fn dictation and clipboard history in one menu-bar app" width="100%">
</p>

<p align="center">
  <a href="https://github.com/iamkunal9/kestrel/releases/latest"><img src="https://img.shields.io/github/v/release/iamkunal9/kestrel?label=release&color=2563EB" alt="Latest release"></a>
  <a href="https://github.com/iamkunal9/kestrel/actions/workflows/ci.yml"><img src="https://github.com/iamkunal9/kestrel/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/macOS-14%2B%20·%20Apple%20silicon-111" alt="macOS 14+, Apple silicon">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-111" alt="MIT licence"></a>
</p>

**Kestrel** is one small native menu-bar app that does the job of five: a launcher, keep-awake, screenshots, dictation and clipboard history. Rust + [GPUI](https://github.com/zed-industries/gpui), no webview, about 12 MB of memory and no CPU while idle.

## What it does

- **Keep awake** — for 15 min, an hour, forever, while an app runs or a download finishes. The screen can still turn off when idle to save power, and optional closed-lid mode keeps working with the lid shut.
- **Screenshots** — area or full screen, annotate, pin, copy text or QR codes (Apple Vision, on-device). Can blur API keys and emails before you share.
- **Dictation** — hold <kbd>fn</kbd>, speak, let go: the text is pasted where you type. Apple's on-device engine, offline Parakeet / Cohere models, or your own OpenAI-compatible key.
- **Clipboard history** — text, links, images and files, searchable, pinnable, encrypted on disk. Password-manager copies are never written to disk.
- **Launcher** — <kbd>⌘ Space</kbd> finds apps, files, folders and Kestrel commands as you type, from its own index of file names (never contents; works with Spotlight indexing off). Skips `node_modules`, `.git`, build folders and hidden files. Desktop, Documents and Downloads are searched once you allow it.

Everything sits behind one small panel (<kbd>⌥ Space</kbd>): start typing to search all of it. Panels use Liquid Glass on macOS 26 and later, and turn solid with Reduce Transparency.

## Install

1. Download `Kestrel-<version>.zip` from [Releases](https://github.com/iamkunal9/kestrel/releases/latest) and move **Kestrel.app** to Applications.
2. First launch: macOS blocks it because it isn't notarized yet. Open **System Settings › Privacy & Security** and click **Open Anyway**.
3. That's it. Kestrel updates itself, and every update is signature-checked before it installs.

Needs macOS 14 or later on Apple silicon.

## Shortcuts

| | |
|---|---|
| <kbd>⌥ Space</kbd> | Open Kestrel |
| <kbd>⌘ Space</kbd> | Launcher (turn off Spotlight's shortcut first) |
| <kbd>⌘ ⇧ V</kbd> | Clipboard quick paste |
| <kbd>⇧ ⌘ 2</kbd> / <kbd>⇧ ⌘ 1</kbd> | Capture area / full screen |
| <kbd>⌃ ⌥ ⌘ O</kbd> | Copy text or QR from the screen |
| Hold <kbd>fn</kbd> | Dictate, release to paste |

All of them can be changed in Settings.

## Privacy

No account, no analytics, no telemetry. Nothing leaves your Mac unless you choose cloud dictation; the only other traffic is a daily update check and model downloads you start yourself. Details on permissions, what is stored where, and how to uninstall: [docs/privacy.md](docs/privacy.md).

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
