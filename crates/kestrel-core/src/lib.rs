//! Platform-free building blocks shared by every Kestrel crate.
//!
//! Nothing here may depend on GPUI or OS APIs so it stays unit-testable and portable
//! (ADR-0004, ADR-0010).

pub mod feed;
pub mod format;
pub mod fuzzy;
pub mod settings;
pub mod update;

pub use feed::{FeedItem, FeedKind};
pub use fuzzy::{Match, PreparedQuery, score};
pub use settings::Settings;
