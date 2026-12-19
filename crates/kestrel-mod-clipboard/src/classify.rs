//! Content heuristics (research 03 §8): Link / Shell / Code / Text, the detail label
//! ("Shell Command", "Rust Snippet"), and RTF/HTML → plain text for clips without a
//! plain-text representation. Biased towards Text when unsure.

use crate::store::Kind;

const TERMINALS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "dev.warp.Warp-Stable",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
    "org.alacritty",
];

const EDITORS: &[&str] = &[
    "com.microsoft.VSCode",
    "com.todesktop.230313mzl4w4u92",
    "dev.zed.Zed",
    "com.apple.dt.Xcode",
    "com.sublimetext.",
    "com.jetbrains.",
    "com.panic.Nova",
];

const SHELL_WORDS: &[&str] = &[
    "cargo",
    "git",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "bun",
    "brew",
    "docker",
    "kubectl",
    "ls",
    "cd",
    "cat",
    "grep",
    "rg",
    "sed",
    "awk",
    "curl",
    "wget",
    "ssh",
    "scp",
    "make",
    "python",
    "python3",
    "pip",
    "pip3",
    "go",
    "rustup",
    "caffeinate",
    "open",
    "defaults",
    "launchctl",
    "sudo",
    "chmod",
    "chown",
    "mkdir",
    "rm",
    "cp",
    "mv",
    "tar",
    "zip",
    "unzip",
    "ffmpeg",
    "jq",
    "echo",
    "export",
    "touch",
    "find",
    "xargs",
    "head",
    "tail",
    "less",
    "man",
    "which",
    "kill",
    "killall",
    "ps",
    "top",
    "pmset",
    "codesign",
    "xcrun",
    "swift",
    "node",
    "deno",
    "uv",
    "gh",
    "terraform",
];

fn first_token_is_command(line: &str) -> bool {
    let mut words = line.trim_start_matches("$ ").split_whitespace().peekable();
    while let Some(w) = words.peek() {
        if *w == "sudo" || *w == "env" || w.contains('=') {
            words.next();
        } else {
            break;
        }
    }
    let Some(first) = words.next() else {
        return false;
    };
    if first.starts_with("./") || first.starts_with("~/") {
        return true;
    }
    if !SHELL_WORDS.contains(&first) {
        return false;
    }
    // English-looking words need shell punctuation too ("open the door" is prose).
    const AMBIGUOUS: &[&str] = &[
        "open", "find", "make", "top", "touch", "kill", "less", "which", "head", "tail", "man",
        "echo", "go", "cat", "export", "cd", "cp", "mv", "ls", "ps", "rm",
    ];
    let line = line.trim_end();
    let sentence = line.ends_with('.') || line.ends_with('?') || line.ends_with('!');
    !sentence
        && (!AMBIGUOUS.contains(&first) || line.contains(['-', '/', '|', '>', '=', '~', '$', '*']))
}

/// Whether `text` is a single URL token (used for Link and tracking-param stripping).
pub fn is_url(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.len() > 4096 || t.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    ["http://", "https://", "ftp://", "mailto:", "file://"]
        .iter()
        .any(|p| lower.starts_with(p) && lower.len() > p.len())
        || (lower.starts_with("www.") && lower[4..].contains('.'))
}

pub fn classify(text: &str, app_id: &str) -> Kind {
    let t = text.trim();
    if t.is_empty() {
        return Kind::Text;
    }
    if is_url(t) {
        return Kind::Link;
    }
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
    let from_terminal = TERMINALS.contains(&app_id);
    if lines.len() <= 3 {
        let pipes = [" | ", " && ", " --", " -"].iter().any(|p| t.contains(p));
        if lines.iter().all(|l| first_token_is_command(l))
            || (from_terminal && lines.len() == 1 && t.len() < 300)
            || (pipes && first_token_is_command(lines[0]))
        {
            return Kind::Shell;
        }
    }
    if code_score(t, app_id) >= 3 {
        return Kind::Code;
    }
    Kind::Text
}

