# Kestrel launcher: file index research

Date: 2026-12-21. Machine: MacBook, Apple M2 (8 cores), 8 GB RAM, macOS 27.0.1 (26A434), internal APFS SSD 228 GB (97% full), Spotlight indexing disabled (`mdutil -s /` → "Indexing disabled").

Measured with throwaway benchmark programs (a `getattrlistbulk` walker, `searchfs`, FSEvents and app-enumeration probes) that printed counts and timings only; no file name was printed, logged or saved. The mmap test used synthetic names.

## Short answer

- Build our own index. Crawl with `getattrlistbulk` on 4 threads, keep it current with one FSEvents stream, store it as a flat file that is `mmap`'d only while the launcher is in use, and query it with a SIMD substring scan.
- A pruned home index on this Mac is 575 k entries, 15.8 MB, built in 2.7 s, and answers a 3+ character query in about 1 ms on one thread.
- `searchfs` works on APFS but takes 33–38 s per query, so it cannot replace an index.
- No new crate is needed. `memchr` and `memmap2` are already in `Cargo.lock`; FSEvents and `getattrlistbulk` are a few `extern "C"` declarations.

## Caveats on the measurements

- I could not purge the file cache (no sudo), so there is no true cold-boot crawl number. The first pass over each tree is the closest to cold; later passes barely got faster, which suggests the 8 GB machine does not keep 3 M vnodes cached.
- The machine was in use during the runs (load average about 3).
- The benchmarks ran from the terminal host, which already holds Desktop/Documents/Downloads grants but not Full Disk Access. Kestrel.app will have its own TCC identity and will see prompts this run did not.
- Query timings at 3 M entries use synthetic names (average 17.9 bytes). Timings at 575 k and 906 k use the real names.
- The "pruned" rule set is my own guess at sensible defaults (listed in section 1); the counts depend on it.

## 1. Initial crawl

### Full enumeration, no pruning

| Tree | Entries | Method | Wall | User | Sys |
|---|---|---|---|---|---|
| Home | 2,860,839 (2.48 M files, 347 k dirs, 28 k symlinks) | `getattrlistbulk`, 1 thread (first pass) | 66.2 s | 0.26 s | 19.6 s |
| Home | same | `fts` (with stat) | 64.6 s | 0.50 s | 19.6 s |
| Home | same | `fts` + `FTS_NOSTAT` | 63.0 s | 0.44 s | 19.1 s |
| Home | same | `readdir` + `fstatat` | 85.1 s | 0.66 s | 32.4 s |
| Home | same | `getattrlistbulk`, 2 threads | 39.4 s | 0.30 s | 23.2 s |
| Home | same | `getattrlistbulk`, 4 threads | 19.4 s | 0.31 s | 24.1 s |
| Home | same | `getattrlistbulk`, 8 threads | 13.4 s | 0.42 s | 36.9 s |
| Home | same | 4 threads, plus mtime and file ID | 18.1 s | 0.30 s | 22.7 s |
| Data volume (`/System/Volumes/Data`) | 3,503,166 (2.97 M files, 441 k dirs, 96 k symlinks) | `getattrlistbulk`, 1 thread (first pass) | 76.0 s | 0.31 s | 23.9 s |
| Data volume | same | `fts` | 76.2 s | 0.63 s | 24.4 s |
| Data volume | same | `readdir` + `fstatat` | 173.6 s | 0.89 s | 41.9 s |
| Data volume | same | `getattrlistbulk`, 4 threads | 23.6 s | 0.39 s | 29.7 s |
| Data volume | same | `getattrlistbulk`, 8 threads | 15.9 s | 0.52 s | 45.9 s |
| `/` | 7,522,958 | `getattrlistbulk`, 1 thread | 167.2 s | 0.72 s | 53.3 s |
| `/` | same | `fts` (`FTS_XDEV`) | 164.7 s | 1.38 s | 53.5 s |
| `/` | same | `getattrlistbulk`, 4 threads | 45.6 s | 0.87 s | 63.1 s |

Findings:

