//! Portable keyboard chords ("cmd-shift-v") and their display form ("⌘⇧V").

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// A global shortcut: modifiers plus one key name (`"v"`, `"space"`, `"1"`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub mods: Mods,
    pub key: String,
}

impl Chord {
    /// Parse GPUI-style strings: `"cmd-shift-v"`, `"alt-space"`, `"ctrl-alt-cmd-o"`.
    pub fn parse(s: &str) -> Option<Chord> {
        let mut mods = Mods::default();
        let mut key = None;
        for part in s.split('-').map(str::trim).filter(|p| !p.is_empty()) {
            match part {
                "cmd" | "super" | "win" => mods.cmd = true,
                "shift" => mods.shift = true,
                "alt" | "opt" | "option" => mods.alt = true,
                "ctrl" | "control" => mods.ctrl = true,
                k if key.is_none() => key = Some(k.to_ascii_lowercase()),
                _ => return None,
            }
        }
        let key = key?;
        crate::keys::key_code(&key)?;
        Some(Chord { mods, key })
    }

    /// macOS-style label in Apple's modifier order: ⌃⌥⇧⌘ then the key.
    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.mods.ctrl {
            s.push('⌃');
        }
        if self.mods.alt {
            s.push('⌥');
        }
        if self.mods.shift {
            s.push('⇧');
        }
        if self.mods.cmd {
            s.push('⌘');
        }
        match self.key.as_str() {
            "space" => s.push_str("Space"),
            "enter" => s.push('↩'),
            "escape" => s.push_str("Esc"),
            k => s.push_str(&k.to_ascii_uppercase()),
        }
        s
    }
}

/// macOS virtual key codes (kVK_*, ANSI layout) for keys allowed in global shortcuts.
pub fn key_code(key: &str) -> Option<u32> {
    const LETTERS: &[(char, u32)] = &[
        ('a', 0),
        ('s', 1),
        ('d', 2),
        ('f', 3),
        ('h', 4),
        ('g', 5),
        ('z', 6),
        ('x', 7),
        ('c', 8),
        ('v', 9),
        ('b', 11),
        ('q', 12),
        ('w', 13),
        ('e', 14),
        ('r', 15),
        ('y', 16),
        ('t', 17),
        ('1', 18),
        ('2', 19),
        ('3', 20),
        ('4', 21),
        ('6', 22),
        ('5', 23),
        ('9', 25),
        ('7', 26),
        ('8', 28),
        ('0', 29),
        ('o', 31),
        ('u', 32),
        ('i', 34),
        ('p', 35),
        ('l', 37),
        ('j', 38),
        ('k', 40),
        ('n', 45),
        ('m', 46),
    ];
    match key {
        "space" => Some(49),
        "enter" => Some(36),
        "escape" => Some(53),
        "tab" => Some(48),
        "," => Some(43),
        "." => Some(47),
        "/" => Some(44),
        k if k.chars().count() == 1 => {
            let c = k.chars().next()?;
            LETTERS.iter().find(|(l, _)| *l == c).map(|(_, code)| *code)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_labels() {
        let c = Chord::parse("cmd-shift-v").unwrap();
        assert!(c.mods.cmd && c.mods.shift && !c.mods.alt);
        assert_eq!(c.label(), "⇧⌘V");
        assert_eq!(Chord::parse("alt-space").unwrap().label(), "⌥Space");
        assert_eq!(Chord::parse("ctrl-alt-cmd-o").unwrap().label(), "⌃⌥⌘O");
        assert!(Chord::parse("cmd-shift").is_none());
        assert!(Chord::parse("cmd-f13").is_none());
        assert!(Chord::parse("cmd-a-b").is_none());
    }
}
