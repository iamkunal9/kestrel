//! Grouping, filtering and keyboard selection for the launcher list (ADR-0073). Pure, so
//! it is unit-tested without a window.

use crate::HitKind;

/// The filter chips: All / Apps / Files & Folders / Kestrel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Apps,
    Files,
    Kestrel,
}

impl Filter {
    pub const ALL: [Filter; 4] = [Filter::All, Filter::Apps, Filter::Files, Filter::Kestrel];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "Everything",
            Filter::Apps => "Apps",
            Filter::Files => "Files & Folders",
            Filter::Kestrel => "Kestrel",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|f| *f == self).unwrap_or(0)
    }

    /// Tab / ⇧Tab cycling.
    pub fn cycle(self, back: bool) -> Filter {
        let n = Self::ALL.len();
        let i = self.index();
        Self::ALL[if back { (i + n - 1) % n } else { (i + 1) % n }]
    }

    /// ⌘1–⌘4.
    pub fn from_digit(d: u32) -> Option<Filter> {
        Self::ALL.get((d as usize).checked_sub(1)?).copied()
    }

    fn shows(self, s: Section) -> bool {
        matches!(
            (self, s),
            (Filter::All, _)
                | (Filter::Apps, Section::Apps)
                | (Filter::Files, Section::Files)
                | (Filter::Kestrel, Section::Commands)
        )
    }
}

/// Result groups, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Apps,
    Files,
    Commands,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Apps => "Applications",
            Section::Files => "Files & Folders",
            Section::Commands => "Kestrel Commands",
        }
    }

    pub fn of(kind: HitKind) -> Section {
        match kind {
            HitKind::App => Section::Apps,
            HitKind::Folder | HitKind::Bundle | HitKind::File => Section::Files,
        }
    }
}

/// Rows per section: a few of each under All, more when a chip narrows to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub apps: usize,
    pub files: usize,
    pub commands: usize,
    /// Any section when it is the only one shown.
    pub single: usize,
}

pub const CAPS: Caps = Caps {
    apps: 5,
    files: 10,
    commands: 5,
    single: 40,
};

/// One line of the list: a section header or an item (index into the file hits or the
/// matching commands).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Header(Section),
    Hit(usize),
    Command(usize),
}

impl Row {
    pub fn selectable(self) -> bool {
        !matches!(self, Row::Header(_))
    }
}

/// What can be done with a row (↵ does the first; ⌘K lists them all).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Reveal,
    CopyPath,
    CopyName,
    /// Run a Kestrel command.
    Run,
}

impl Action {
    pub fn of(row: Row) -> &'static [Action] {
        match row {
            Row::Hit(_) => &[
                Action::Open,
                Action::Reveal,
                Action::CopyPath,
                Action::CopyName,
            ],
            Row::Command(_) => &[Action::Run],
            Row::Header(_) => &[],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Open => "Open",
            Action::Reveal => "Show in Finder",
            Action::CopyPath => "Copy Path",
            Action::CopyName => "Copy Name",
            Action::Run => "Run Command",
        }
    }

    /// Its shortcut in the launcher ("" = only in the menu).
    pub fn keys(self) -> &'static str {
        match self {
            Action::Open | Action::Run => "↵",
            Action::Reveal => "⌘↵",
            Action::CopyPath => "⇧⌘C",
            Action::CopyName => "",
        }
    }
}

/// Group hits (best first, as the engine returned them) and commands into sections in the
/// order Applications, Files & Folders, Kestrel Commands, narrowed by `filter`.
pub fn layout(kinds: &[HitKind], commands: usize, filter: Filter, caps: Caps) -> Vec<Row> {
    let cap = |normal: usize| {
        if filter == Filter::All {
            normal
        } else {
            caps.single
        }
    };
    let mut rows = Vec::new();
    for (section, normal) in [(Section::Apps, caps.apps), (Section::Files, caps.files)] {
        if !filter.shows(section) {
            continue;
        }
        let items: Vec<usize> = kinds
            .iter()
            .enumerate()
            .filter(|(_, k)| Section::of(**k) == section)
            .map(|(i, _)| i)
            .take(cap(normal))
            .collect();
        if !items.is_empty() {
            rows.push(Row::Header(section));
            rows.extend(items.into_iter().map(Row::Hit));
        }
    }
    if filter.shows(Section::Commands) && commands > 0 {
        rows.push(Row::Header(Section::Commands));
        rows.extend((0..commands.min(cap(caps.commands))).map(Row::Command));
    }
    rows
}

