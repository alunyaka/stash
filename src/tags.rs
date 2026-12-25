//! Hashtags are derived from the original Markdown. Nothing rewrites the note.
use pulldown_cmark::{Event, Parser, Tag};
use std::{collections::HashSet, ops::Range};

/// The remaining suffix of a deeper tag stays together as the final segment.
/// This bounds prefix expansion without truncating saved or searchable paths.
pub const MAX_DEPTH: usize = 24;

/// First spelling wins. The leading '#' is not part of the stored tag.
pub fn inline(text: &str) -> Vec<String> {
    if !text.contains('#') {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut ignored = protected(text).peekable();
    let mut result = Vec::new();
    for (index, _) in text.match_indices('#') {
        while ignored.peek().is_some_and(|r| r.end <= index) {
            ignored.next();
        }
        if ignored.peek().is_some_and(|r| r.contains(&index)) {
            continue;
        }
        if let Some(raw) = candidate(text, index) {
            let tag = raw.trim_end_matches(['-', '/']);
            if tag.chars().any(char::is_alphanumeric) && seen.insert(tag.to_lowercase()) {
                result.push(tag.to_owned());
            }
        }
    }
    result
}

/// Character indices as in egui. Replace the whole token including '#' and
/// any remaining suffix to the right of the caret. A lone '#' starts completion.
pub fn active(text: &str, cursor: usize) -> Option<Range<usize>> {
    let (byte, ch) = text.char_indices().nth(cursor.checked_sub(1)?)?;
    let end = byte + ch.len_utf8();
    let hash = text[..end].rfind(|c| !part(c))?;
    if text.as_bytes()[hash] != b'#' {
        return None;
    }
    let raw = candidate(text, hash)?;
    if protected(text).any(|r| r.contains(&hash)) {
        return None;
    }
    let start = cursor - text[hash..end].chars().count();
    Some(start..start + 1 + raw.chars().count())
}

fn protected(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    Parser::new(text)
        .into_offset_iter()
        .filter_map(|(event, span)| match event {
            Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }) => Some(span),
            _ => None,
        })
}

fn part(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

fn candidate(text: &str, index: usize) -> Option<&str> {
    let before = &text[..index];
    if let Some(c) = before.chars().next_back().filter(|c| !c.is_whitespace()) {
        if !"\"'«“‘([{>,;:!?….*~–—".contains(c) {
            return None;
        }
        // Bound each backwards scan even for a long comma-separated list.
        let prefix = before
            .rsplit(|c: char| c == '#' || c.is_whitespace())
            .next()?;
        if prefix.contains("://") || prefix.starts_with("www.") {
            return None;
        }
    }
    let rest = &text[index + 1..];
    if rest.starts_with(['#', '-', '/']) {
        return None;
    }
    let raw = &rest[..rest.find(|c| !part(c)).unwrap_or(rest.len())];
    let tag = raw.trim_end_matches(['-', '/']);
    let color = matches!(tag.len(), 3 | 4 | 6 | 8) && tag.bytes().all(|b| b.is_ascii_hexdigit());
    let directive = matches!(
        tag,
        "include"
            | "include_next"
            | "define"
            | "undef"
            | "ifdef"
            | "ifndef"
            | "if"
            | "else"
            | "elif"
            | "endif"
            | "pragma"
            | "line"
            | "region"
            | "endregion"
            | "nullable"
            | "import"
            | "error"
            | "warning"
    );
    (!color && !directive && !raw.contains("//")).then_some(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_unicode_and_case() {
        assert_eq!(
            inline("#Отчёт (#Статус_2),#отчёт! «#проект/База-данных». **#важно**"),
            ["Отчёт", "Статус_2", "проект/База-данных", "важно"]
        );
    }

    #[test]
    fn skips_code_links_colors_and_non_tags() {
        let text = r#"# Заголовок
## Глава
C# C#sharp ##метка слово#нет \#экранирован #_ #-
#include <stdio.h>
#define NUMBER 42
цвета #abc #FBe3 #112233 #ABCDEF00
<https://example.org/#метка> https://example.com/page#fragment [ссылка](#глава)
`#код` #текст

~~~rs
#ещё
~~~

    #отступ
"#;
        assert_eq!(inline(text), ["текст"]);
    }

    #[test]
    fn active_range_uses_characters_and_covers_suffix() {
        assert_eq!(active("я #теги/дом!", 5), Some(2..11));
        assert_eq!(active("#", 1), Some(0..1));
        assert_eq!(active("#тег/", 5), Some(0..5));
        assert_eq!(active("#тег,", 5), None);
        assert_eq!(active("`#слово`", 3), None);
        assert_eq!(active("C#", 2), None);
        assert_eq!(active("###", 3), None);
        assert_eq!(active("текст", 0), None);
    }
}
