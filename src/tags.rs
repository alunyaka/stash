//! Extract and relocate hashtags in source Markdown without reformatting it.
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

/// The remaining suffix of a deeper tag stays together as the final segment.
/// This bounds prefix expansion without truncating saved or searchable paths.
pub const MAX_DEPTH: usize = 24;

/// Type and language labels are permanent drop targets, not user folders.
pub fn builtin(path: &str) -> bool {
    crate::store::tasks::builtin(path) || crate::snippets::builtin(path)
}

/// #tasks is a type switch, never a parent. A path typed after it names
/// an independent label, including its own ordinary descendants.
pub fn task_child(path: &str) -> Option<&str> {
    let (root, rest) = path.split_once('/')?;
    crate::store::tasks::builtin(root).then_some(rest)
}

/// Avoid accidentally turning a task into a snippet, another reserved path,
/// a colour literal (#abc) or a compiler directive when promoting a child.
pub(crate) fn promoted_task_label(path: &str) -> Option<String> {
    let rest = task_child(path)?.trim_matches('/');
    if rest.is_empty() {
        return Some(String::new());
    }
    let first = rest.split('/').next()?;
    let candidate_text = format!("#{first}");
    Some(
        if crate::store::tasks::builtin(first)
            || crate::snippets::is_snippet(first)
            || !first.chars().any(char::is_alphanumeric)
            || candidate(&candidate_text, 0) != Some(first)
        {
            format!("tasks-{rest}")
        } else {
            rest.to_owned()
        },
    )
}

/// Split accidental #tasks/foo input in manual fields and in live chips.
/// Callers resolving conflicts between types still see the original order.
pub fn expand_task_paths(tags: &mut Vec<String>) {
    if !tags.iter().any(|t| task_child(t).is_some()) {
        return;
    }
    for t in std::mem::take(tags) {
        if let Some(label) = promoted_task_label(&t) {
            tags.push(crate::store::tasks::ROOT.to_owned());
            if !label.is_empty() {
                tags.push(label);
            }
        } else {
            tags.push(t);
        }
    }
}

/// Rewrite only actual Markdown hashtags. Inline code, links and fenced
/// examples must stay byte-identical, especially when upgrading a library.
pub(crate) fn normalize_task_paths(text: &str, add_type: bool) -> std::borrow::Cow<'_, str> {
    const PREFIX: &[u8] = b"#tasks/";
    if !text.contains('#')
        || !text
            .as_bytes()
            .windows(PREFIX.len())
            .any(|w| w.eq_ignore_ascii_case(PREFIX))
    {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut added = !add_type || occurrences(text).any(|s| crate::store::tasks::builtin(&text[s]));
    std::borrow::Cow::Owned(render(
        text,
        |_, tag| {
            let label = promoted_task_label(tag)?;
            if added {
                Some(label)
            } else {
                added = true;
                Some(format!("tasks #{label}"))
            }
        },
        false,
    ))
}

/// Byte ranges exclude the leading '#' and trailing punctuation. Keep all
/// occurrences and their original spelling until the caller chooses to dedupe.
pub fn occurrences(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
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
    let mut labels = Vec::new();
    let mut add = |s: &str| {
        if seen.insert(s.to_lowercase()) {
            labels.push(s.to_owned());
        }
    };
    for range in occurrences(text) {
        let tag = &text[range];
        if let Some(label) = promoted_task_label(tag) {
            add(crate::store::tasks::ROOT);
            add(&label);
        } else {
            add(tag);
        }
    }
    labels
}

/// Replace recognized paths in one pass over the original note. Both the input
/// and replacement paths omit '#'. None preserves the occurrence, while an
/// empty replacement removes the whole hashtag. Callers moving a branch should
/// validate the resulting occurrences before committing a Markdown change.
pub fn rewrite(text: &str, remap: impl Fn(&str) -> Option<String>) -> String {
    if !text.contains('#') {
        return text.to_owned();
    }
    render(text, |_, tag| remap(tag), false)
}

/// Keep the first spelling of each merged path in the note, and independently
/// on each task. A label on one task must not be erased by one on a sibling.
pub(crate) fn merge(text: &str, remap: impl Fn(&str) -> Option<String>) -> String {
    if !text.contains('#') {
        return text.to_owned();
    }
    render(text, merge_mapping(text, remap), true)
}

