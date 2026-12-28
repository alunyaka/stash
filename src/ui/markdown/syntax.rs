//! Small, bounded lexer for labeled Markdown fences. Offsets always refer to
//! the original UTF-8 string so selection and clipboard data remain verbatim.
use super::{Color32, FontId, LayoutJob, Palette, TextFormat};
use crate::ui::theme::mix;

const MAX_BYTES: usize = 64 * 1024;
const MAX_SECTIONS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Script,
    Python,
    Sql,
    Json,
    Shell,
}

impl Language {
    fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Self::Rust,
            "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Self::Script,
            "py" | "python" | "python3" => Self::Python,
            "sql" | "postgresql" | "mysql" | "sqlite" | "tsql" => Self::Sql,
            "json" => Self::Json,
            "sh" | "bash" | "zsh" | "shell" => Self::Shell,
            _ => return None,
        })
    }

    fn keyword(self, word: &str) -> bool {
        let words = match self {
            Self::Rust => {
                "as async await break const continue crate dyn else enum extern false fn \
                           for if impl in let loop match mod move mut pub ref return self Self \
                           static struct super trait true type unsafe use where while"
            }
            Self::Script => {
                "as async await break case catch class const continue default delete \
                             do else export extends false finally for from function if implements \
                             import in instanceof interface let new null of private public return \
                             static switch this throw true try type typeof undefined var void while"
            }
            Self::Python => {
                "and as assert async await break case class continue def del elif else \
                             except False finally for from global if import in is lambda match \
                             None nonlocal not or pass raise return True try while with yield"
            }
            Self::Sql => {
                "add all alter and as asc avg begin between by case cast commit count \
                          create cross database default delete desc distinct drop else end except \
                          exists false foreign from full group having in index inner insert into \
                          is join key left like limit max min not null offset on or order outer \
                          over partition primary references right returning rollback select set \
                          sum table then top true union update values view when where with"
            }
            Self::Json => "true false null",
            Self::Shell => {
                "case do done echo elif else esac exit export fi for function if in \
                            local printf return set then until while"
            }
        };
        words.split_ascii_whitespace().any(|kw| {
            if self == Self::Sql {
                kw.eq_ignore_ascii_case(word)
            } else {
                kw == word
            }
        })
    }
}

fn quoted(text: &str, delimiter: char, lang: Language) -> usize {
    let triple =
        lang == Language::Python && (text.starts_with("'''") || text.starts_with("\"\"\""));
    let len = if triple { 3 } else { 1 };
    let end = &text[..len];
    let mut remaining = &text[len..];
    while !remaining.is_empty() {
        if let Some(after) = remaining.strip_prefix(end) {
            if let Some(rest) = after.strip_prefix(end).filter(|_| lang == Language::Sql) {
                remaining = rest;
                continue;
            }
            return text.len() - after.len();
        }
        let ch = remaining.chars().next().unwrap();
        if ch == '\n' && len == 1 && delimiter != '`' {
            break;
        }
        remaining = &remaining[ch.len_utf8()..];
        if ch == '\\' && lang != Language::Sql {
            if let Some(escaped) = remaining.chars().next() {
                remaining = &remaining[escaped.len_utf8()..];
            }
        }
    }
    text.len() - remaining.len()
}

fn word_len(text: &str) -> usize {
    text.find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(text.len())
}