fn code_score(t: &str, app_id: &str) -> u32 {
    let mut score = 0;
    if EDITORS.iter().any(|e| app_id.starts_with(e)) {
        score += 2;
    }
    let ends = t
        .lines()
        .filter(|l| {
            let l = l.trim_end();
            l.ends_with(';') || l.ends_with('{') || l.ends_with('}')
        })
        .count();
    score += ends.min(3) as u32;
    const KEYWORDS: &[&str] = &[
        "fn ",
        "let ",
        "const ",
        "def ",
        "class ",
        "import ",
        "#include",
        "func ",
        "pub ",
        "=>",
        "->",
        "::",
        "</",
        "return ",
        "function ",
    ];
    score += KEYWORDS.iter().filter(|k| t.contains(*k)).count().min(3) as u32;
    let indented = t
        .lines()
        .filter(|l| l.starts_with("  ") || l.starts_with('\t'))
        .count();
    if indented >= 2 {
        score += 1;
    }
    let symbols = t.chars().filter(|c| "{}[]();=<>".contains(*c)).count();
    let letters = t.chars().filter(|c| c.is_alphabetic()).count().max(1);
    if symbols as f32 / letters as f32 > 0.08 {
        score += 1;
    }
    score
}

/// Detail-pane label, e.g. "Shell Command", "Rust Snippet".
pub fn label(kind: Kind, text: &str) -> &'static str {
    match kind {
        Kind::Shell => "Shell Command",
        Kind::Link => "Link",
        Kind::Image => "Image",
        Kind::Files => "Files",
        Kind::Text => "Text",
        Kind::Code => {
            let t = text.trim_start();
            if (t.starts_with('{') || t.starts_with('['))
                && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
            {
                "JSON"
            } else if text.contains("fn ") && (text.contains("let ") || text.contains("::"))
                || text.contains("impl ")
                || text.contains("pub fn")
            {
                "Rust Snippet"
            } else if text.contains("def ") || (text.contains("import ") && text.contains(':')) {
                "Python Snippet"
            } else if text.contains("=>") || text.contains("function ") || text.contains("const ") {
                "JavaScript Snippet"
            } else {
                "Code Snippet"
            }
        }
    }
}