pub(crate) fn merge_mapping(
    text: &str,
    remap: impl Fn(&str) -> Option<String>,
) -> impl FnMut(usize, &str) -> Option<String> + '_ {
    let tasks: Vec<_> = crate::store::tasks::lines(text)
        .map(|(range, _)| range)
        .collect();
    let scope = move |offset| {
        let n = tasks.partition_point(|r| r.end <= offset);
        tasks
            .get(n)
            .filter(|r| r.contains(&offset))
            .map(|r| r.start)
    };
    // A destination can precede its source. Discover affected paths first.
    let mut changes = HashMap::new();
    let mut seen = HashMap::new();
    for span in occurrences(text) {
        let original = &text[span.clone()];
        if let Some(target) = remap(original) {
            seen.insert((scope(span.start), target.to_lowercase()), false);
            changes.insert(original, target);
        }
    }
    move |offset, original| {
        let replacement = changes.get(original);
        let key = replacement.map_or(original, String::as_str).to_lowercase();
        if seen
            .get_mut(&(scope(offset), key))
            .is_some_and(|flag| std::mem::replace(flag, true))
        {
            Some(String::new())
        } else {
            replacement.cloned()
        }
    }
}

fn render(
    text: &str,
    mut remap: impl FnMut(usize, &str) -> Option<String>,
    merge_list: bool,
) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    let mut last_end = 0;
    for span in occurrences(text) {
        let tag = &text[span.clone()];
        let replacement = remap(span.start, tag);
        let name = replacement.as_deref().unwrap_or(tag);
        output.push_str(&text[copied..span.start - 1]);
        copied = span.end;
        if !name.is_empty() {
            output.push('#');
            output.push_str(name);
            last_end = output.len();
        } else if merge_list
            && last_end != 0
            && matches!(output.get(last_end..), Some("," | ", " | ";" | "; "))
        {
            // Remove a list separator only between adjacent recognized tags.
            output.truncate(last_end);
        } else {
            copied += remove_separator(&mut output, &text[copied..]);
        }
    }
    output.push_str(&text[copied..]);
    output
}

/// Drop at most one ASCII separator. Leave indentation, tabs, line endings,
/// and deliberate runs of spaces (including Markdown hard breaks) intact.
fn remove_separator(before: &mut String, after: &str) -> usize {
    if after.starts_with(' ')
        && !after.starts_with("  ")
        && (before.is_empty() || before.ends_with(char::is_whitespace))
    {
        return 1;
    }
    if (after.is_empty()
        || after.starts_with([
            ' ', '\t', '\r', '\n', '.', ',', ';', ':', '!', '?', '…', ')', ']', '}', '»',
        ]))
        && before
            .strip_suffix(' ')
            .is_some_and(|s| !s.is_empty() && !s.ends_with(char::is_whitespace))
    {
        before.pop();
    }
    0
}

