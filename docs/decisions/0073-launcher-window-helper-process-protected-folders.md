# 0073. Launcher window: index built by a helper process, protected folders opt-in, ⌘Space next to Spotlight

- **Status:** Accepted
- **Date:** 2026-12-21
- **Amends:** [0072](0072-launcher-file-index.md) (compaction and the quit-time write)

## Context
ADR-0072 built the launcher's search engine; this wires it into the app as the
`launcher` module with a window (design: `design/stitch/screens/kestrel-spotlight-launcher/`).
Constraints:

- A full crawl of the home folder builds about 70 MB of transient heap (walk entries,
  names, sort buffers) before the index file is written (research 07). Inside the app that
  heap would push phys_footprint far past the 25 MB budget (ADR-0003, ADR-0014), and the
  malloc zones keep much of it after the crawl. The finished file maps at about 3 MB.
- Desktop, Documents, Downloads, iCloud Drive (`~/Library/Mobile Documents`),
  `~/Library/CloudStorage`, Pictures, Movies and Music are TCC-protected: the first read
  shows a macOS permission prompt naming Kestrel. A launcher that crawls the home folder
  would trigger several prompts on first use, unexplained.
- macOS binds ⌘Space to "Show Spotlight search". Carbon `RegisterEventHotKey` either fails
  with `eventHotKeyExistsErr` or registers and never fires while Spotlight's shortcut is
  on; only the user can turn it off (System Settings › Keyboard › Keyboard Shortcuts ›
  Spotlight).
- Events: `~/Library` caches change many times a second; FSEvents can filter up to 8 paths
  in the kernel (`FSEventStreamSetExclusionPaths`).

## Decision
1. **Helper process for every crawl.** `kestrel --launcher-index <index-file> <config-json>`
   (dispatched in `main` before the UI, like `--ocr-worker`, ADR-0020) lowers itself to the
   background band (`setpriority(PRIO_DARWIN_PROCESS, 0, PRIO_DARWIN_BG)`: low CPU
   priority, throttled I/O), holds a lock file, crawls, writes the index atomically, prints
   one JSON line of counts (entries, crawled, unreadable folders, seconds, peak RSS) and
   exits. The app runs it when the file is missing, invalid, built with other rules or roots,
   no longer covered by FSEvents history, on `RescanAll` (or a rescan of a whole root), and
   instead of in-process compaction once the overlay reaches 20 k changes (a fresh crawl
   gives the same file). The app only `Engine::open`s the finished file (no crawl in
   process); while a build runs the engine searches an empty placeholder index, so apps,
   frecent items and Kestrel commands still match and the window says "Indexing…".
   Per-directory events (`list_dir` + overlay) stay in process.
2. **One FSEvents stream**, over the index roots and `/Applications` (`~/Applications` is
   inside home), 5 s latency, flushed when the launcher opens; `~/Library` (or its noisiest
   subfolders when an extra root lives inside it) and the excluded protected folders are
   filtered by the kernel. A change under an app folder reloads the app list. The stream is
   stopped during a helper build and restarted from the new file's event position, which
   replays everything that happened during the crawl. At quit, if the overlay is empty, the
   applied event position is saved in `launcher/position.json` (tied to the file's
   `created` and rules hash) so the next launch replays only what it missed; with a
   non-empty overlay nothing is saved and the replay starts at the file's own position,
   rebuilding the overlay. This replaces ADR-0072's compaction at quit (no crawl-sized heap
   at quit either).
3. **Protected folders are opt-in.** The root is the home folder with ADR-0072's rules, minus
   the eight TCC-protected folders. The settings pane has a "Search <folder>" switch for
   each (stored in `settings.json` under `modules.launcher.protected`); turning one on
   changes the rules hash and starts a helper rebuild, and that crawl is when macOS asks.
   iCloud Drive and cloud storage are inside `~/Library`, which the rules skip, so they are
   added as extra roots and marked "included" so their events are not dropped.
