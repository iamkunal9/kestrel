# 0072. Launcher file search: own pruned index, mmap'd flat file, FSEvents; no Spotlight

- **Status:** Accepted
- **Date:** 2026-12-21
- **Amended by:** [0073](0073-launcher-window-helper-process-protected-folders.md) (rebuilds and compaction run in a helper process; no compaction at quit)

## Context
The launcher (long-term goal in AGENTS.md) needs as-you-type file search. The user keeps
Spotlight indexing disabled (`mdutil -s /` → "Indexing disabled"), so Spotlight queries,
and launchers that depend on them, find nothing. Research on this Mac (M2, 8 GB,
[`docs/research/07-launcher-file-index.md`](../research/07-launcher-file-index.md)):

- Home folder: 2.86 M entries, 80% of them in dot-folders, `node_modules`, build output,
  `~/Library` and `.git`. Pruned at crawl time: 575 k entries, built in 2.7 s on 4
  threads (`getattrlistbulk`).
- `searchfs(2)` works on APFS but takes 33–38 s per query.
- A heap-resident index breaks the 25 MB budget (ADR-0003, ADR-0014) at about 600 k
  entries; a read-only file mapping stays at 1–2 MB phys_footprint at any size (clean
  pages are not counted and can be dropped by the kernel).
- `memchr::memmem` over a lowercase names blob: about 1 ms per 3+ character query at
  575 k real names on one thread.
- FSEvents with one stream costs 0.011% CPU at 5 events/s; history replay by event ID
  resumes after a restart; past ~2 M IDs a recrawl is faster.

## Decision
Build our own index in `kestrel-mod-launcher`: a pruned crawl (dot-dirs, `node_modules`,
`target`/`build`/`dist`/`DerivedData`/`__pycache__`/`venv`/`Pods`/`vendor`, `~/Library`,
`/System/Volumes`, user exclusions; bundles as single leaves) written as one flat
little-endian file (header, `\n`-separated lowercase names, `u32` name offsets, parents,
mtimes, `u16` flags, sparse original-case table) in breadth-first order, written to a temp
file + fsync + rename and opened read-only with `memmap2`; every offset is validated on
open. Changes go into an in-memory overlay (added entries + tombstones) by re-listing the
changed directory, compacted into a new file past 20 k changes or at quit. Queries scan
the names with `memchr::memmem`. The header stores the rules hash and the FSEvents
history UUID and last event ID, so a changed rule set rebuilds and a later version can
replay history instead of recrawling.

`memchr` 2 and `memmap2` 0.9 become workspace dependencies. Both were already in
`Cargo.lock` (2.8.4 and 0.9.12, through GPUI): no new crates, no binary-size impact
(ADR-0003).

## Alternatives considered

### Option A — Spotlight (`NSMetadataQuery` / `mdfind`)
- **What:** Ask the system index, as Alfred does.
- **Pros:** No crawl, no index of our own, content search.
- **Cons:** Returns nothing while Spotlight indexing is disabled, which is this user's setup.
- **Why not:** Does not work for the user.

### Option B — No index (`searchfs` or a live walk per query)
- **What:** Search the file system at query time.
- **Pros:** Zero memory and disk.
- **Cons:** 33–38 s per `searchfs` query on APFS; a parallel walk is seconds.
- **Why not:** Ruled out by measurement.

### Option C — Heap index, SQLite/FTS, or trigram posting lists
- **What:** Keep names in RAM, or in a database, or build a trigram index (plocate).
- **Pros:** Familiar; trigram lookups scale past tens of millions of names.
- **Cons:** Heap breaks the memory budget at ~600 k entries; bundled SQLite is ~1 MB
  (rejected in ADR-0003) and slower for substring queries; trigrams roughly double the
  file and complicate updates while a plain scan is already ~1 ms.
- **Why not:** Worse on the budget metrics for no visible gain at this size.

### Option D — `notify`, `walkdir`/`ignore`, `nucleo-matcher` crates
- **What:** Off-the-shelf watcher, walker and fuzzy matcher.
- **Pros:** Less code.
- **Cons:** None is in the tree; `notify` hides event IDs (needed for replay); the walkers
  use `readdir` + `stat` (1.3–2.3x slower); `nucleo` is MPL-2.0 and works on UTF-32.
- **Why not:** ADR-0003 order (in-tree first); a ~100-line fuzzy fallback is enough.

## Consequences
- Good: ~1–4 ms queries at 600 k entries on one thread; phys_footprint stays low because
  the index is a clean file mapping; a full rebuild is a few seconds, so every failure
  (corrupt file, lost history, rule change) recovers by recrawling.
- Bad / tradeoffs: an index file of ~35–45 bytes per entry (about 20–27 MB for 600 k);
  RSS (not footprint) rises by the pages a query touches; compaction and crawl allocate
  a transient heap copy of all entries. The optional fuzzy masks cost 8 bytes per entry
  of heap while built (dropped by `Engine::trim`).
- Risks: names are matched as lowercase UTF-8 bytes without Unicode normalisation, so an
  NFD file name does not match an NFC query with accents.

## Revisit when
- The index passes ~3 M entries (whole-volume scope), or 3+ character queries exceed
  10 ms on one thread: consider threads or a trigram index.
- Spotlight becomes available and the user wants content search.

## Sources
- [`docs/research/07-launcher-file-index.md`](../research/07-launcher-file-index.md) (measurements above).
- ADR-0003, ADR-0004, ADR-0005, ADR-0014.