fn token(text: &str, lang: Language, palette: &Palette) -> (usize, Color32) {
    use Language::*;
    let c = text.chars().next().unwrap();
    let slash = matches!(lang, Rust | Script);
    let comment = (slash && text.starts_with("//"))
        || (lang == Sql && text.starts_with("--"))
        || (matches!(lang, Python | Shell) && c == '#');
    if comment {
        return (text.find('\n').unwrap_or(text.len()), palette.muted);
    }
    if slash || lang == Sql {
        if let Some(rest) = text.strip_prefix("/*") {
            return (rest.find("*/").map_or(text.len(), |i| i + 4), palette.muted);
        }
    }

    // Treat Rust lifetimes as identifiers, not unterminated character literals.
    if lang == Rust && c == '\'' {
        let end = 1 + word_len(&text[1..]);
        if end > 1 && !text[end..].starts_with('\'') {
            return (end, palette.ink);
        }
    }
    let string = c == '"'
        || (c == '\'' && lang != Json)
        || (c == '`' && matches!(lang, Script | Sql | Shell));
    if string {
        let n = quoted(text, c, lang);
        if lang == Json && text[n..].trim_start().starts_with(':') {
            return (n, mix(palette.accent, palette.ink, 25));
        }
        let color = if palette.dark {
            Color32::from_rgb(146, 213, 173)
        } else {
            Color32::from_rgb(18, 106, 76)
        };
        return (n, color);
    }
    if c.is_ascii_digit() {
        let n = text
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
            .unwrap_or(text.len());
        return (n, mix(palette.gold, palette.ink, 25));
    }
    if lang == Shell && c == '$' {
        return (1 + word_len(&text[1..]), mix(palette.gold, palette.ink, 25));
    }
    if c.is_alphabetic() || c == '_' {
        let n = word_len(text);
        if lang.keyword(&text[..n]) {
            return (n, mix(palette.accent, palette.ink, 25));
        }
        return (n, palette.ink);
    }
    (c.len_utf8(), palette.ink)
}

pub(super) fn highlight(name: &str, code: &str, colors: &Palette) -> LayoutJob {
    let format = |color| TextFormat {
        font_id: FontId::monospace(14.),
        line_height: Some(21.),
        color,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    let mut plain = 0;
    if let Some(lang) = Language::parse(name).filter(|_| code.len() <= MAX_BYTES) {
        let mut i = 0;
        while i < code.len() && job.sections.len() + 2 < MAX_SECTIONS {
            let (len, color) = token(&code[i..], lang, colors);
            if color != colors.ink {
                if plain < i {
                    job.append(&code[plain..i], 0., format(colors.ink));
                }
                job.append(&code[i..i + len], 0., format(color));
                plain = i + len;
            }
            i += len;
        }
    }
    if plain < code.len() || code.is_empty() {
        job.append(&code[plain..], 0., format(colors.ink));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognized_languages_preserve_the_entire_source() {
        let c = crate::ui::by_id("dark").colors(None);
        for (lang, text, marked) in [
            ("SQL", "SELECT 'it''s -- text';", "'it''s -- text'"),
            ("rs", "fn read<'a>(s: &'a str) { /* hi */ }", "/* hi */"),
            ("ts", "const s = `// in a string`", "`// in a string`"),
            ("javascript", "let x = 4; // hi", "// hi"),
            (
                "python",
                "def f():\n    s = '''# Два\nряда'''",
                "'''# Два\nряда'''",
            ),
            ("json", r##"{"note":"#тег", "done":false}"##, "false"),
            ("bash", "echo $HOME # путь", "$HOME"),
        ] {
            let job = highlight(lang, text, &c);
            assert_eq!(job.text, text);
            assert!(
                job.sections.iter().any(|section| {
                    &job.text[section.byte_range.clone()] == marked && section.format.color != c.ink
                }),
                "{lang}"
            );
        }
    }

    #[test]
    fn unknown_and_oversized_blocks_stay_plain_and_dense_blocks_are_bounded() {
        let c = crate::ui::by_id("light").colors(None);
        let long = "let x = 1;\n".repeat(7000);
        for (lang, text) in [("plain", "SELECT 12"), ("rust", long.as_str())] {
            let job = highlight(lang, text, &c);
            assert_eq!(job.sections.len(), 1);
            assert_eq!(job.text, text);
            assert_eq!(job.sections[0].format.color, c.ink);
        }
        let dense = "1,".repeat(8000);
        let job = highlight("json", &dense, &c);
        assert!(job.sections.len() <= MAX_SECTIONS);
        assert_eq!(job.text, dense);
    }
}