- Single-threaded, `getattrlistbulk` and `fts` are the same speed (about 45 k entries/s). Both are bound by APFS metadata lookups, not by syscall count. `readdir` + `lstat` is 1.3–2.3x slower.
- Threads are what matter: 4 threads gives 3.2x (148 k entries/s), 8 threads 4.6x (214–220 k entries/s). Total CPU rises from 20 s to 24 s (4 threads) or 37 s (8 threads), so 4 threads is the efficient point. `fts` cannot be parallelised this way without one `FTS` per subtree.
- Asking for mtime and file ID as well costs nothing measurable.
- `getattrlistbulk` returns name, type, flags and device in one call per roughly 4 entries on average (686 k syscalls for 2.86 M entries), so the walker never needs a per-file `stat`.
- Crawling `/` double-counts the data volume. On macOS 27, `/`, `/Users` and `/System/Volumes/Data` all report the same `st_dev` (16777230), so neither `FTS_XDEV` nor a device check stops the walker entering both the firmlinks and `/System/Volumes/Data`. 7.52 M ≈ 2 × 3.50 M + about 0.5 M for the sealed system volume. The walker must skip `/System/Volumes` explicitly.
- Permission errors were counted and skipped: 531 in home, 802 on the data volume, 1,662 on `/`. No dataless (cloud-only) directories were found on this Mac; the walker skips directories with `SF_DATALESS` so it never triggers a download.

### Where the entries are (home, 2.86 M)

An entry can be in more than one group.

| Ancestor is | Entries |
|---|---|
| A hidden directory (`.something`) | 1,272,349 |
| `node_modules` | 827,676 |
| `target`, `build`, `dist`, `DerivedData`, `__pycache__`, `venv`, `Pods`, `vendor` | 557,182 |
| `Library` | 450,333 |
| `.git` | 74,206 |
| A bundle (`.app`, `.framework`, `.photoslibrary`, …) | 11,112 |
| None of the above | 574,558 (87,365 dirs) |

80% of the home folder is content nobody searches for by name. Pruning those subtrees at crawl time is the single biggest saving in crawl time, RAM and FSEvents work.

### Pruned crawl (the realistic one)

Rule: do not descend into the directories in the table above; index bundles as single leaves.

| Tree | Entries kept | Wall, 4 threads | CPU (user + sys) | Wall, 1 thread |
|---|---|---|---|---|
| Home | 574,558 | 2.66 s | 4.3 s | 12.5 s |
| Data volume | 906,037 | 5.30 s | 8.0 s | not run |
| `/` (double-counted, see above) | 1,835,799 | 10.1 s | 14.8 s | not run |

Permission errors in the pruned home crawl: 3.

### searchfs(2)

- It works on APFS on macOS 27: `VOL_CAP_INT_SEARCHFS` is set for the data volume, and the call returns matches without root.
- It is far too slow for as-you-type search:

| Query | Matches | Wall | Sys CPU | First match |
|---|---|---|---|---|
| 6-letter common word, partial name match | 22,367 | 32.8 s | 9.3 s | 1.0 s |
| 6-letter string with no matches | 0 | 37.7 s | 9.4 s | n/a |

- That is about 100 k entries/s, roughly twice a single-threaded walk and slower than a 4-thread `getattrlistbulk` walk (23.6 s). APFS has no name-ordered catalog to exploit, so `searchfs` is a kernel-side full scan.
- This matches Thomas Tempelmann's report that `searchfs` got 5–6x slower moving from HFS+ to APFS (about 5 s to 30 s or more).
- `searchparams2` must be non-NULL even when unused, or the call fails with `EINVAL`.

Verdict: not usable as the query path, and not better than our own crawl for building the index.

## 2. Staying current

### FSEvents, measured

One stream, `kFSEventStreamCreateFlagFileEvents`, latency 1.0 s, 60 s, while the machine was in normal use:

| Watched root | Events | Callbacks | CPU in our process | Footprint |
|---|---|---|---|---|
| `/` (file-level) | 298 (5.0/s) | 60 | 0.007 s (0.011% of a core) | 1.8 MB |
| `/` (directory-level) | 290 | 60 | 0.007 s | 1.9 MB |
| Home (file-level) | 248 (4.1/s) | 60 | 0.007 s | 1.9 MB |
| `~/Documents` (file-level) | 0 | 0 | 0.000 s | 1.8 MB |

