# Permissions, privacy and uninstall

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
