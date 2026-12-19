# 03 — Clipboard engine, persistence, search, settings storage

Research date: 2026-12-19. Host: macOS 27.0.1 (build 26A434), Apple Silicon, rustc/cargo 1.100.0.
Scope: clipboard history engine, persistence, fuzzy search, app-wide settings, URL cleaning, content classification.
Design inputs: `design/stitch/DESIGN.md`, `renders/KestrelClipboardPopover.png`, `renders/QuipBarSettingsClipboard.png`, and the HTML screens. Those specify a 200-clip ring buffer, 10 pinned slots, a 4.0 MB RAM ceiling, filter chips All/Pinned/Code/Links, "Paste ↵ / Plain ⇧↵", ⌘1–5 instant paste, "Paste as plain text by default", "Strip tracking parameters", "Auto-expire concealed items after 60 s", and ignored apps (1Password, Keychain Access, Bitwarden).

**Evidence labels**
- **[M] measured**: measured on this host for this report. Scripts are in `/tmp/kres/{swift,sz,bench,mem}` and are not committed.
- **[R] read**: read from a primary source (crates.io API, GitHub source or commits, Apple docs JSON, nspasteboard.org).
- **[E] estimate**: my own engineering estimate.

**How binary sizes were measured [M]**
- Each candidate crate was built in a tiny program alongside `serde`+`serde_json`, which GPUI already pulls in. The baseline is that program with no candidate: **352,304 B**.
- Release profile: `opt-level=3, lto="fat", codegen-units=1, panic="abort", strip=true`, aarch64-apple-darwin.
- Δ is the stripped binary size minus the baseline. Real marginal cost inside the GPUI app can be lower when GPUI already links shared code, as with `url`.

---

## Summary table