/// Very small RTF → text: drops groups like `{\fonttbl …}`, control words and `\'hh`
/// escapes (Latin-1), keeps `\par`/`\line` as newlines and `\tab` as tabs.
pub fn rtf_to_plain(rtf: &str) -> String {
    let b = rtf.as_bytes();
    let mut out = String::new();
    // Depth at which an ignorable destination started (None = emitting).
    let mut skip_from: Option<usize> = None;
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' => {
                depth += 1;
                i += 1;
                if skip_from.is_none() {
                    let rest = &rtf[i..];
                    const IGNORE: &[&str] = &[
                        "\\*",
                        "\\fonttbl",
                        "\\colortbl",
                        "\\stylesheet",
                        "\\info",
                        "\\expandedcolortbl",
                        "\\pict",
                    ];
                    if IGNORE.iter().any(|p| rest.starts_with(p)) {
                        skip_from = Some(depth);
                    }
                }
            }
            b'}' => {
                if skip_from == Some(depth) {
                    skip_from = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&c) = b.get(i) else { break };
                if c == b'\'' {
                    let hex = rtf
                        .get(i + 1..i + 3)
                        .and_then(|h| u8::from_str_radix(h, 16).ok());
                    if let (Some(v), None) = (hex, skip_from) {
                        out.push(char::from(v));
                    }
                    i += 3;
                } else if c.is_ascii_alphabetic() {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = &rtf[start..i];
                    let num_start = i;
                    if i < b.len() && (b[i] == b'-' || b[i].is_ascii_digit()) {
                        i += 1;
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    let num = rtf[num_start..i].parse::<i32>().ok();
                    if i < b.len() && b[i] == b' ' {
                        i += 1;
                    }
                    if skip_from.is_none() {
                        match word {
                            "par" | "line" => out.push('\n'),
                            "tab" => out.push('\t'),
                            "u" => {
                                if let Some(ch) = num
                                    .map(|n| if n < 0 { n + 65536 } else { n } as u32)
                                    .and_then(char::from_u32)
                                {
                                    out.push(ch);
                                }
                                // Skip the one-char ANSI fallback that follows \uN.
                                if i < b.len() && b[i] != b'\\' && b[i] != b'{' && b[i] != b'}' {
                                    i += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    if skip_from.is_none() {
                        match c {
                            b'\n' | b'\r' => out.push('\n'),
                            b'~' => out.push(' '),
                            b'\\' | b'{' | b'}' => out.push(char::from(c)),
                            _ => {}
                        }
                    }
                    i += 1;
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                let ch = rtf[i..].chars().next().unwrap_or(' ');
                if skip_from.is_none() {
                    out.push(ch);
                }
                i += ch.len_utf8();
            }
        }
    }
    out.trim().to_owned()
}

/// Strip tags and decode the common entities; block elements become newlines.
pub fn html_to_plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut skip_until: Option<&str> = None;
    while let Some(lt) = rest.find('<') {
        if skip_until.is_none() {
            out.push_str(&rest[..lt]);
        }
        let after = &rest[lt + 1..];
        let Some(gt) = after.find('>') else {
            rest = "";
            break;
        };
        let tag = after[..gt].trim().to_ascii_lowercase();
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        match skip_until {
            Some(end) if tag.starts_with('/') && name == end => skip_until = None,
            Some(_) => {}
            None if name == "script" || name == "style" || name == "head" => {
                if !tag.starts_with('/') {
                    skip_until = Some(match name.as_str() {
                        "script" => "script",
                        "style" => "style",
                        _ => "head",
                    });
                }
            }
            None => {
                if matches!(
                    name.as_str(),
                    "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "pre"
                ) && !out.ends_with('\n')
                    && !out.is_empty()
                {
                    out.push('\n');
                }
            }
        }
        rest = &after[gt + 1..];
    }
    if skip_until.is_none() {
        out.push_str(rest);
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    decoded.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert_eq!(
            classify("https://github.com/zed-industries/zed", ""),
            Kind::Link
        );
        assert_eq!(classify("  www.example.com/a  ", ""), Kind::Link);
        assert_eq!(classify("see https://x.y for more", ""), Kind::Text);
        assert!(!is_url("https://"));
    }

    #[test]
    fn shell_commands() {
        assert_eq!(
            classify("cargo build --release --target aarch64-apple-darwin", ""),
            Kind::Shell
        );
        assert_eq!(classify("$ sudo pmset -g assertions", ""), Kind::Shell);
        assert_eq!(classify("caffeinate -d -i -t 3600", ""), Kind::Shell);
        assert_eq!(
            classify("anything typed here", "com.googlecode.iterm2"),
            Kind::Shell
        );
        assert_eq!(
            classify("open the door please", "com.apple.Notes"),
            Kind::Text
        );
        assert_eq!(classify("open -a Safari", ""), Kind::Shell);
        assert_eq!(
            classify("Meet me at noon tomorrow.", "com.apple.Notes"),
            Kind::Text
        );
    }

    #[test]
    fn code_snippets() {
        let rust = "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}";
        assert_eq!(classify(rust, ""), Kind::Code);
        assert_eq!(label(Kind::Code, rust), "Rust Snippet");
        let py = "def f(x):\n    return x + 1\n";
        assert_eq!(classify(py, "dev.zed.Zed"), Kind::Code);
        assert_eq!(label(Kind::Code, py), "Python Snippet");
        assert_eq!(label(Kind::Code, "{\"a\": [1, 2]}"), "JSON");
        assert_eq!(
            classify(
                "The p99 latency spike settled after we bumped the pool.",
                ""
            ),
            Kind::Text
        );
        assert_eq!(label(Kind::Shell, "ls"), "Shell Command");
    }

    #[test]
    fn rtf_plain() {
        let rtf = r"{\rtf1\ansi\ansicpg1252{\fonttbl\f0\fswiss Helvetica;}{\colortbl;\red255\green255\blue255;}\f0\fs24 Hello \b World\b0\par caf\'e9 \u8364? end}";
        assert_eq!(rtf_to_plain(rtf), "Hello World\ncafé € end");
    }

    #[test]
    fn html_plain() {
        let html = "<html><head><style>p{}</style></head><body><p>Hello &amp; welcome</p><p>Line&nbsp;2</p><script>x()</script></body></html>";
        assert_eq!(html_to_plain(html), "Hello & welcome\nLine 2");
    }
}