/// Number of selectable rows.
pub fn item_count(rows: &[Row]) -> usize {
    rows.iter().filter(|r| r.selectable()).count()
}

/// Position in `rows` of the `n`th selectable row.
pub fn row_of_item(rows: &[Row], n: usize) -> Option<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, r)| r.selectable())
        .nth(n)
        .map(|(i, _)| i)
}

/// ↑/↓ with wrap-around over `count` items.
pub fn step(selected: usize, down: bool, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let s = selected.min(count - 1);
    if down {
        (s + 1) % count
    } else {
        (s + count - 1) % count
    }
}

/// `path` with the home folder shortened to `~`.
pub fn tilde(path: &std::path::Path, home: &std::path::Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HitKind::*;

    #[test]
    fn enter_does_the_first_action() {
        assert_eq!(Action::of(Row::Hit(0))[0], Action::Open);
        assert!(Action::of(Row::Hit(0)).contains(&Action::Reveal));
        assert_eq!(Action::of(Row::Command(3)), [Action::Run]);
        assert!(Action::of(Row::Header(Section::Apps)).is_empty());
    }

    #[test]
    fn groups_in_section_order_whatever_the_ranking() {
        // Engine order: a file outranks an app.
        let kinds = [File, App, Folder, App, Bundle];
        let rows = layout(&kinds, 2, Filter::All, CAPS);
        assert_eq!(
            rows,
            [
                Row::Header(Section::Apps),
                Row::Hit(1),
                Row::Hit(3),
                Row::Header(Section::Files),
                Row::Hit(0),
                Row::Hit(2),
                Row::Hit(4),
                Row::Header(Section::Commands),
                Row::Command(0),
                Row::Command(1),
            ]
        );
        assert_eq!(item_count(&rows), 7);
        assert_eq!(row_of_item(&rows, 0), Some(1));
        assert_eq!(row_of_item(&rows, 2), Some(4));
        assert_eq!(row_of_item(&rows, 6), Some(9));
        assert_eq!(row_of_item(&rows, 7), None);
    }

    #[test]
    fn chips_narrow_and_raise_the_cap() {
        let kinds = vec![File; 30];
        let all = layout(&kinds, 9, Filter::All, CAPS);
        assert_eq!(item_count(&all), CAPS.files + CAPS.commands);
        let files = layout(&kinds, 9, Filter::Files, CAPS);
        assert_eq!(files[0], Row::Header(Section::Files));
        assert_eq!(item_count(&files), 30);
        assert!(layout(&kinds, 9, Filter::Apps, CAPS).is_empty());
        let cmds = layout(&kinds, 9, Filter::Kestrel, CAPS);
        assert_eq!(cmds[0], Row::Header(Section::Commands));
        assert_eq!(item_count(&cmds), 9);
        // Empty sections get no header.
        assert_eq!(layout(&[App], 0, Filter::All, CAPS).len(), 2);
    }

    #[test]
    fn selection_wraps() {
        assert_eq!(step(0, true, 3), 1);
        assert_eq!(step(2, true, 3), 0);
        assert_eq!(step(0, false, 3), 2);
        assert_eq!(step(9, false, 3), 1, "clamped first");
        assert_eq!(step(0, true, 0), 0);
    }

    #[test]
    fn filter_cycling_and_digits() {
        assert_eq!(Filter::All.cycle(false), Filter::Apps);
        assert_eq!(Filter::Kestrel.cycle(false), Filter::All);
        assert_eq!(Filter::All.cycle(true), Filter::Kestrel);
        assert_eq!(Filter::from_digit(3), Some(Filter::Files));
        assert_eq!(Filter::from_digit(0), None);
        assert_eq!(Filter::from_digit(5), None);
    }

    #[test]
    fn labels() {
        let home = std::path::Path::new("/Users/u");
        assert_eq!(tilde(&home.join("a/b.txt"), home), "~/a/b.txt");
        assert_eq!(tilde(home, home), "~");
        assert_eq!(
            tilde(std::path::Path::new("/Applications/X.app"), home),
            "/Applications/X.app"
        );
    }
}