| Need | Choice | Version / last release (date seen) | Size impact |
|---|---|---|---|
| Pasteboard watch + read + write | **Hand-rolled on `objc2-app-kit` NSPasteboard** (already in GPUI's tree with `NSPasteboard`, `NSWorkspace`, `NSRunningApplication` features) | objc2-app-kit 0.3.2 (2025-10-04); hand-rolled ~250 LOC | ~0 new crates; tens of KB of code [E] |
| Change detection | `changeCount` poll, adaptive 250 ms / 500 ms / 1.5 s; paused on sleep, lock and session switch | — | **0.008 % CPU at 500 ms [M]** |
| Privacy (macOS 15.4+ pasteboard access) | Check `NSPasteboard.accessBehavior` at start; pause when `alwaysDeny`; onboarding pane explains | API since macOS 15.4 [R] | 0 |
| Concealed / transient / auto-generated / ignored apps | Hand-rolled filter: nspasteboard.org markers + proprietary markers + bundle-ID deny list | spec last updated 2026-05-30 [R] | ~60 LOC |
| In-memory model | `VecDeque<Clip>` ring + pinned `Vec` + `HashMap<u64 hash, ClipId>`; text inline capped at 16 KB; blobs on disk | hand-rolled ~200 LOC | 200 clips × 1 KB avg ≈ **210 KB heap [M]** |
| Persistence | **Hand-rolled append-only log** (length+CRC32 frames) + atomic-rename compaction; images and rich blobs as files | hand-rolled ~150 LOC | **0–16 KB** (serde_json payload: 0; postcard: +16 KB [M]) |
| Runner-up persistence | `rusqlite` **without** `bundled` (links macOS `/usr/lib/libsqlite3.dylib`, SQLite 3.54.0 with FTS5) | rusqlite 0.44.0 (2026-12-10) | **+34 KB [M]** (bundled: **+1,737 KB [M]**) |
| Encryption at rest | `chacha20poly1305` with a 256-bit key in the macOS Keychain via `objc2-security` (already in GPUI's tree with `SecItem`) | chacha20poly1305 0.11.0 (2026-06-28) | **+16 KB [M]**, 17 extra crates, all RustCrypto |
| Fuzzy search, clipboard (≤1k items) | **Hand-rolled ASCII-fast subsequence scorer** | ~80 LOC | 0; **1.4 ms / 10k items [M]** |
| Fuzzy search, command palette / transcripts (later) | `nucleo-matcher` (Helix; Zed uses it too) | 0.3.1 (2024-02-20); repo last commit 2026-06-22 | **+129 KB [M]** |
| Settings | `settings.json` with `serde` derive + `serde_json`, both already in GPUI's tree; `version` field + migration fns | serde 1.0.230 (2026-12-08), serde_json 1.0.157 (2026-12-07) | **0** (`toml` would be +161 KB [M]) |
| URL tracking-param strip | Hand-rolled query-string filter (no full URL parse) | ~70 LOC | 0 (`url` standalone +209 KB [M], but already in GPUI's tree) |
| Content classification | Hand-rolled heuristics (URL / path / shell / code / color / email / text) | ~120 LOC | 0 |
| Dedupe hash | `std::hash::DefaultHasher` (SipHash-1-3) or `seahash` (already in GPUI's tree) plus byte-equality confirm | — | 0 |

**What GPUI 0.3.0 already brings in** [R]:
- **Source:** crates.io `gpui/0.3.0/dependencies`, plus `zed-industries/gpui` HEAD `Cargo.toml`, pushed 2026-12-19.
- **Crates relevant to this topic:** `serde` (derive), `serde_json` (`preserve_order`, `raw_value`), `url 2.x`, `seahash`, `uuid`, `jiff`, `image 0.25` (png/tiff/jpeg… via the default `image` feature), `rand 0.9`, `smallvec`, `parking_lot`.
- **macOS platform crate:** `gpui_platform_macos` brings `objc2`, `objc2-foundation`, and `objc2-app-kit` (features include `NSPasteboard`, `NSWorkspace`, `NSRunningApplication`, `NSImage`).
- **Apple platform crate:** `gpui_platform_apple` brings `objc2-security` (`SecItem`).

---

## 1. Watching the pasteboard

### Facts

**No change notification exists.** Every clipboard manager polls `NSPasteboard.changeCount` [R]. Known intervals:

| App | Interval | Mechanism | Source |
|---|---|---|---|
| Maccy | **0.5 s** default (`clipboardCheckInterval`, user-configurable) | `Timer.scheduledTimer`, then compare `changeCount` | [Maccy `Defaults.Keys+Names.swift` L29, `Clipboard.swift`](https://github.com/p0deje/Maccy); latest release 2.8.0 (2026-10-26), last push 2026-12-06 |
| Flycut | **1.0 s** | `NSTimer` added to `NSRunLoopCommonModes` so it keeps polling while the menu is open | [Flycut `AppController.m` ~L219-227](https://github.com/TermiT/Flycut); last release 1.9.6 (2020-12-22), last push 2026-08-07 |
| Raycast | **~0.5 s** (closed source; third-party measurement) | — | [jackchuka/skills PR #19](https://github.com/jackchuka/skills/pull/19) ("Raycast polls the pasteboard about every 0.5s") |
| clipboard-rs (Rust) | **500 ms** default | thread + sleep | `src/platform/macos.rs` `DEFAULT_WATCH_INTERVAL` ([repo](https://github.com/ChurchTao/clipboard-rs)) |

**Cost of reading `changeCount` [M].** The call costs **4.8 µs** on this host (1M calls via Swift `NSPasteboard.general.changeCount`). It is not free: it appears to involve an IPC round-trip to `pboard`.

**Cost of polling [M].** I ran a `DispatchSourceTimer` on the main queue with 10 % leeway for 60 s, measured with `getrusage`:

| Interval | Total CPU in 60 s (incl. ~7 ms startup) | % CPU |
|---|---|---|
| 1000 ms | 9.2 ms | 0.015 % |
| 500 ms | 15.8 ms | 0.026 % |
| 250 ms | 15.7 ms | 0.026 % |
| 100 ms | 31.5 ms | 0.053 % |

- A linear fit gives **~41 µs CPU per tick**, which is dominated by the wake-up, not by `changeCount`.
- Marginal cost is therefore **≈0.008 % CPU at 500 ms** and **≈0.016 % at 250 ms**. Both are negligible against the "~0 % idle" goal.
- The real cost is **wake-ups**, which affect energy and App Nap.
- Use timer leeway/tolerance (10–20 %) so the OS can coalesce wake-ups. Never busy-loop.

### Privacy: macOS 15.4+ pasteboard access alerts (current status)

**What Apple has documented [R]:**
- `NSPasteboard.accessBehavior` exists since **macOS 15.4**, with values `default`, `ask`, `alwaysAllow`, `alwaysDeny`. Apple's doc says "The user can customize this behavior per-app in System Settings for any app that has triggered a pasteboard access alert in the past" ([Apple docs JSON](https://developer.apple.com/documentation/appkit/nspasteboard/accessbehavior-86972)).
- `detect*` APIs (`detectPatternsForPatterns:`, `detectMetadataForTypes:`) "determine … without notifying the person using the app" ([NSPasteboard topics](https://developer.apple.com/documentation/appkit/nspasteboard)). They only classify content (URL, number, …); they cannot capture it, so they do not help a history app.
- The 15.4 notes describe the feature as one that "alerts a person … when your app programmatically reads the general pasteboard". Access triggered by paste-related UI is exempt. Michael Tsai's write-up reports that ClipBar "got an alert each time the pasteboard changed until the user chose Allow" ([mjtsai.com, 2025-05-12](https://mjtsai.com/blog/2025/05/12/pasteboard-privacy-preview-in-macos-15-4/)).
- **macOS 27.2 release notes**, under AppKit → Deprecations: "The `EnablePasteboardPrivacyDeveloperPreview` user default has been removed. (186955507)" ([Apple](https://developer.apple.com/documentation/macos-release-notes/macos-27_2-release-notes)).
- Apple does **not** say explicitly whether the alert is now on for all apps. The Clipsody maintainer reads it the same way ([clipsody PR #15](https://github.com/tillackt/clipsody/pull/15), 2026-10-29).

**What I measured on macOS 27.0.1 [M]:**
- A Swift process run from this session's terminal reports `accessBehavior == alwaysAllow` (raw value 2).
- TCC attributes the read to the responsible parent app, which has evidently already been allowed. I could not test a fresh, never-prompted bundle non-interactively.

**Conclusion.** Assume that on macOS 27.x a fresh install of Kestrel **may show a system alert on its first background read**, and possibly on each read while the state is `ask`. With `alwaysDeny`, reads silently return nothing. Reading `changeCount` is not documented as a "read". All shipping managers (Maccy, Clipsody) poll it freely, so treat it as alert-free; this is unverified by Apple text.

### Recommended

**Adaptive scheduler on the main run loop**
- Use one `NSTimer`/`DispatchSourceTimer`, or a GPUI `Timer` on the foreground executor, in common modes so it keeps firing while the popover or menus are open.
- **Hot: 250 ms** while the Kestrel popover is open, and for 3 s after a ⌘C/⌘X keydown if Kestrel already has a listen-only `CGEventTap` (it will for dictation). Do not request Input Monitoring just for this.
- **Normal: 500 ms**, leeway 50 ms (matches Maccy and Raycast).
- **Idle: 1.5 s** when `CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType) > 60`. This needs no permission, and nearly all copies follow user input. Universal Clipboard arrivals are still caught within 1.5 s.
- **Paused:** on `NSWorkspace.willSleepNotification`, `screensDidSleepNotification`, `sessionDidResignActiveNotification`, and the distributed notification `com.apple.screenIsLocked`. Resume on `didWakeNotification`, `screensDidWakeNotification`, `sessionDidBecomeActiveNotification`, and `com.apple.screenIsUnlocked`, with one immediate check.
- **Disabled:** when `accessBehavior == alwaysDeny`. Show a menu row "Clipboard access is off…" that opens `x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Pasteboard`, the URL Clipsody uses. That URL is unverified by Apple docs.

**Rules for each tick**
- Read only `changeCount` on a tick. Read `types` or data **only when the count changes**.
- Ignore a change caused by Kestrel's own write: record our own resulting `changeCount`, and also write a private marker type `app.kestrel.own` (Maccy uses `fromMaccy` the same way).
- Onboarding should explain the system prompt before the first read. Apple asked apps not to deep-link from the alert itself (per the mjtsai thread).

### Alternatives considered
- **Fixed 1 s (Flycut).** Uses the fewest wake-ups, but users who copy twice within 1 s lose the first copy. Raycast's measured behaviour drops copies spaced 0.3 s apart.
- **Fixed 250 ms.** Costs 0.016 % CPU, which is fine, but doubles wake-ups. Use it only when "hot".
- **Event tap on ⌘C only (no polling).** Misses menu-bar Copy, drag-copy, programmatic and Universal Clipboard changes, and needs Input Monitoring. Rejected as the sole mechanism.

### Risks
- **Prompt fatigue.** Apple may change the alert policy again in 27.x.
- **Background `types` reads.** Whether reading `types` (not data) counts as a read is undocumented. Test on a clean VM with a fresh bundle ID before shipping.

### Revisit when
- Apple ships a change-notification API, or documents changeCount/types as alert-exempt or non-exempt.
- macOS 28 betas.

---

## 2. Reading types, markers, ignored apps, and writing back

### Crate comparison [R + M]

| | arboard | clipboard-rs | Hand-rolled on objc2-app-kit |
|---|---|---|---|
| Latest | 3.7.0 (2026-10-15), repo push 2026-12-16, owned by 1Password | 0.3.6 (2026-12-06), push 2026-12-07 | — |
| macOS deps | objc2, objc2-app-kit, objc2-foundation (optional `image` with tiff, objc2-core-graphics) | objc2, objc2-app-kit, objc2-foundation (optional `image` with tiff/png/jpeg) | objc2-app-kit + objc2-foundation, already in GPUI's tree |
| Change detection | **No** | Yes, but a **thread + sleep 500 ms** loop (`ClipboardWatcher`); not adaptive, no sleep/lock pause | Yes, your scheduler |
| Arbitrary types read | text, html, image, file list only | `get_buffer(format)`, `available_formats()`, rtf, html, files | Everything (`types`, `dataForType:`, per-item) |
| Concealed marker | Only **writes** `org.nspasteboard.ConcealedType` (`exclude_from_history`) | No | Full read and write |
| Source app / `org.nspasteboard.source` | No | Via `get_buffer` | Yes |
| Multi-item pasteboards | No | Partial | Yes |

- GPUI's own `gpui_platform_macos/src/pasteboard.rs` (721 lines, ~290 non-test) already reads and writes string, image (PNG/TIFF…) and file paths through `cx.read_from_clipboard()` and `cx.write_to_clipboard()`.
- It exposes **no `changeCount`, no custom types, no per-item access and no source app**, so a history engine still needs its own code.
- Reuse GPUI's write path for simple plain-text paste if convenient.

**Recommended:** hand-rolled `MacPasteboard` behind a `trait ClipboardBackend`, about 250 LOC [E]. Neither crate adds capability we need, and both duplicate deps GPUI already has. arboard is the right choice later for the Linux/Windows backends (X11/Wayland/Win32 are painful), behind the same trait.

### Read algorithm on a change

1. **Snapshot types.** Read `pb.types()` once.
2. **Drop silently** if any type is one of these markers:
   - `org.nspasteboard.TransientType`
   - `org.nspasteboard.AutoGeneratedType` (spec: "probably should not" be recorded; we drop it)
   - `de.petermaurer.TransientPasteboardType`
   - `com.typeit4me.clipping`
   - `Pasteboard generator type`
   - `app.kestrel.own`
3. **Concealed content.** If `org.nspasteboard.ConcealedType` or `com.agilebits.onepassword` is present:
   - Record the clip **in RAM only**, flagged `CONCEALED`, shown masked (•••• + source).
   - **Never persist it.** Expire it after 60 s; this is the design toggle.
   - Spec: "should not be saved to a file unless encrypted" ([nspasteboard.org](http://nspasteboard.org/), last updated 2026-05-30).
   - Alternative: drop it entirely when the toggle is off.
4. **Source app.** Use `org.nspasteboard.source` (UTF-8 bundle ID) if present. Otherwise use `NSWorkspace.sharedWorkspace.frontmostApplication.bundleIdentifier` at detection time; this is Maccy's approach and a heuristic. If the bundle ID is in the ignore list, drop the clip.
   - Default ignore list, verified on host where installed:
     - `com.apple.keychainaccess` [M]
     - `com.apple.Passwords` [M]
     - `com.1password.1password` [R design]
     - `com.agilebits.onepassword7`
     - `com.bitwarden.desktop` [R design]
   - `com.apple.is-remote-clipboard` marks Handoff content. Keep it, with source "iPhone/Universal Clipboard".
5. **Pick representations** from the **first item** (and all items for files):
   - **Text:** `public.utf8-plain-text`. Required for any text clip; it is the search body.
   - **Rich:** `public.rtf`, `public.html`, `com.apple.flat-rtfd`. Store raw bytes **on disk**, lazily, with a cap (e.g. 2 MB) above which rich is dropped and plain is kept. Only needed for "Paste ↵" when plain-text-by-default is off.
   - **Files:** `public.file-url` on each item. Store paths only (not file contents); show the first name + "+N".
   - **Images:**
     - Prefer `public.png`. If only `public.tiff` exists, transcode to PNG off the main thread via `NSBitmapImageRep representationUsingType:NSBitmapImageFileTypePNG`; this is AppKit, so only a feature flag is needed.
     - Write to `blobs/<hash>.png`.
     - Cap at 32 MB encoded; screenshots of 5K displays as TIFF can be 50–60 MB raw.
6. **Hash and dedupe.** Hash the normalized plain text, or the image bytes. If the hash exists, move that clip to the front and bump `last_used` instead of inserting.

### Writing back

- **Plain (⇧↵, or the default per settings):**
  - `clearContents()`, then `setString:forType:public.utf8-plain-text`.
  - Also set `app.kestrel.own = ""` and `org.nspasteboard.source = <our bundle id>`.
  - Then post ⌘V via `CGEventPost`. This needs Accessibility, which dictation needs anyway.
- **Rich (↵ with rich enabled):** one `NSPasteboardItem` with plain + rtf + html set together, so the target app picks its best type.
- **Files:** `writeObjects:` with `NSURL`s.
- **Images:** `setData:forType:public.png`, plus TIFF only if a target app requires it. Most accept PNG.
- **Concealed clips:** when pasting a concealed clip, re-mark it `org.nspasteboard.ConcealedType` so other managers also skip it. arboard does this for its writes.

### Risks
- `frontmostApplication` misattributes background or programmatic copies. Accept this, or prefer `org.nspasteboard.source`.
- Promised/lazy data (`NSFilePromise`, large Office payloads) can block `dataForType:`. Read only the representations we need, off the main thread where possible.

---

## 3. Memory model (200 clips in ≤ 4 MB)

### Measured [M]
I used a counting global allocator, `Clip` = 72 B stack, text in `Box<str>`.

| Scenario | Heap |
|---|---|
| 200 clips, mean text 200 B, plus a lowercase copy | 98 KB |
| 200 clips, mean 1 KB, plus a lowercase copy | 388 KB |
| 200 clips, mean 16 KB, plus a lowercase copy | **6.5 MB** (busts the budget) |
| 1000 clips, mean 300 B | 720 KB |

Lessons:
- **Don't keep a lowercase copy.** It doubles RAM; the ASCII case-folding scorer below is fast enough without it.
- **Cap inline text.** Text above 16 KB keeps a 16 KB prefix in RAM for preview and search, and the full body goes in `blobs/<hash>.txt`, loaded on paste.
- **Enforce a byte budget, not just a count.** Evict the oldest unpinned clips until `inline_bytes ≤ ram_ceiling`. The "4.0 MB" in the UI is this budget.

### Recommended structures

```rust
pub type ClipId = u64; // monotonically increasing; never reused

#[repr(u8)] #[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind { Text, Code, Shell, Link, Path, Color, Email, Image, Files }

// bitflags-like consts (hand-rolled, u8):
pub const PINNED: u8 = 1; pub const CONCEALED: u8 = 2; pub const HAS_RICH: u8 = 4;
pub const TRUNCATED: u8 = 8; pub const FROM_VOICE: u8 = 16;

pub struct Clip {                 // 72 B + heap
    pub id: ClipId,
    pub hash: u64,                // SipHash/seahash of full content
    pub created: i64,             // unix secs
    pub last_used: i64,
    pub byte_len: u32,            // full length (may exceed inline)
    pub app: u16,                 // index into AppTable (interned bundle ids + display names)
    pub kind: Kind,
    pub flags: u8,
    pub body: Box<str>,           // ≤ 16 KiB inline; for Image/Files a short label ("PNG 1440×900", "3 files")
}

pub struct History {
    ring: VecDeque<Clip>,                 // newest at front; unpinned + pinned interleaved by recency
    by_hash: HashMap<u64, ClipId>,        // dedupe (confirm by bytes on hit)
    pinned: Vec<ClipId>,                  // ≤ 10, user order; ⌘1–5 can map here or to ring
    apps: AppTable,                       // Vec<(Box<str> bundle, Box<str> name)> + HashMap
    inline_bytes: usize,                  // running sum of body.len()
    limits: Limits,                       // max_items=200, max_pinned=10, ram_ceiling=4 MiB, inline_cap=16 KiB
    expiring: Vec<(ClipId, Instant)>,     // concealed clips -> 60 s
}

impl History {
    /// Insert or bump. Evicts oldest *unpinned* while over count or byte budget.
    pub fn push(&mut self, c: Clip) -> Event;   // Event::{Inserted(id), Bumped(id), Evicted(Vec<ClipId>)}
    pub fn pin(&mut self, id: ClipId, on: bool) -> Event;
    pub fn remove(&mut self, id: ClipId) -> Event;
    pub fn tick_expiry(&mut self, now: Instant) -> Event;
}
```

**Images and thumbnails**
- Only the path (derived from the hash) and the dimensions are in RAM.
- Thumbnails are generated **lazily for visible rows only**. Options:
  - Decode with ImageIO `CGImageSourceCreateThumbnailAtIndex` (subsampled decode, low peak RAM). This needs `objc2-image-io` 0.3.2, a tiny binding crate.
  - Or use the `image` crate already in GPUI's tree. It decodes full-size first, so peak RAM is higher.
- Keep an LRU of ~16 thumbnails at 64×64 RGBA ≈ 16 KB each, about **256 KB**.
- Also cache them to disk as `thumbs/<hash>.png` so restarts don't re-decode.

**Ring vs `Vec`.** `VecDeque` is sufficient. Removal from the middle (delete or bump) is O(n) on 200 items, which is sub-microsecond. No intrusive list or slab is needed.

**Revisit when** history limits exceed ~5k items. At that point, move the bodies to SQLite/FTS and keep only metadata plus previews in RAM.

---

## 4. Persistence

### Options compared [M sizes, R versions]

| Option | Version / status | Δ binary | Extra crates | Crash safety | RAM | LOC for us | Verdict |
|---|---|---|---|---|---|---|---|
| **Hand-rolled append-only log** (frames `[u32 len][u32 crc32][payload]`, payload = serde_json or postcard), compaction via write-temp + `fsync` + `rename` | — | **0** (serde_json) / **+16 KB** (postcard 1.2.0, 2026-12-13) | 0 / 4 | Torn tail detected by CRC and truncated; compaction is atomic | Only what we load (all ≤ 4 MB) | ~150 | **Recommended** |
| Whole-file snapshot (rewrite on change, atomic rename) | — | 0 | 0 | Atomic | same | ~60 | Fine too; rewrites 0.1–1 MB per copy, so debounce 2 s |
| JSON Lines (one JSON per line, no CRC) | — | 0 | 0 | Torn last line = parse failure, then drop it | same | ~50 | Acceptable; no integrity check, so CRC is preferred |
| rusqlite **system** libsqlite3 (no `bundled`) | rusqlite 0.44.0 (2026-12-10); macOS SQLite **3.54.0, FTS5 enabled** [M] | **+34 KB** | 9 | WAL, excellent | page cache default 2,000 pages (`DEFAULT_CACHE_SIZE=2000` [M]); tune `cache_size` | ~100 | Runner-up; best if history grows or FTS needed. Windows/Linux would need bundled or system lib |
| rusqlite `bundled` | same | **+1,737 KB** | 9 | excellent | same | ~100 | Too big for this use |
| redb | 5.0.1 (2026-12-02), active (commit 2026-12-13) | **+582 KB** | 2 | ACID, CoW | mmap-free, small | ~80 | Good engine, not worth 0.6 MB here |
| heed (LMDB, C) | 0.23.1 (2026-10-26) | **+82 KB** | 13 | ACID | mmap | ~100 | Small, but C dependency plus `unsafe` env open, and API churn (0.23 changed DB creation, `create_databases_and_commit`) |
| fjall (LSM) | 3.1.13 (2026-10-25) | **+745 KB** | 39 | journaled | background threads, memtables | ~60 | Overkill; spawns threads |
| sled | stable **0.34.7 from 2021-09-12**; 1.0 alphas stopped at alpha.124 (2024-10-11); repo last commit 2026-04-04 | **+406 KB** | 16 | known space-amplification and recovery issues in 0.34 | high | ~60 | **Avoid** (stale) |
| bincode | **3.0.0 (2025-12-16) is a `compile_error!` stub**; repo **archived** | — | — | — | — | — | **Do not use.** Use postcard if you want binary serde |

RSS of a one-shot open+insert+read, `time -l` [M]:

| Option | Max RSS |
|---|---|
| baseline | 1.67 MB |
| heed | 2.11 MB |
| system-sqlite | 2.38 MB |
| redb | 2.55 MB |
| fjall | 2.67 MB |
| sled | 2.81 MB |
| bundled-sqlite | 3.13 MB |

### Recommended

**On-disk layout:**

```
~/Library/Application Support/Kestrel/
  settings.json
  clipboard/
    history.log        # append-only frames; compacted when file > 2× live bytes or > 4 MB
    blobs/<hash>.{png,rtf,html,txt}   # images, rich reps, oversized text
    thumbs/<hash>.png
```

**Log format and recovery:**

```rust
// Frame: [u32 LE len][u32 LE crc32(payload)][payload]
// payload = serde_json (0 new deps) or postcard (+16 KB) of:
#[derive(serde::Serialize, serde::Deserialize)]
enum Rec {
    Put { id: u64, hash: u64, created: i64, kind: Kind, flags: u8, app: Box<str>, body: Box<str>, byte_len: u32 },
    Bump { id: u64, at: i64 },
    Pin  { id: u64, on: bool },
    Del  { id: u64 },
    Clear,
}
// Replay on start; on first bad CRC/short frame -> truncate file there (torn write).
// Compaction: serialize live set to history.log.tmp, F_FULLFSYNC, rename over, fsync dir.
```

- CRC32 is a hand-rolled table version, ~20 LOC.
- Use `fcntl(F_FULLFSYNC)` on macOS only at compaction. A plain `write` per append is fine: losing the last clip on power loss is acceptable.
- Write on a background task, never on the UI thread. GPUI has a background executor.

**If encrypted:** payload = `nonce(12) ‖ chacha20poly1305(serde bytes)`. Blob files are encrypted the same way. Thumbnails of encrypted images are either encrypted too or not cached on disk.

### Should history persist by default?

- **Precedent:**
  - macOS Spotlight clipboard history (26.x) is **opt-in**, with retention 30 min / **8 h default** / 7 days ([MacRumors](https://www.macrumors.com/how-to/do-more-with-spotlight-in-macos-tahoe/), [Cult of Mac](https://www.cultofmac.com/how-to/mac-clipboard-history)).
  - Maccy and Flycut persist by default.
- **Recommendation:**
  - Persist **pinned items always**.
  - Persist **unpinned history by default with a retention window of 7 days**, plus a "Keep history across restarts" toggle and "Clear history".
  - **Never persist** concealed items, or anything from ignored apps.
  - Users switching from Flycut expect persistence, and the risky material (password-manager output) is filtered by markers and the deny list.

### Encryption at rest
- macOS has no per-file Data Protection classes like iOS; FileVault is whole-disk only.
- Encryption protects against: backups (Time Machine, cloud-sync of `~/Library`), other users, and casual exfiltration by non-sandboxed tools reading files. A malicious process running as the user can still prompt for or steal the Keychain item.
- **Cost [M]:** `chacha20poly1305` 0.11.0 adds **+16 KB** and 17 small RustCrypto crates (aead, cipher, poly1305, chacha20, getrandom 0.4, …).
- **Key storage:** 32 random bytes in the Keychain via `SecItemAdd`/`SecItemCopyMatching` (`objc2-security` is already in GPUI's tree with `SecItem`), ~60 LOC.
- **Recommended:** ship it (v1 or v1.1).
  - Key creation failure (or `KESTREL_NO_KEYCHAIN=1` in dev) means **history is in-memory only**, never plaintext on disk.
  - **Dev gotcha [R/E]:** legacy-keychain items are ACL'd to the code signature. Every unsigned or ad-hoc rebuild triggers an "allow access" prompt. Use the env override in dev, and sign with a stable Developer ID for releases.
  - The data-protection keychain (`kSecUseDataProtectionKeychain`) needs a keychain-access-group entitlement. Verify during packaging.
- **Not recommended:** `keyring` 4.2.0 (2026-08-29). It is cross-platform but adds deps we already cover with objc2-security. Revisit for the Windows/Linux backends.

### Risks
- Log replay bugs: mitigate with property tests (write → truncate at random byte → replay).
- Blob garbage: on compaction, delete blob files not referenced by live records.

### Revisit when
- Limits exceed ~5k clips or ~20 MB of text, or full-text search over long voice transcripts is wanted. Switch to system SQLite + FTS5 (+34 KB).

---

## 5. Fuzzy search

### Benchmark [M]
- **Setup:** synthetic corpus of words from code, shell and prose; strings of 20–250 chars; release build with fat LTO; mean of 20 runs; single thread.
- **What each candidate does:**
  - "nucleo" = `nucleo-matcher` `Pattern::score` per item.
  - "frizbee" = `Matcher::match_list`.
  - "hand-rolled" = ASCII case-insensitive greedy subsequence with consecutive/word-start bonuses; space-separated terms are ANDed.

| N | Query | nucleo-matcher | frizbee | hand-rolled |
|---|---|---|---|---|
| 1,000 | `cargo rel` | 1.44 ms | 0.35 ms* | **0.13 ms** |
| 1,000 | `gpcfg` | 0.35 ms | 0.13 ms | 0.13 ms |
| 10,000 (1.2 MB) | `cargo rel` | 15.8 ms | 3.9 ms* | **1.4 ms** |
| 10,000 | `gpcfg` | 3.8 ms | 1.4 ms | 1.2 ms |
| 10,000 | `kubectl apply` | 7.8 ms | 1.5 ms* | 1.5 ms |
| 10,000 | `xyzq` (no hits) | 0.25 ms | 0.14 ms | 1.15 ms |

\* frizbee treats the space as a literal character (typo-tolerant Smith-Waterman), so its hit counts differ.

Every option is within the 16 ms frame budget at 1k items, and all but nucleo at 10k (nucleo also computes optimal alignment and score).

### Crates [R + M]

| Crate | Version (date) | Maintenance | Δ size |
|---|---|---|---|
| `nucleo-matcher` | 0.3.1 (2024-02-20) | helix-editor/nucleo; last commit 2026-06-22. **Zed depends on it** (`nucleo = { package = "nucleo-matcher", version = "0.3" }`) | **+129 KB** |
| `nucleo` (high-level, threaded) | 0.5.0 (2024-04-02) | same | more; spawns a threadpool |
| `frizbee` | 0.13.0 (2026-08-13), last commit 2026-11-18 | active (blink.cmp) | **+1,516 KB** (SIMD multiversioning) |
| `fuzzy-matcher` | 0.3.7 (2020-10-04) | **repo archived**, last commit 2023-11-14 | +16 KB |
| `sublime_fuzzy` | 0.7.0 (2020-12-19) | stale | — |

### Recommended
- **Clipboard popover (≤ 1k clips):** the hand-rolled scorer, ~80 LOC, 0 KB.
  - Match against `body` (first 16 KB) + app name + kind label.
  - Sort by `(score, pinned, last_used)`.
  - Return match indices for highlighting.
  - Treat a single non-ASCII query by falling back to `char`-wise `to_lowercase` comparison.
- **Raycast-style palette over apps/commands/transcripts (later):** `nucleo-matcher` 0.3.1 (+129 KB). It has the best ranking quality for path- and identifier-like items, Unicode normalization, and is the same matcher Zed uses, so behaviour feels familiar to GPUI users.
  - Put both behind `trait Matcher { fn score(&mut self, hay: &str, needle: &Query) -> Option<(u32, SmallVec<[u32;8]>)> }`.
  - Swapping is a one-file change.

### Alternatives (why not)
- **frizbee:** fastest of the crates, but 1.5 MB is unacceptable for this goal.
- **fuzzy-matcher:** archived.
- **`nucleo` (non-matcher):** brings a thread pool; unnecessary at this scale.

---

## 6. Settings storage

### Recommended
- `~/Library/Application Support/Kestrel/settings.json`. Resolve the directory with `NSFileManager URLsForDirectory:NSApplicationSupportDirectory` or `$HOME/Library/Application Support`; no `dirs` crate.
- Use `serde` derive + `serde_json`. Both are **already compiled into GPUI** (`serde` with `derive`, `serde_json` 1.0.157), so the marginal cost is ≈0.
  - TOML would add **+161 KB [M]** (`toml` 1.2.3, 6 crates).
  - Hand-rolled key=value saves nothing because serde is already linked.
- **Writing:** pretty JSON, atomic write (temp + rename), debounced 500 ms after changes.
- **Reading:** `#[serde(default)]` on every struct, so missing keys take defaults and unknown keys are ignored (no `deny_unknown_fields`).

```rust
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,                 // schema version, starts at 1
    pub clipboard: ClipboardSettings,
    pub voice: serde_json::Value,     // other modules own their sub-structs; shown as Value here
    pub screenshots: serde_json::Value,
    pub keep_awake: serde_json::Value,
    pub general: serde_json::Value,
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClipboardSettings {
    pub history_limit: u32,           // 200
    pub pinned_slots: u32,            // 10
    pub ram_ceiling_kb: u32,          // 4096
    pub paste_plain_by_default: bool, // true
    pub strip_tracking_params: bool,  // true
    pub concealed_expiry_secs: u32,   // 60 (0 = never record)
    pub persist_history: bool,        // true
    pub retention_days: u32,          // 7
    pub ignored_apps: Vec<IgnoredApp>,// {bundle_id, name}
}
```

**Migration**
1. Load the file as `serde_json::Value`.
2. Run `while v["version"] < CURRENT { MIGRATIONS[v](&mut value) }`, where each step is a small `fn(&mut Value)` that renames or moves keys.
3. Deserialize into `Settings`, then write back if the version changed.
4. Keep a `settings.json.bak` from before the migration.

If parsing fails: rename the file to `settings.corrupt-<ts>.json`, start from defaults, and show a toast. Never crash.

**Alternatives**
- `toml`: +161 KB, and comments would be lost on round-trip anyway unless using `toml_edit`, which is bigger.
- `NSUserDefaults`/plist: zero deps and native, but not portable to Windows/Linux and awkward for nested structs.

---

## 7. URL tracking-parameter stripping

**`url` in GPUI's tree [R]:** `url 2.x` is a direct dependency of `gpui` (`url.workspace = true`; crates.io `gpui 0.3.0` lists `url ^2.2`). Standalone it costs +209 KB and 29 crates [M], mostly IDNA/Unicode tables. The marginal cost inside Kestrel is likely ~0, but this is unverified until `cargo bloat` runs on the real app.

### Recommended: hand-rolled, ~70 LOC
- Do not re-serialize through `url::Url`. It normalizes host case and percent-encoding and can change the user's URL in ways they don't expect.
- **Applies only when:**
  - the clip classifies as Link,
  - the whole trimmed text is one `http(s)://` URL with no whitespace,
  - and it is ≤ 4 KB.
- **Algorithm:**
  1. Split off the `#fragment`.
  2. Split off the `?query`.
  3. Split the query on `&` (and `;`).
  4. Drop pairs whose *decoded-lowercase key* matches the list below.
  5. Rejoin the rest verbatim.
  6. Drop the `?` if the query is now empty.
  7. Keep the fragment.
- Store **both** the original and the cleaned text only if they differ; paste the cleaned one, and show an "original" toggle in the detail pane.
- Never modify URLs whose host is in a small allowlist where params are semantic (e.g. `*.google.com/maps`, signed S3/CloudFront URLs containing `X-Amz-Signature` or `Signature=`). If the URL is signed, skip entirely.

**Starter list**, derived from the ClearURLs global rules ([ClearURLs/Rules](https://github.com/ClearURLs/Rules), last push 2026-12-12; `globalRules` fetched today):
- prefixes: `utm_`, `mtm_`, `ga_`, `otm_`, `itm_`, `hmb_`, `vero_`, `oly_`, `ml_subscriber`, `__hs`, `_hs`, `mc_`
- exact keys: `fbclid gclid dclid gbraid wbraid msclkid yclid twclid ttclid li_fat_id igshid igsh srsltid mkt_tok _ga _gl _openstat fb_action_ids fb_action_types fb_source fb_ref action_object_map action_type_map action_ref_map gs_l cmpid os_ehash __twitter_impression wtrid spm tracking_source rb_clickid s_cid wickedid si` (the last one only for `youtu.be`, `youtube.com` and `open.spotify.com`)
- Per-site rules (Amazon `/ref=`, `pd_rd_*`) are out of scope for v1.

**Revisit when** users report false positives, or per-site rules are needed. At that point, vendor a compiled subset of ClearURLs at build time; still no runtime dependency.

---

## 8. Content classification (filter chips: All / Pinned / Code / Links; detail label "Shell Command", "Rust Snippet")

Hand-rolled, ~120 LOC, runs once on insert and is stored in `Clip.kind`. Ordered rules over the trimmed text, first match wins:

1. **Image / Files:** decided by pasteboard type, not text.
2. **Link:** a single token matching `^(https?|ftp|mailto|file|[a-z][a-z0-9+.-]*):` with a known scheme, no whitespace, length < 4 KB. Also `www.` + a dot. (Feeds §7.)
3. **Email:** single token with one `@` and a dot after it.
4. **Color:** `^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$` or `rgb(`/`hsl(`/`oklch(`. A nice-to-have swatch.
5. **Path:** single line starting with `/`, `~/` or `./` with no spaces, or it exists on disk (a cheap `stat`, only if < 1 KB).
6. **Shell:** single or few lines (≤ 3) where:
   - the first token (after optional `$ `, `sudo `, `env X=1 `) is in a ~60-word list (`cargo git npm pnpm yarn brew docker kubectl ls cd cat grep rg sed awk curl wget ssh scp make python python3 pip go rustup caffeinate open defaults launchctl sudo chmod chown mkdir rm cp mv tar zip unzip ffmpeg jq ...`),
   - **or** the source app bundle is a terminal (`com.apple.Terminal`, `com.googlecode.iterm2`, `com.mitchellh.ghostty`, `dev.warp.Warp-Stable`, `net.kovidgoyal.kitty`, `com.github.wez.wezterm`, `org.alacritty`),
   - **or** the text contains ` | `, ` && `, ` --flag`, or a leading `./`.
7. **Code:**
   - score ≥ 3 from: source app is an editor (`com.microsoft.VSCode`, `com.todesktop.230313mzl4w4u92` (Cursor), `dev.zed.Zed`, `com.apple.dt.Xcode`, JetBrains `com.jetbrains.*`, `com.sublimetext.*`) → +2;
   - lines ending in `;`, `{` or `}` → +1 each, up to 3;
   - keywords `fn `, `let `, `const `, `def `, `class `, `import `, `#include`, `func `, `pub `, `=>`, `->`, `::`, `</` → +1 each, up to 3;
   - indentation by 2/4 spaces or tabs on ≥ 2 lines → +1;
   - the ratio of `{}[]();=<>` to letters > 0.08 → +1.
   - Language label (for "Rust Snippet") comes from the strongest keyword set: `fn`/`let mut`/`impl`/`::` → Rust; `def`/`import`/`:` + indent → Python; `const`/`=>`/`function` → JS/TS; `{`+`:`+`"` → JSON (only if `serde_json::from_str::<IgnoredAny>` succeeds, cheaply, when the text is < 64 KB).
8. **Text:** the fallback. Voice transcripts get `FROM_VOICE` and show "Voice" as their source.

Chip mapping: Code = {Code, Shell}; Links = {Link, Email}; Pinned = `flags & PINNED`; All = everything. False positives are cheap because the user sees the chip, so bias towards Text when unsure.

---

## Cross-cutting risks
- **Pasteboard privacy behaviour (macOS 27.x) is the top risk.** Test early on a clean user account or VM, with a fresh bundle ID, signed the way it will ship.
- **Accessibility permission** is required for auto-paste (⌘V synthesis), the design's "Auto-paste to Cursor". If it is not granted, fall back to "copied, press ⌘V".
- **The RAM budget includes GPUI's own text layout and atlas caches** for the visible rows, not just our data. Measure the popover-open RSS separately.
- **Keychain prompts in dev builds.** See §4.

## Revisit-when triggers (consolidated)
- **Apple documents the 27.x alert behaviour**, or adds a change notification: update §1.
- **History > 5k items, or long transcript search is needed:** switch to system SQLite + FTS5 (+34 KB).
- **The command palette ships:** add `nucleo-matcher` (+129 KB).
- **Windows/Linux port:** use arboard for those backends; bundled SQLite only if chosen; `keyring` for secrets.
- **GPUI drops `serde_json`/`url`** from its tree: re-evaluate §6 and §7 costs.

## Sources
- crates.io API (queried 2026-12-19): arboard, clipboard-rs, objc2*, rusqlite, redb, sled, fjall, heed, postcard, bincode, serde, serde_json, toml, nucleo(-matcher), fuzzy-matcher, frizbee, chacha20poly1305, keyring, security-framework, url, gpui. `https://crates.io/api/v1/crates/<name>`
- GPUI: https://github.com/zed-industries/gpui. Files read: `Cargo.toml`, `crates/gpui/Cargo.toml`, `crates/gpui_platform_macos/{Cargo.toml,src/pasteboard.rs}`, `crates/gpui_platform_apple/Cargo.toml`.
- Zed `Cargo.toml` (nucleo-matcher, libsqlite3-sys bundled, toml): https://github.com/zed-industries/zed
- Maccy: https://github.com/p0deje/Maccy (`Maccy/Clipboard.swift`, `Maccy/Extensions/Defaults.Keys+Names.swift`)
- Flycut: https://github.com/TermiT/Flycut (`AppController.m`)
- Raycast interval measurement: https://github.com/jackchuka/skills/pull/19
- clipboard-rs macOS: https://github.com/ChurchTao/clipboard-rs/blob/master/src/platform/macos.rs
- arboard macOS: https://github.com/1Password/arboard/blob/master/src/platform/osx.rs
- Apple: NSPasteboard https://developer.apple.com/documentation/appkit/nspasteboard ; accessBehavior https://developer.apple.com/documentation/appkit/nspasteboard/accessbehavior-86972 ; macOS 27.2 release notes https://developer.apple.com/documentation/macos-release-notes/macos-27_2-release-notes ; NSWorkspace sleep/session notifications https://developer.apple.com/documentation/appkit/nsworkspace
- Pasteboard privacy coverage: https://mjtsai.com/blog/2025/05/12/pasteboard-privacy-preview-in-macos-15-4/ ; https://www.macrumors.com/2025/05/12/apple-mac-apps-clipboard-change/ ; https://github.com/tillackt/clipsody/pull/15
- nspasteboard.org markers: http://nspasteboard.org/
- Spotlight clipboard history: https://www.macrumors.com/how-to/do-more-with-spotlight-in-macos-tahoe/ ; https://www.cultofmac.com/how-to/mac-clipboard-history
- ClearURLs rules: https://github.com/ClearURLs/Rules (data: https://rules2.clearurls.xyz/data.minify.json)
- bincode archived / 3.0.0 stub: https://github.com/bincode-org/bincode (crate source `compile_error!("https://xkcd.com/2347/")`)