- File-level events cost the same as directory-level events at this rate.
- The process wakes once per latency window whenever there is any activity under the root. With home as the root that was every second, mostly from `~/Library` and dotfolders. `fseventsd` runs regardless of whether we subscribe.
- To get close to zero wakeups: use a long latency (10–30 s) while the launcher is closed and call `FSEventStreamFlushSync` when the hotkey opens it. The header documents this call as delivering everything buffered before it returns.
- `FSEventStreamSetExclusionPaths` can drop noisy subtrees in the daemon, but it is limited to 8 paths. Use it for `~/Library` and the largest cache folders; filter the rest in the callback.

### Resuming after a restart

Replay of history with `sinceWhen`, home folder, file-level:

| Event IDs behind | Events delivered | Time to `HistoryDone` | CPU |
|---|---|---|---|
| 50,000 | 1,129 | 0.05 s | 0.001 s |
| 1,000,000 | 72,807 | 1.90 s | 0.08 s |
| 10,000,000 | 666,425 | 17.6 s | 0.79 s |
| All history (ID 1, directory-level; current ID about 27.2 M) | 346,888 | 48.3 s | 0.58 s |

- Replay runs at about 38 k events/s. Event IDs advanced about 3,100 per minute during this session, so 1 M IDs is several hours of active use.
- Past roughly 2–3 M IDs behind, replay is slower than the 2.7 s pruned recrawl. Rule: if `current ID − saved ID` is above a threshold (about 2 M), recrawl instead of replaying.
- Persist the last event ID together with `FSEventsCopyUUIDForDevice`. The header says a saved ID is only valid while the UUID matches; a changed UUID means the history database was discarded.

### When a rescan is required

From `FSEvents.h` in the current SDK:

- `MustScanSubDirs`: rescan that subtree. With `UserDropped` or `KernelDropped`: rescan everything watched.
- `EventIdsWrapped`: discard the saved ID and recrawl.
- UUID mismatch, or history purged (for example after a macOS update): recrawl.
- `RootChanged` (needs `WatchRoot`): the watched root was moved or deleted.
- `kFSEventStreamCreateFlagFullHistory` (10.15+) avoids skipped events near an unclean shutdown; worth setting.

A full recrawl costs 2.7 s and 4.3 s of CPU, so the fallback is cheap. One scheduled safety recrawl a week while on AC power is enough.

### Applying an event

Do not trust the event flags for create/remove/rename; they are coalesced and can combine. On each event, re-list the parent directory with one `getattrlistbulk` call and diff it against the index's children for that directory. That is correct for all cases, including renames, and needs only a lookup from directory path to directory entry (87 k directories in home, a few MB, built on first change).

### What comparable tools do

| Tool | Initial index | Staying current | Notes |
|---|---|---|---|
| Alfred | None of its own | Spotlight | Its help page says file search needs Spotlight indexing on. Does not work for this user. |
| Raycast | Not confirmed | Not confirmed | Its troubleshooting advice points at rebuilding the Spotlight index, which suggests the same dependency. I found no authoritative statement. |
| Cling (macOS, open source, closest prior art) | `fts_read` walk, binary index per scope | FSEvents, with replay at launch; full re-walk only when history is gone | Index is mmap'd; saved after 20 k changes or 6 h; about 160 bytes per file on disk; 60–100 MB RAM at 1.6 M files; re-walk waits when battery is under 30%. |
| Everything (Windows) | Reads the NTFS MFT directly | USN change journal, including changes made while closed | FAQ: about 100 MB RAM and 45 MB disk per 1 M files, about 1 minute to build. |
| plocate (Linux) | `updatedb` full walk | Periodic rescan (daily timer) | Trigram posting lists on disk; 27 M files in 466 MB. |
| fsearch (Linux) | Full walk into RAM | Periodic or manual rescan | In-memory array, multi-threaded linear scan. |
| `fd` | No index | n/a | Parallel walk per query; fine for one folder, not for as-you-type over a volume. |

macOS has no user-space equivalent of the MFT or USN journal, so the Everything approach reduces to "walk once, then FSEvents", which is what Cling does.

## 3. Index layout

### Measured sizes

Layout tested: lowercase name blob with `\n` separators, plus a `u32` name offset and a `u32` parent index per entry.

