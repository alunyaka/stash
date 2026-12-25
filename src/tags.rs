//! Extract and relocate hashtags in source Markdown without reformatting it.
use pulldown_cmark::{Event, Parser, Tag};
use std::{collections::HashSet, ops::Range};

/// The remaining suffix of a deeper tag stays together as the final segment.
/// This bounds prefix expansion without truncating saved or searchable paths.
pub const MAX_DEPTH: usize = 24;

/// Byte ranges exclude the leading '#' and trailing punctuation. Keep all
/// occurrences and their original spelling until the caller chooses to dedupe.
pub(crate) fn occurrences(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut ignored = protected(text).peekable();
    text.match_indices('#').filter_map(move |(index, _)| {
        while ignored.peek().is_some_and(|r| r.end <= index) {
            ignored.next();
        }
        if ignored.peek().is_some_and(|r| r.contains(&index)) {
            return None;
        }
        let tag = candidate(text, index)?.trim_end_matches(['-', '/']);
        let start = index + 1;
        tag.chars()
            .any(char::is_alphanumeric)
            .then_some(start..start + tag.len())
    })
}

/// First spelling wins. The leading '#' is not part of the stored tag.
pub fn inline(text: &str) -> Vec<String> {
    if !text.contains('#') {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    occurrences(text)
        .map(|span| &text[span])
        .filter(|tag| seen.insert(tag.to_lowercase()))
        .map(str::to_owned)
        .collect()
}

/// Replace recognized paths in one pass over the original note. Both the input
/// and replacement paths omit '#'. Returning None preserves that occurrence.
pub fn rewrite(text: &str, remap: impl Fn(&str) -> Option<String>) -> String {
    if !text.contains('#') {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    for span in occurrences(text) {
        if let Some(replacement) = remap(&text[span.clone()]) {
            output.push_str(&text[copied..span.start]);
            output.push_str(&replacement);
            copied = span.end;
        }
    }
    output.push_str(&text[copied..]);
    output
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
    fn rewrite_moves_every_spelling_and_keeps_unicode_and_delimiters() {
        let text = "📂 «#Путь/ДОМ»,#путь/дом! #Путь/ДОМ.\r\n(#ПУТЬ/)- #путь- #путевой\r\n";
        let moved = rewrite(text, |path| {
            let mut parts = path.splitn(2, '/');
            if parts.next()?.to_lowercase() != "путь" {
                return None;
            }
            let mut path = String::from("Заметки/Архив");
            if let Some(rest) = parts.next() {
                path.push('/');
                path.push_str(rest);
            }
            Some(path)
        });
        assert_eq!(moved, "📂 «#Заметки/Архив/ДОМ»,#Заметки/Архив/дом! #Заметки/Архив/ДОМ.\r\n(#Заметки/Архив/)- #Заметки/Архив- #путевой\r\n");
        assert_eq!(
            inline(&moved),
            ["Заметки/Архив/ДОМ", "Заметки/Архив", "путевой"]
        );
    }

    #[test]
    fn rewrite_skips_markdown_and_other_hash_uses() {
        let protected = concat!(
            "# Заголовок\r\n",
            r"`#тег` \#тег C#тег ##тег #_ #abc #ff00aa #define #тег//нет",
            "\r\n[#тег](#тег) ![#тег](photo.png) https://example.org/#тег\r\n",
            "<span title=\"#тег\">Слово</span>\r\n\r\n",
            "~~~python\r\n#тег\r\n~~~\r\n\r\n    #тег\r\n\r\n"
        );
        assert!(inline(protected).is_empty());
        let text = format!("{protected}**#тег**\r\n");
        assert_eq!(
            rewrite(&text, |path| Some(format!("мой/{path}"))),
            format!("{protected}**#мой/тег**\r\n")
        );
    }

    #[test]
    fn rewrite_only_maps_the_original_tokens() {
        let text = "#первый #второй #третий";
        let moved = rewrite(text, |tag| match tag {
            "первый" => Some("второй".into()),
            "второй" => Some("третий".into()),
            _ => None,
        });
        assert_eq!(moved, "#второй #третий #третий");
        assert_eq!(rewrite(text, |_| None), text);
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
