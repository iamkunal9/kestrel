# Kestrel

An all-in-one macOS menu-bar utility: clipboard history, screenshots with OCR and annotation, hold-fn voice dictation and keep-awake. It is written in Rust with [GPUI](https://github.com/zed-industries/gpui), has no webview, and aims for under 25 MB of memory and ~0% CPU while idle. It replaces four separate resident apps with one small process.

Kestrel is a working name and the app is pre-release.

## Features

- **Clipboard history.** Searchable history of text, links, images and files, with pins, per-app ignore list and tracking-parameter cleanup for URLs. Quick paste panel on ⌘⇧V. History is encrypted on disk and kept for 7 days by default. Password-manager ("concealed") clips stay in RAM for 60 s only, or are never recorded.
- **Screenshots.** Full-screen and area capture, an annotator (arrow, box, redact, crop), pinned floating shots, and text / QR recognition with Apple Vision on this Mac. Detected API keys, access tokens and e-mail addresses can be blurred automatically (best effort; check before sharing).
- **Voice dictation.** Hold fn (Globe) to dictate and release to paste at the cursor, or toggle with a shortcut. Engines: Apple's on-device speech recognition (default), local models that run offline on your Mac (NVIDIA Parakeet for English, Cohere Nano for 14 languages, via the tstt engine), or any OpenAI-compatible cloud transcription API with your own key.
- **Keep awake.** Keep the Mac or the display awake for a set time, indefinitely, while an app runs or while a file downloads, with an optional stop at low battery. Optional closed-lid mode (one-time admin password; ADR-0066) that turns the screen off while the lid is shut (ADR-0067). A running session resumes after a crash, update or restart; quitting Kestrel ends it.
- **Command deck.** A popover from the menu-bar icon with a card per module, a unified search (⌘K) and a recent-activity feed. Right-click the icon for Settings, Launch at Login and Quit.
- **Signed updates.** Checks for a new release about once a day and offers "Install & Relaunch". Every update must carry the project's signature and the same code signature as the installed app, or it is refused (ADR-0064).

## Requirements

- macOS 14 Sonoma or later. The newer Apple speech model (SpeechTranscriber) needs macOS 26; older systems use SFSpeechRecognizer on-device.
- Apple silicon (arm64) only (ADR-0022).
- To build: Rust 1.100 and the Xcode Command Line Tools. Full Xcode is only needed to precompile shaders for release builds (ADR-0009).

## Install

Download `Kestrel-<version>.zip` from [Releases](https://github.com/iamkunal9/kestrel/releases), unzip it and move Kestrel.app to Applications. Builds are self-signed (no Apple Developer ID yet), so the first time macOS blocks it: open System Settings › Privacy & Security and click Open Anyway. After that Kestrel updates itself (Settings › General).

Or build from source:

```sh
git clone <this repository> kestrel && cd kestrel
scripts/dev-cert.sh            # once: self-signed "Kestrel Dev" signing identity (keeps permissions across rebuilds)
scripts/bundle.sh              # release build → dist/Kestrel.app (signed); add --zip / --dmg for archives
open dist/Kestrel.app          # or drag it to /Applications first
```

`bundle.sh` signs with `$KESTREL_SIGN_IDENTITY`, else "Kestrel Dev", else ad-hoc (permission grants then reset on every rebuild). With a Developer ID identity it enables the hardened runtime, and with `KESTREL_NOTARY_PROFILE` (an `xcrun notarytool store-credentials` profile) it notarizes and staples. On machines with Xcode it precompiles shaders automatically. The "Kestrel Dev" certificate is for your own machine only; Gatekeeper does not accept it on other Macs.

## First run

Kestrel has no Dock icon; it lives in the menu bar. The first launch opens a welcome window that lists each module, the permissions the enabled modules need (with a button per permission), and a "Launch Kestrel at login" checkbox (on by default). Launch at login and stable permission grants only work from the app bundle opened with `open` or Finder, not from a terminal: macOS attributes a terminal-launched binary's permissions to the terminal.

Click the menu-bar icon (or press ⌥Space) for the command deck. Settings are under ⌘, or the gear in the popover.

## Permissions

Kestrel asks only for what the enabled modules use. Disable a module in Settings and its permissions are no longer requested.

| Permission | Used by | Why |
|---|---|---|
| Accessibility | Clipboard, Voice | To paste into the frontmost app (a synthesised ⌘V), and as the hold-fn fallback when Input Monitoring is not granted. |
| Input Monitoring | Voice | A listen-only event tap that sees when fn is held. It does not read other keys' content. |
| Microphone | Voice | Records only while you hold fn or the dictation toggle is on. |
| Speech Recognition | Voice (Apple engine, macOS 14–15) | On-device SFSpeechRecognizer. |
| Screen Recording | Screenshots | ScreenCaptureKit captures. |

Files & Folders prompts can appear when screenshots are saved to Desktop or another protected folder.

## Privacy: what is stored where

Kestrel has no account, analytics or telemetry. It only goes on the network for the update check, cloud dictation (if you choose it), local speech model downloads (only when you click Download) and the speech assets macOS itself downloads for Apple's engine. The update check is a plain download of `latest.json` from this project's GitHub Releases about once a day (no identifiers sent beyond what any HTTPS request carries); turn it off in Settings › General.

| Data | Where | Notes |
|---|---|---|
| Settings | `~/Library/Application Support/Kestrel/settings.json` | Plain JSON. |
| Clipboard history | `~/Library/Application Support/Kestrel/clipboard.log` and `clips/` | Encrypted (ChaCha20-Poly1305, ADR-0024). If the key is unavailable, history stays in RAM only and is never written in plaintext. |
| Clipboard encryption key | Login Keychain, service "Kestrel Clipboard History" | Generic password item. |
| Cloud dictation API key | Login Keychain, service `dev.kestrel.voice` | Only if you enter one. |
| Screenshots | The folder chosen in Settings › Screenshots (default `~/Desktop`), or `~/Library/Application Support/Kestrel/Shots/` when saving to a folder is off | The recent-shots list is `shots.json` in the data folder. |
| Voice audio | RAM only | Discarded after transcription. With the cloud engine, the recording is sent to the configured provider (default `https://api.openai.com/v1`) under that provider's terms. Apple's engine runs on this Mac. |
| Local speech models | `~/Library/Application Support/Kestrel/models/` | Only if you downloaded one. |
| Globe key backup | `~/Library/Application Support/Kestrel/globe-key-backup.txt` | Your original fn-key setting, saved before Kestrel changes it. |
| Update downloads | `~/Library/Caches/Kestrel/update/` | Deleted after each install attempt. |
| Logs | `~/Library/Logs/Kestrel/kestrel.log` (rotated) | Diagnostic messages, level `warn` by default (`KESTREL_LOG` raises it). |

## Default shortcuts

All global shortcuts can be changed or disabled in Settings › General › Global Shortcuts.

| Shortcut | Action |
|---|---|
| ⌥Space | Toggle the Kestrel popover |
| ⌘⇧V | Clipboard quick paste |
| ⇧⌘1 | Capture full screen |
| ⇧⌘2 | Capture selected area |
| ⌃⌥⌘O | Recognize text / QR |
| Hold fn | Dictate; release to paste |
| ⌃⌥Space | Start / stop dictation |
| ⌘, / ⌘Q | Settings / Quit (while Kestrel is focused) |

## Uninstall

1. Quit Kestrel (right-click the menu-bar icon › Quit Kestrel). If you turned on Launch at Login, turn it off first.
2. If Kestrel changed the Globe (fn) key to "Do Nothing", restore it with Settings › Voice › "Restore …", or in System Settings › Keyboard › "Press 🌐 key to".
3. If you turned on closed-lid mode, click Settings › Keep Awake › Remove first (or run `sudo rm /etc/sudoers.d/kestrel && sudo pmset -a disablesleep 0`).
4. Delete `Kestrel.app`.
5. Remove its data, logs and Keychain items:

   ```sh
   rm -rf ~/Library/Application\ Support/Kestrel ~/Library/Logs/Kestrel
   security delete-generic-password -s "Kestrel Clipboard History"
   security delete-generic-password -s dev.kestrel.voice     # only if you saved a cloud API key
   ```

6. Reset the privacy permissions:

   ```sh
   for s in Accessibility ListenEvent Microphone SpeechRecognition ScreenCapture; do
     tccutil reset "$s" dev.kestrel.Kestrel
   done
   ```

Screenshots saved to your chosen folder are yours and are not removed.

## Development

- Design spec: [`design/stitch/`](design/stitch/) (tokens in `DESIGN.md`, rendered screens in `renders/`)
- Plan: [`docs/PLAN.md`](docs/PLAN.md)
- Architecture decisions: [`docs/decisions/`](docs/decisions/)
- Research behind the decisions: [`docs/research/`](docs/research/)
- Contributor and agent rules: [`AGENTS.md`](AGENTS.md), [`CONTRIBUTING.md`](CONTRIBUTING.md)

```sh
cargo run                      # menu-bar icon appears; click it for the command deck
KESTREL_OPEN=settings cargo run
KESTREL_LOG=info cargo run     # verbose logs
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
scripts/notices.sh             # regenerate THIRD_PARTY_NOTICES after dependency changes
```

Builds with the Command Line Tools only (runtime shaders); release builds for distribution need Xcode.

## Licence

MIT, see [`LICENSE`](LICENSE). Third-party crates, fonts and icons are listed with their licences in [`THIRD_PARTY_NOTICES`](THIRD_PARTY_NOTICES); the app bundle carries the same files under `Contents/Resources/Licenses/`. To report a security issue, see [`SECURITY.md`](SECURITY.md).