| Index | Entries | Avg name | Blob | Total | Bytes/entry |
|---|---|---|---|---|---|
| Pruned home (real) | 574,559 | 19.8 B | 11.4 MB | 15.8 MB | 28.8 |
| Pruned data volume (real) | 906,038 | 19.1 B | 17.3 MB | 24.3 MB | 28.1 |
| Unpruned home (real, not built) | 2,860,839 | 25.7 B | 73 MB | about 99 MB | about 35 |

Add 8 bytes per entry for mtime (`u32`), flags/kind (`u16`) and extension ID (`u16`): about 35–37 bytes per entry for pruned data. Full paths are rebuilt by walking the parent chain: 1,000 paths in 0.4–1.0 ms (average path 103–108 bytes), so storing full paths is not worth it.

### Memory: heap versus mmap (synthetic names, 34.9 B/entry on disk)

| | 1 M entries | 3 M entries |
|---|---|---|
| File size | 33.3 MB | 99.9 MB |
| Held on the heap: phys_footprint | 27.0 MB | 78.3 MB |
| mmap'd, untouched: footprint / RSS | 1.2 MB / 2.0 MB | 1.2 MB / 2.0 MB |
| mmap'd, after scanning the blob: footprint / RSS | 1.2 MB / 20.0 MB | 1.2 MB / 56.1 MB |
| First scan (pages already in file cache) | 2.1 ms | 6.7 ms |

- A read-only file mapping does not count toward phys_footprint, which is the budget metric in ADR-0014. RSS does rise to the size of the pages touched, but those pages are clean and the kernel can drop them under pressure without swapping.
- A heap index breaks the 25 MB budget at about 600 k entries. The mmap layout stays at about 1–2 MB footprint at any size.
- `MADV_DONTNEED` did not reduce RSS on the mapping. To release the pages, `munmap` the file when the launcher has been closed for a while and map it again on the next open.
- First scan from a cold SSD was not measured; at typical internal SSD read speeds an 18 MB blob should take tens of milliseconds, once.

### Proposed file format

One file per root, written to a temp name and renamed:

- Header: magic, version, entry count, volume UUID, FSEvents UUID and last event ID, rule-set hash.
- `names`: lowercase UTF-8, `\n`-separated. This is the only section a query scans.
- `name_off: [u32]`, `parent: [u32]`, `mtime: [u32]`, `flags: [u16]` (dir, bundle, hidden, kind), `ext: [u16]`.
- Original-case names only where they differ from lowercase (a sparse side table), for display.

Changes go into a small in-memory overlay (added entries plus a tombstone bitmap). The overlay is merged and the file rewritten after N changes or a few hours, and at quit. A rewrite of 600 k entries is a 20 MB sequential write.

### Why not the alternatives

- Trigram or posting-list index (plocate): needed when the name data does not fit in RAM or page cache. At 1–3 M names a scan already takes 0.5–4 ms, and a trigram index would roughly double the file and complicate updates.
- SQLite/FTS: ADR-0003 already rejects bundled SQLite (about 1 MB); FTS prefix queries are also slower than the scan for substring matching.
- Sorted names plus suffix array: 4–8 bytes per name byte, an order of magnitude more disk for no visible gain.

## 4. Matching and ranking

### Substring scan, real names, one thread

| Query | 575 k entries (11.4 MB blob) | 906 k entries (17.3 MB blob) |
|---|---|---|
| 1 char (351 k / 538 k matches) | 8.7 ms | 14.7 ms |
| 2 chars (138 k / 188 k matches) | 3.0 ms | 4.6 ms |
| 3 chars | 0.86 ms | 1.4 ms |
| 6 chars | 0.84–1.09 ms | 1.35–1.76 ms |
| 10 chars | 1.14 ms | 1.78 ms |
| No match | 0.52 ms | 0.80 ms |
| Same, 4 threads (3+ chars) | 0.2–0.4 ms | 0.3–0.7 ms |
| libc `memmem` (for comparison) | 7–11 ms | 11–19 ms |

The fast column is a 30-line NEON routine (compare first and last needle byte 16 at a time, then `memcmp`). libc `memmem` is about 10x slower, so do not use it.

