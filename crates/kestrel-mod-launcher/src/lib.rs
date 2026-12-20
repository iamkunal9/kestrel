//! Search engine for the Kestrel launcher (ADR-0072).
//!
//! The engine keeps a pruned index of the user's files in one flat file that is
//! memory-mapped read-only (it does not count toward phys_footprint, ADR-0014), plus a
//! small in-memory overlay of changes since the file was written. Queries scan the
//! lowercase names section with `memchr::memmem`.
//!
//! Every OS call goes through [`FsOps`], so the engine is testable with temp
//! directories and fakes; [`SystemFs`] is the real implementation over
//! `kestrel_platform::fsindex`.
//!
//! - [`rules`]: crawl exclusions (dot-dirs, `node_modules`, `~/Library`, bundles as leaves).
//! - [`index`]: the on-disk format, writer and validating reader.
//! - [`overlay`]: added entries and tombstones since the file was written; compaction.
//! - [`query`]: tokenising, matching, scoring, top-K, fuzzy fallback.
//! - [`apps`]: fuzzy and acronym matching over installed apps.
//! - [`frecency`]: decayed open counts, persisted as a small JSON file.
//! - [`engine`]: the orchestration API the UI calls.

pub mod apps;
pub mod engine;
pub mod frecency;
pub mod fs;
pub mod index;
pub mod overlay;
pub mod query;
pub mod rules;

#[cfg(test)]
pub(crate) mod testfs;

pub use engine::{Engine, Hit, HitKind};
pub use fs::{FsOps, SystemFs};
pub use rules::Rules;
