//! The unified "recent items" model shown in the popover feed and search results.

use std::time::SystemTime;

/// Which tab of the popover an item belongs to (All / Clips / Voice / Shots).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedKind {
    Clip,
    Voice,
    Shot,
    Command,
}

impl FeedKind {
    pub const TABS: [Option<FeedKind>; 4] =
        [None, Some(Self::Clip), Some(Self::Voice), Some(Self::Shot)];

    pub fn tab_label(kind: Option<FeedKind>) -> &'static str {
        match kind {
            None => "All",
            Some(Self::Clip) => "Clips",
            Some(Self::Voice) => "Voice",
            Some(Self::Shot) => "Shots",
            Some(Self::Command) => "Commands",
        }
    }
}

/// One row in the mixed history feed. Produced by modules, rendered by the shell.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedItem {
    /// Owning module id, e.g. `"clipboard"`.
    pub module: &'static str,
    /// Module-local stable key used to act on the item.
    pub key: u64,
    pub kind: FeedKind,
    /// Icon name from `kestrel-ui`'s icon set.
    pub icon: &'static str,
    pub title: String,
    pub subtitle: String,
    pub at: SystemTime,
    pub pinned: bool,
}

/// Newest first, pinned items do not jump the queue (matches the design's feed).
pub fn merge_recent(
    mut items: Vec<FeedItem>,
    kind: Option<FeedKind>,
    limit: usize,
) -> Vec<FeedItem> {
    if let Some(k) = kind {
        items.retain(|i| i.kind == k);
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.at));
    items.truncate(limit);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn item(kind: FeedKind, secs: u64) -> FeedItem {
        FeedItem {
            module: "t",
            key: secs,
            kind,
            icon: "text",
            title: String::new(),
            subtitle: String::new(),
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            pinned: false,
        }
    }

    #[test]
    fn merges_newest_first_and_filters() {
        let items = vec![
            item(FeedKind::Clip, 1),
            item(FeedKind::Voice, 3),
            item(FeedKind::Clip, 2),
        ];
        let all = merge_recent(items.clone(), None, 10);
        assert_eq!(all.iter().map(|i| i.key).collect::<Vec<_>>(), [3, 2, 1]);
        let clips = merge_recent(items, Some(FeedKind::Clip), 1);
        assert_eq!(clips.iter().map(|i| i.key).collect::<Vec<_>>(), [2]);
    }
}