### Rust, `memchr::memmem`, synthetic names

| Query | 1 M entries, 1 thread | 3 M entries, 1 thread | 3 M entries, 4 threads |
|---|---|---|---|
| 1 char | 16.5 ms | 47.6 ms | 13.0 ms |
| 2 chars | 5.8 ms | 17.4 ms | 5.0 ms |
| 3 chars | 3.3 ms | 9.8 ms | 2.8 ms |
| 6 chars | 1.2–1.5 ms | 3.5 ms | 1.0 ms |
| 10 chars | 0.7 ms | 2.1 ms | 0.9 ms |
| Naive byte loop | 34–57 ms | 100–170 ms | not run |
| Fuzzy subsequence over every name | 26–28 ms | 80–87 ms | 22 ms (8 threads: 15 ms) |
| Two tokens, AND | 1.2 ms | 3.5 ms | not run |

Picking the top 50 of 100 k scored candidates takes 0.16 ms.

- `memchr` (already in the dependency tree) meets the 10 ms target on one thread for queries of 3+ characters up to 3 M entries, and for 2+ characters up to 1 M.
- The slow cases are 1–2 character queries, where the time goes into counting hundreds of thousands of matches, not into scanning. Handle them without a full scan: show apps and frecent items only, or stop after the first few hundred matches.
- Full fuzzy matching over every name does not meet 10 ms at 3 M entries. At the 575 k pruned size it would be about 15 ms on one thread and about 4 ms on four.

### Recommended matching

1. Split the query on spaces into tokens; all must match (AND). A token containing `/` matches against the parent path; `.ext` matches the extension ID.
2. Scan for the longest token with `memmem`, then check the other tokens inside the same name.
3. Score each hit: exact name > name prefix > word-boundary start (after space, `-`, `_`, `.`, or a camelCase hump) > mid-word substring.
4. Only if that returns fewer than about 20 results, run a fuzzy subsequence pass on a background thread, behind a 64-bit "letters present" mask per entry to skip most names (the approach Cling describes). Results arrive a few milliseconds later and are appended.
5. Apps are matched separately (about 100–400 items) with full fuzzy and acronym matching, so "vsc" finds Visual Studio Code. That list is small enough for any algorithm.

### Ranking signals

- Kind: apps first, then folders and documents; bundles as single items.
- Frecency: a small table of opened items (path hash, count, last opened) with exponential decay, and the query prefix that led to each. This is the signal that makes a launcher feel right; it is tiny and independent of the index.
- Match quality from step 3.
- Path depth and location: shallower is better; Desktop, Documents, Downloads and iCloud Drive get a boost.
- Recency: mtime from the index, at no extra cost.
- Demotion rather than exclusion for hidden files inside indexed folders.

### Default exclusions

Pruned at crawl time: `~/Library` (except a short allow-list if wanted), every dot-directory, `node_modules`, `.git`, `target`, `build`, `dist`, `DerivedData`, `__pycache__`, `venv`, `Pods`, `vendor`, the inside of bundles, dataless directories, other volumes. A user-editable list in settings; changing it changes the rule-set hash and triggers a recrawl. A "contains `.git`, so its build folders are noise" heuristic is safer than excluding every folder named `build`.

## 5. Apps

Measured:

| Method | Result | Time |
|---|---|---|
| Scan `/Applications`, `/System/Applications`, `~/Applications`, `/System/Library/CoreServices` and their `Utilities`/`Applications` subfolders, depth 2 or less | 234 bundles | 33.6 ms first run, 2.9 ms warm |
| `_LSCopyAllApplicationURLs` (private LaunchServices) | 407 URLs, 271 of them outside the standard app folders | 80 ms first run, 23 ms warm |
| Read `Info.plist` for 234 apps | 233 with bundle ID | 108 ms |
| Localized display name for 234 apps | | 135 ms |
| `NSWorkspace.icon(forFile:)` × 40 | lazy handle only | 51 ms, +0.2 MB |
| Rasterise those to 64 px | | 522 ms (13 ms each), +2.3 MB |

