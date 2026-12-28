//! YARA-specific tokens. Strings, comments and numbers share the bounded
//! Markdown lexer. No rule or pattern is compiled or executed.
use super::{quoted, token, word_len, CodeColors, Color32, Language};

pub(super) const KEYWORDS: &str =
    "all and any ascii at base64 base64wide condition contains defined endswith entrypoint \
     false filesize for fullword global icontains iendswith iequals import in include \
     istartswith matches meta nocase none not of or private rule startswith strings them \
     true wide xor";

fn skip(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        if let Some(line) = text.strip_prefix("//") {
            text = line.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(comment) = text.strip_prefix("/*") {
            text = comment.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            return text;
        }
    }
}

// Only infer the language for a rule declaration followed by a section.
// "rule" or a lone "condition:" can easily occur in other snippets.
pub(super) fn detect(prefix: &str) -> bool {
    let mut text = skip(prefix.trim_start_matches('\u{feff}'));
    loop {
        let (word, rest) = text.split_at(word_len(text));
        text = skip(rest);
        match word {
            "import" | "include" if text.starts_with('"') => {
                text = skip(&text[quoted(text, '"', Language::Yara)..]);
            }
            "private" | "global" => {}
            "rule" => break,
            _ => return false,
        }
    }
    if word_len(text) == 0 {
        return false;
    }
    text = skip(&text[word_len(text)..]);
    if let Some(tags) = text.strip_prefix(':') {
        text = skip(tags);
        while word_len(text) > 0 {
            text = skip(&text[word_len(text)..]);
        }
    }
    let Some(body) = text.strip_prefix('{').map(skip) else {
        return false;
    };
    let (section, rest) = body.split_at(word_len(body));
    matches!(section, "meta" | "strings" | "condition") && skip(rest).starts_with(':')
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Normal,
    RuleName,
    Assigned,
    Hex,
}

impl State {
    pub(super) fn next(&mut self, text: &str, p: &CodeColors) -> (usize, Color32) {
        let c = text.chars().next().unwrap();
        if c.is_whitespace() || text.starts_with("//") || text.starts_with("/*") {
            return token(text, Language::Yara, p);
        }
        let previous = std::mem::take(self);
        // The outer rule body also uses braces. Only an assignment starts
        // a hex pattern. Stop at comments and resume after them.
        if matches!(previous, Self::Hex) || matches!(previous, Self::Assigned) && c == '{' {
            let end = text.find(['/', '}']).unwrap_or(text.len());
            if text[end..].starts_with('}') {
                return (end + 1, p.string);
            }
            *self = Self::Hex;
            return (end.max(1), p.string);
        }
        match c {
            '/' => {
                let end = quoted(text, '/', Language::Yara);
                let rest = text[end..].trim_start_matches(['i', 's']);
                return (text.len() - rest.len(), p.string);
            }
            '$' | '#' | '@' | '!' if !text.starts_with("!=") => {
                let end = 1 + word_len(&text[1..]);
                let wildcard = c == '$' && text[end..].starts_with('*');
                return (end + usize::from(wildcard), p.number);
            }
            '=' => *self = Self::Assigned,
            _ if matches!(previous, Self::RuleName) && word_len(text) > 0 => {
                return (word_len(text), p.callable);
            }
            'r' if &text[..word_len(text)] == "rule" => *self = Self::RuleName,
            _ => {}
        }
        token(text, Language::Yara, p)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{highlight, label, CodeColors, FontId, MAX_SECTIONS};

    #[test]
    fn recognizes_rule_headers_without_overriding_explicit_labels() {
        for code in [
            "rule Greeting { condition: true }",
            "/* тест */ import \"time\"\nprivate global rule Example : test demo\n{\nmeta: title = \"Привет\"",
            "// header\ninclude \"other.yar\"\nrule Demo /* sample */ {strings : $a = \"sample\"",
        ] {
            assert_eq!(label("", code), "YARA");
            assert_eq!(label("text", code), "text");
        }
        for other in [
            "rule demo { value: 1 }",
            "condition: true",
            "rule number one",
            "ruler tests { condition: true }",
        ] {
            assert_eq!(label("", other), "Код");
        }
    }

    #[test]
    fn colors_identifiers_hex_and_regex_and_preserves_bytes() {
        let code = r#"  rule Greeting : example {
    meta:
        title = "Привет // мир"
    strings:
        $hello = "hello" ascii nocase
        $part = { 68 65 ?? /* буква */ 6C [1-2] 6F }
        $name = /hi\/there[0-9]+/is
    condition:
        any of ($h*) and #hello != 0 and @hello[1] >= 0 and !hello == 5 // длина
}
"#;
        for theme in ["light", "dark"] {
            let c = crate::ui::by_id(theme).colors(None);
            let p = CodeColors::new(&c);
            for alias in ["yar", "YARA", "language-yara", label("", code)] {
                let job = highlight(None, alias, code, &c, FontId::monospace(14.));
                assert_eq!(job.text, code);
                for (marked, color) in [
                    ("rule", p.keyword),
                    ("Greeting", p.callable),
                    ("meta", p.keyword),
                    ("strings", p.keyword),
                    ("condition", p.keyword),
                    ("nocase", p.keyword),
                    ("$hello", p.number),
                    ("$h*", p.number),
                    ("#hello", p.number),
                    ("@hello", p.number),
                    ("!hello", p.number),
                    ("\"Привет // мир\"", p.string),
                    (r"/hi\/there[0-9]+/is", p.string),
                    ("{ 68 65 ?? ", p.string),
                    ("6C [1-2] 6F }", p.string),
                    ("/* буква */", p.comment),
                    ("// длина", p.comment),
                ] {
                    assert!(
                        job.sections
                            .iter()
                            .any(|section| &job.text[section.byte_range.clone()] == marked
                                && section.format.color == color),
                        "{alias}: {marked}"
                    );
                }
            }
        }
    }

    #[test]
    fn partial_input_stays_bounded_and_verbatim() {
        let c = crate::ui::by_id("dark").colors(None);
        for code in [
            "$x = { 41 / 😀".to_owned(),
            "$x = /Привет\\".to_owned(),
            "$ # @ ! ".repeat(4096),
        ] {
            let job = highlight(None, "yara", &code, &c, FontId::monospace(14.));
            assert_eq!(job.text, code);
            assert!(job.sections.len() <= MAX_SECTIONS);
        }
    }
}
