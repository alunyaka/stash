//! Extend a Markdown list only after a plain Enter in a note body.
use super::*;
use pulldown_cmark::{Event as Markdown, Parser, Tag};

// Use the content column of a Markdown marker, including the space.
// Four spaces alone would turn some top-level items into code blocks.
pub(super) fn indent_width(text: &str, start: usize) -> Option<usize> {
    let line = text[start..].lines().next()?;
    let rest = line.trim_start_matches([' ', '\t']);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !matches!(
        (digits, *rest.as_bytes().get(digits)?),
        (0, b'-' | b'+' | b'*') | (1..=9, b'.' | b')')
    ) {
        return None;
    }
    let marker = start + line.len() - rest.len();
    Parser::new(text)
        .into_offset_iter()
        .take_while(|(_, span)| span.start <= marker)
        .any(|(event, span)| matches!(event, Markdown::Start(Tag::Item)) && span.start >= start)
        .then_some(digits + 2)
}

fn continuation(text: &str, end: usize) -> Option<(Range<usize>, String)> {
    // Don't split a task's title from its metadata or touch a suffix on a line.
    if !text[end..].is_empty() && !text[end..].starts_with(['\r', '\n']) {
        return None;
    }
    let before = text[..end].strip_suffix('\n')?;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = &before[start..];
    let item = line.trim_start_matches([' ', '\t']);
    let indent = &line[..line.len() - item.len()];
    let digits = item.bytes().take_while(u8::is_ascii_digit).count();
    let marker = item.as_bytes().get(digits)?;
    let next = match (digits, marker) {
        (0, b'-' | b'+' | b'*') => item[..1].to_owned(),
        (1..=9, b'.' | b')') => {
            let number = item[..digits].parse::<u32>().ok()?.checked_add(1)?;
            if number > 999_999_999 {
                return None;
            }
            format!("{number:0digits$}{}", *marker as char)
        }
        _ => return None,
    };
    let rest = &item[digits + 1..];
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let content = rest.trim_start_matches([' ', '\t']);
    let spacing = &rest[..rest.len() - content.len()];
    let checkbox = matches!(content.get(..3), Some("[x]" | "[X]" | "[ ]"))
        && (content.len() == 3 || content[3..].starts_with([' ', '\t']));
    // Let CommonMark distinguish real list items from code, rules and prose.
    let marker_start = start + indent.len();
    if !Parser::new(before).into_offset_iter().any(|(event, span)| {
        matches!(event, Markdown::Start(Tag::Item)) && (start..=marker_start).contains(&span.start)
    }) {
        return None;
    }
    if content.is_empty() || (checkbox && content[3..].trim().is_empty()) {
        // A second Enter leaves the list and keeps an empty line for typing.
        return Some((start..end, String::new()));
    }
    let check = if checkbox { "[ ] " } else { "" };
    Some((end..end, format!("{indent}{next}{spacing}{check}")))
}

pub(super) fn continue_list(ctx: &Context, text: &mut String, out: &mut TextEditOutput) -> bool {
    if !out.response.changed()
        || !out.response.has_focus()
        || !ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(event, Event::Key {
            key: Key::Enter, pressed: true, modifiers, ..
        } if modifiers.is_none())
            })
        })
    {
        return false;
    }
    let Some(range) = out.cursor_range.filter(|range| range.is_empty()) else {
        return false;
    };
    let end = text.byte_index_from_char_index(range.primary.ccursor.index);
    let Some((replace, prefix)) = continuation(text, end) else {
        return false;
    };
    let position = text[..replace.start].chars().count() + prefix.chars().count();
    text.replace_range(replace, &prefix);
    out.state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(position))));
    out.state.clone().store(ctx, out.response.id);
    ctx.request_repaint();
    true
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frame, press};
    use super::*;

    #[test]
    fn list_enter_continues_numbers_indentation_and_checkboxes() {
        for (text, next) in [
            ("- верх\n  + вложенный\n", "  + "),
            ("009) тест\n", "010) "),
            ("1. зима\n9. весна\n", "10. "),
            ("* [X] дела @p2\n", "* [ ] "),
            ("- [ссылка](url)\n", "- "),
        ] {
            assert_eq!(
                continuation(text, text.len()),
                Some((text.len()..text.len(), next.to_owned()))
            );
        }
    }

    #[test]
    fn code_rules_and_split_lines_are_ignored() {
        for text in [
            "~~~\n- пример\n",
            "    + x\n",
            "- - -\n",
            "1.нет\n",
            "текст\n",
        ] {
            assert!(continuation(text, text.len()).is_none(), "{text}");
        }
        assert!(continuation("- a\nb", 4).is_none());
    }

    #[test]
    fn enter_on_a_blank_item_exits_and_keeps_caret_after_unicode() {
        let ctx = Context::default();
        let mut text = String::new();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, &mut text, true, vec![]);
        frame(
            &ctx,
            &mut text,
            true,
            vec![Event::Text("- [x] дело".into())],
        );
        frame(&ctx, &mut text, true, vec![press(Key::Enter)]);
        assert_eq!(text, "- [x] дело\n- [ ] ");
        frame(&ctx, &mut text, true, vec![press(Key::Enter)]);
        frame(&ctx, &mut text, true, vec![Event::Text("готово".into())]);
        assert_eq!(text, "- [x] дело\nготово");
    }
}