- Scan the directories. It is faster than LaunchServices, uses public APIs, and does not return helper apps, simulators and framework-embedded apps that then need filtering. The public LaunchServices calls only answer "which apps open this URL or type", not "list all apps". The usual public route to a full list is a Spotlight query, which is unavailable here.
- Keep apps current with the same FSEvents stream (add the app folders as paths); no polling.
- Cache name, bundle ID and path in a small file so launch does not pay the 100–135 ms metadata cost.
- Icons are the expensive part at 13 ms each. Rasterise only rows that become visible, off the main thread, and keep a disk cache of small images keyed by bundle path and mtime. Keep an in-memory LRU of a few dozen. Use the generic document icon per file type (cached by extension) for file rows, not per-file thumbnails.

## 6. Permissions

Observed on this Mac from a process without Full Disk Access:

- Readable without a prompt here (the host app already had grants): Desktop, Documents, Downloads, Pictures, Music, Movies, `~/Library/CloudStorage`.
- `EPERM` with no prompt: `~/Library/Mail`, `~/Library/Safari`, `~/Library/Messages`, `~/Library/Mobile Documents` (iCloud Drive), the AddressBook store, `~/.Trash`, the system TCC folder.

What a crawler triggers, per Apple's documentation and Howard Oakley's write-ups:

- One prompt each, the first time the app touches them: Desktop, Documents, Downloads, iCloud Drive, third-party cloud storage (`~/Library/CloudStorage`), removable volumes, network volumes. A naive crawl of home therefore shows three to five prompts in a row.
- Never prompt, silently denied without Full Disk Access: Mail, Messages, Safari, Trash, Time Machine backups, other apps' containers. The launcher has no reason to index any of these.
- Photos, Contacts and Calendars are separate services; their stores under `~/Library` and `~/Pictures/*.photoslibrary` should be treated as opaque bundles.
- Full Disk Access cannot be requested by an API; the user must add the app in System Settings. It replaces the per-folder prompts.
- Apps and non-protected folders (the home root, `~/Developer`, `~/Projects` and so on) need no permission at all.

Friendliest approach:

1. Ship with apps plus unprotected home folders indexed. No prompt on first use of the launcher.
2. In onboarding and in the launcher settings pane, show a "Search these folders" list with a switch per protected folder. Turning one on performs the first read, so the system prompt appears at the moment the user asked for it, with a clear purpose string (`NSDesktopFolderUsageDescription` and the others in `Info.plist`).
3. Offer Full Disk Access as an optional single step for users who want everything, with a button that opens the right Settings pane. Do not require it.
4. Never crawl a protected folder speculatively. On `EPERM`, record the folder as "not allowed" and show that state in settings; do not retry on a timer.
5. Removable and network volumes: off by default, opt in per volume.

TCC grants follow the code signature, so this must be tested from the signed bundle launched with `open`, as `AGENTS.md` already says.

## 7. Architectures

Numbers are for this Mac. "Pruned home" is 575 k entries.

| | A. No index | B. Pruned index, mmap + FSEvents | C. Whole volume, "Everything" style |
|---|---|---|---|
| What | `searchfs` or a live walk per query | Section 3 layout over home with default exclusions; flat file mapped while the launcher is in use | Same engine over the whole data volume with no exclusions, optional extra scope |
| Entries | 0 | 0.6 M (0.9 M with system folders) | 3.5 M |
| Disk | 0 | 20–32 MB | about 125 MB |
| phys_footprint added | about 0 | 1–3 MB mapped; plus overlay and directory lookup of a few MB after changes | Same, larger overlay |
| RSS while searching | about 0 | 11–17 MB of clean, discardable pages | 60–90 MB of clean pages |
| First crawl | none | 2.7 s wall, 4.3 s CPU (4 threads) | 24 s wall, 30 s CPU |
| Query (3+ chars) | 33–38 s | about 1 ms on 1 thread | 3.5–10 ms on 1 thread, 1–3 ms on 4 |
| Query (1–2 chars) | 33–38 s | 3–9 ms, or capped | 17–48 ms on 1 thread; must be capped or threaded |
| Idle cost | none | One FSEvents stream: 0.011% CPU at 5 events/s; near zero wakeups with long latency plus flush on open | Same stream but no exclusions, so every cache write is applied |
| After restart | n/a | Replay (under 2 s for 1 M IDs) or 2.7 s recrawl | Replay or 24 s recrawl |
| Permissions | Same as B | Per-folder, opt in | Needs Full Disk Access to be meaningful |