4. **⌘Space vs Spotlight.** The default chord stays `cmd-space` (registered through the
   module's `hotkeys()` like every shortcut). The settings pane reads Spotlight's shortcut
   state (`com.apple.symbolichotkeys` entry 64) and the registration error the shell now
   publishes (`shell::hotkey_error`); when ⌘Space is taken it explains how to free it, opens
   System Settings › Keyboard, and offers "Try Again" (re-registers all shortcuts). The
   chord can be changed in General › Global Shortcuts like any other. The launcher also
   opens from the "Open Launcher" command.
5. **Window.** Created on open and destroyed on close like the popover (ADR-0012): a
   borderless pop-up window, 576 × 560 pt, centred horizontally on the display under the
   mouse pointer, in the upper third (25% of the free height above it), placed from the
   display service at show time (ADR-0008). It closes on Esc, on opening a result, and when
   another window takes focus. Typing searches on a background thread; each keystroke
   cancels the previous query through an `AtomicBool`. App icons are rendered by the OS off
   the main thread into a 32-entry LRU of `RenderImage`s (never GPUI's asset cache); files
   and folders use theme glyphs. "Running" comes from the existing
   `NSWorkspace.runningApplications` bundle-id list, sampled once when the window opens.
   One minute after the window closes (a one-shot timer reset on every open and close, no
   polling) the engine drops its fuzzy masks, `madvise(MADV_DONTNEED)`s the mapped index and
   the icon cache is cleared. The mapping itself stays: the overlay refers to it.
6. The module has no popover card (`Module::has_card`, default true), and the shell gives
   modules three more services: `shell::commands` (what unified search lists),
   `shell::telemetry_view` (the CPU · RAM footer) and `shell::sync_hotkeys`.

No new crates: `image` (for `RenderImage` frames) is already a dependency of
`kestrel-mod-clipboard` and in GPUI's tree; `File::lock` is in std.

## Alternatives considered

### Option A — Crawl in a background thread of the app
- **What:** `Engine::open_or_build` on the background executor, as ADR-0072's tests do.
- **Pros:** Simplest; no process plumbing.
- **Cons:** ~70 MB transient heap in the menu-bar process; macOS malloc keeps a large part
  of it after free; the crawl competes with the UI at normal priority.
- **Why not:** Breaks the idle memory budget, the main reason Kestrel exists (ADR-0002).

### Option B — Compact the overlay in process (ADR-0072 as written)
- **What:** Write base + overlay to a new file from the app at 20 k changes and at quit.
- **Pros:** No crawl, exact.
- **Cons:** Compaction materialises every entry (`Vec<WalkEntry>` of the whole index), the
  same order of heap as a crawl.
- **Why not:** Same memory problem; the helper rebuild gives the same file.

### Option C — Index the whole home folder, protected folders included
- **What:** Crawl everything at first use.
- **Pros:** Finds Desktop and Documents files without a setting.
- **Cons:** Up to eight permission prompts at once, before the user has asked for anything;
  denying them leaves holes silently.
- **Why not:** Prompts should follow a user action that explains them.

### Option D — Default to another chord (⌥⌘Space, ⌃Space)
- **What:** Avoid the Spotlight conflict by default.
- **Pros:** Works out of the box.
- **Cons:** The design and the product goal are a Spotlight replacement on ⌘Space;
  ⌥⌘Space is Finder search, ⌃Space is the input-source switch.
- **Why not:** The requested default is ⌘Space; explaining how to free it is the chosen tradeoff.

### Option E — Take ⌘Space with an event tap
- **What:** A CGEventTap that swallows ⌘Space before Spotlight sees it.
- **Pros:** No System Settings step.
- **Cons:** Needs Input Monitoring / Accessibility permission, runs for every keystroke,
  and fights a system shortcut the user can turn off.
- **Why not:** A permission and a per-keystroke cost for a one-time settings change.

## Consequences
- Good: the app never holds a crawl's heap; first use shows no permission prompt; the
  launcher works (apps, commands) while the first index is built.
- Bad / tradeoffs: a rebuild re-crawls instead of compacting (seconds of background I/O at
  lowest priority every 20 k changes); a quit with a non-empty overlay replays more events
  at the next launch; ⌘Space needs one manual step in System Settings.
- Risks: `com.apple.symbolichotkeys` is undocumented (if its format changes the pane only
  loses the Spotlight hint; the registration error still shows). A helper stuck on an
  unresponsive network volume is stopped after 15 minutes.

## Revisit when
- A helper build takes over 30 s, or rebuilds happen more than a few times a day.
- The overlay grows past 20 k changes within an hour on real use (then compact in the helper
  from a dump of the overlay).
- macOS offers a public API for symbolic hotkeys, or Spotlight's shortcut moves.

## Sources
- [`docs/research/07-launcher-file-index.md`](../research/07-launcher-file-index.md)
- `setpriority(2)` `PRIO_DARWIN_BG`; `FSEventStreamSetExclusionPaths` (CoreServices, ≤ 8 paths)
- Apple: "Protecting user data" (TCC folders), System Settings › Keyboard › Keyboard Shortcuts