/// For a note that would otherwise become empty, keep the original spelling
/// and whitespace, removing just the '#' from each matching occurrence.
pub(crate) fn demote(text: &str, matches: impl Fn(&str) -> bool) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    for span in occurrences(text) {
        if matches(&text[span.clone()]) {
            output.push_str(&text[copied..span.start - 1]);
            copied = span.start;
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

/// Byte position inside Markdown that should suppress link completion.
/// Wiki links themselves remain editable, hence no ENABLE_WIKILINKS here.
pub fn protected_at(text: &str, position: usize) -> bool {
    protected_ranges(text, Options::empty()).any(|range| range.contains(&position))
}

pub(crate) fn protected(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    protected_ranges(text, Options::ENABLE_WIKILINKS)
}

fn protected_ranges(text: &str, options: Options) -> impl Iterator<Item = Range<usize>> + '_ {
    Parser::new_ext(text, options)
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
    fn removal_handles_repeats_and_promotes_descendants_in_one_pass() {
        let remove = |text: &str| {
            rewrite(text, |tag| {
                let (name, child) = tag.split_once('/').unwrap_or((tag, ""));
                (name.to_lowercase() == "дела").then(|| child.to_owned())
            })
        };
        assert_eq!(remove("#Дела Один #дела #ДЕЛА два #Дела"), "Один два");
        assert_eq!(
            remove("Пункт #дела, #дела/Дом/Ремонт #Дела!"),
            "Пункт, #Дом/Ремонт!"
        );
        assert_eq!(remove("#дела #дела #Дела"), "");
        assert_eq!(
            remove("#делать #рабочие/дела #дела/дом"),
            "#делать #рабочие/дела #дом"
        );
        assert_eq!(remove("См. «#дела» (#дела)."), "См. «» ().");
    }

    #[test]
    fn removal_respects_markdown_whitespace_and_protected_text() {
        let text = concat!(
            "  #тег Две строки #тег  \r\n",
            "Таб\t#тег\tтаб #тег\r\n",
            "Пробелы  #тег  здесь\r\n",
            "  #тег\r\n",
            r"\#тег `#тег` [#тег](#тег) https://example.org/#тег",
            "\r\n~~~\r\n#тег\r\n~~~\r\n"
        );
        assert_eq!(
            rewrite(text, |_| Some(String::new())),
            concat!(
                "  Две строки  \r\n",
                "Таб\t\tтаб\r\n",
                "Пробелы    здесь\r\n",
                "  \r\n",
                r"\#тег `#тег` [#тег](#тег) https://example.org/#тег",
                "\r\n~~~\r\n#тег\r\n~~~\r\n"
            )
        );
    }

    #[test]
    fn demoting_a_tag_only_note_keeps_the_words() {
        assert_eq!(
            demote("#Дом/Сад #ДОМ/сад\r\n#дом/сад", |_| true),
            "Дом/Сад ДОМ/сад\r\nдом/сад"
        );
        assert_eq!(
            demote("#дом #план `#дом`", |tag| tag == "дом"),
            "дом #план `#дом`"
        );
    }

    fn merge_branches(text: &str) -> String {
        merge(text, |tag| {
            let (root, suffix) = tag.split_once('/').unwrap_or((tag, ""));
            if root.to_lowercase() != "старый" {
                return None;
            }
            Some(if suffix.is_empty() {
                "Новый".into()
            } else {
                format!("Новый/{suffix}")
            })
        })
    }

    #[test]
    fn merge_keeps_first_destination_and_cleans_only_list_delimiters() {
        assert_eq!(merge_branches("#старый, #новый"), "#Новый");
        assert_eq!(
            merge_branches("Темы: #НОВЫЙ, #старый; #новый!"),
            "Темы: #НОВЫЙ!"
        );
        assert_eq!(
            merge_branches("#Старый,#новый, #другой, #СТАРЫЙ."),
            "#Новый, #другой."
        );
        assert_eq!(
            merge_branches("#старый, текст #новый, далее"),
            "#Новый, текст, далее"
        );
        assert_eq!(
            merge_branches("#старый, #новый, #новый путь"),
            "#Новый путь"
        );
    }

    #[test]
    fn merge_only_deduplicates_affected_paths() {
        let original = concat!(
            "#НОВЫЙ/Дом #новый/ДОМ #старый/дом #СТАРЫЙ/Дом ",
            "#старый/Код #Старый/код #Новый/Фото #новый/Фото ",
            "#Новый #Новый #остался #остался"
        );
        assert_eq!(
            merge_branches(original),
            "#НОВЫЙ/Дом #Новый/Код #Новый/Фото #новый/Фото #Новый #Новый #остался #остался"
        );
        let untouched = "#Новый, #Новый #новый/Дом #новый/Дом #старый-друг";
        assert_eq!(merge_branches(untouched), untouched);
    }

    #[test]
    fn merging_into_an_ancestor_remaps_each_original_only_once() {
        let result = merge("#a/a #a/a/a #a #a/a/a/a #a/a/a #a/a", |tag| {
            tag.strip_prefix("a/").map(str::to_owned)
        });
        assert_eq!(result, "#a #a/a #a/a/a");
    }

    #[test]
    fn merge_passes_over_protected_content_and_preserves_line_breaks() {
        let protected = concat!(
            r"`#старый` \#новый [#старый](#новый) https://example.org/#старый",
            "\r\n~~~\r\n#старый, #новый\r\n~~~\r\n"
        );
        let text = format!("{protected}#старый  \r\n#новый #текст\t#новый\t✓\r\n");
        assert_eq!(
            merge_branches(&text),
            format!("{protected}#Новый  \r\n#текст\t\t✓\r\n")
        );
        // Ordinary rewrites retain their original behavior, including repeats.
        assert_eq!(
            rewrite("#старый, #новый", |_| Some("новый".into())),
            "#новый, #новый"
        );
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