### Recommendation: B

- It meets every target with a wide margin: about 1 ms queries, 1–3 MB of counted memory, a 2.7 s rebuild that makes every failure mode cheap to recover from.
- It directly addresses the complaint about messy results: 80% of the home folder is caches, dependencies and dotfolders, and they never enter the index.
- A is ruled out by measurement. C is the same code with a different root and rule set, so it can be added later as an opt-in "search everything" scope (one index file per scope, as Cling does) without redesign.

### Build order

1. Walker: `getattrlistbulk`, 4 worker threads, pruning rules, skip `/System/Volumes` and dataless directories. Run at utility QoS; defer on low battery.
2. Index file writer and mmap reader; `munmap` after the launcher has been closed for a minute.
3. Query: tokenise, `memmem` scan, score, top-K. Runs on a background thread, cancelled by the next keystroke.
4. Apps provider: directory scan, cached metadata, lazy icon cache.
5. FSEvents watcher: persisted event ID and UUID, replay-or-recrawl at launch, long latency with flush on open.
6. Frecency table and ranking.
7. Permissions UI.

This belongs in a `kestrel-mod-launcher` crate, with the walker, FSEvents and app enumeration behind `kestrel-platform` traits (ADR-0004). It needs its own ADR for the index format and the "no Spotlight" decision.

### Crates

| Need | Choice | Reason |
|---|---|---|
| Substring search | `memchr` 2.8.4 (already in `Cargo.lock`) | Measured 1–3.5 ms; 30–50x faster than a naive loop. No size impact. |
| mmap | `memmap2` 0.9.12 (already in `Cargo.lock`), or two `libc` calls | No size impact either way. |
| Directory walk | Hand-rolled `getattrlistbulk` over `libc` (about 120 lines) | `walkdir` (in tree) and `ignore`/`jwalk` use `readdir` + `stat`, measured 1.3–2.3x slower, and are single-threaded or pull in more dependencies. |
| File events | Raw FFI to FSEvents (about 8 functions) with `core-foundation` (in tree) | `notify` and `fsevent-sys` are not in the tree; `notify` hides event IDs, which we need for resume. |
| Fuzzy matching | Hand-rolled subsequence scorer (about 100 lines) | `nucleo-matcher` is good but not in the tree, MPL-2.0, and works on UTF-32 buffers; we only need fuzzy as a fallback and for a few hundred apps. Revisit if ranking quality disappoints. |
| Threads | `std::thread::scope` | `rayon` is in the tree but not needed for 4 workers. |

## Sources

- Apple, `FSEvents.h` in the macOS 27 SDK (`sinceWhen`, device UUID, `MustScanSubDirs`, `HistoryDone`, `FullHistory`, `FSEventStreamSetExclusionPaths`, `FSEventStreamFlushSync`).
- Apple, File System Events Programming Guide: https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html
- `getattrlistbulk(2)` and `searchfs(2)` man pages: https://keith.github.io/xcode-man-pages/getattrlist.2.html , https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/searchfs.2.html
- Thomas Tempelmann on `searchfs` and scan methods on APFS: https://blog.tempel.org/2019/04/ , http://blog.tempel.org/2017/07/apfs-and-fast-catalog-search.html
- sveinbjornt/searchfs: https://github.com/sveinbjornt/searchfs
- Cling (design notes in README): https://github.com/FuzzyIdeas/Cling
- Alfred and Spotlight: https://www.alfredapp.com/help/troubleshooting/indexing/spotlight/
- voidtools Everything FAQ: https://www.voidtools.com/faq/
- plocate: https://plocate.sesse.net/ (figures via https://github.com/danielb2/plocate)
- nucleo: https://github.com/helix-editor/nucleo ; frizbee: https://github.com/saghen/frizbee
- Howard Oakley on TCC and protected folders: https://eclecticlight.co/2025/11/08/explainer-permissions-privacy-and-tcc/ , https://eclecticlight.co/2020/01/16/a-guide-to-catalinas-privacy-protection-3-new-protected-locations/
- Kestrel ADR-0003, ADR-0004, ADR-0005, ADR-0014.
