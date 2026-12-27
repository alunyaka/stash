//! Preview a deadline without rewriting the editor buffer. Canonical Markdown
//! is produced only at the save boundary, never while typing or on load.
use super::*;
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use pulldown_cmark::{Event as Markdown, Parser, Tag};
use stash::{
    natural::{self, Parsed},
    store::tasks,
};
use std::collections::HashMap;

pub(crate) fn suggest(body: &str, now: NaiveDateTime) -> Option<Parsed> {
    // Limit automatic detection in the hot path to a short, plain paragraph.
    // In particular, keep pasted logs, indented code, lists and headings intact.
    if body.len() > 4096
        || body.contains(['\n', '\r'])
        || body.contains("@due(")
        || !matches!(
            Parser::new(body).next(),
            Some(Markdown::Start(Tag::Paragraph))
        )
    {
        return None;
    }
    let parsed = natural::parse(body, now)?;
    parsed.time?;
    Some(parsed)
}

pub(crate) fn badge(ui: &mut Ui, suggestion: &Parsed, disabled: &mut bool, today: NaiveDate) {
    // Reserve room for the four quick-window actions even with a long month name.
    let due = suggestion.due;
    let date = if due.year() != today.year() && (due - today).num_days().abs() > 1 {
        due.format("%d.%m.%Y").to_string()
    } else {
        task_date::label(Some(due), today)
    };
    let time = suggestion
        .time
        .map_or_else(String::new, |time| format!(" {}", time.format("%H:%M")));
    let response = if *disabled {
        compact_button(ui, format!("{}  Заметка", icon::NOTE_PENCIL))
            .on_hover_text(format!("Сохранить как задачу · {date}{time}"))
    } else {
        tag_chip(ui, &format!("Задача · {date}{time}  {}", icon::X))
            .on_hover_text("Оставить обычной заметкой")
    };
    if response.clicked() {
        *disabled = !*disabled;
    }
}

fn scheduled(parsed: Parsed) -> String {
    let time = parsed
        .time
        .map_or_else(String::new, |time| format!("T{}", time.format("%H:%M")));
    format!("{} @due({}{time})", parsed.title, parsed.due)
}

/// `auto` controls implicit tasks. An explicit Markdown checkbox always opts
/// into deadline recognition, even in a multi-line note.
pub(crate) fn prepare(
    body: &str,
    previous: Option<&str>,
    auto: bool,
    now: NaiveDateTime,
) -> String {
    if previous == Some(body) {
        return body.to_owned();
    }
    if auto {
        if let Some(parsed) = suggest(body, now) {
            return format!("- [ ] {}", scheduled(parsed));
        }
    }
    if !body.contains("[ ]") {
        return body.to_owned();
    }

    // Match old lines by content so moving a checklist or inserting a heading
    // can't reschedule an existing "tomorrow". Count duplicate lines separately.
    let mut existing = HashMap::new();
    if let Some(old) = previous {
        for (line, done) in tasks::lines(old) {
            if !done {
                *existing.entry(old[line].trim_end()).or_insert(0usize) += 1;
            }
        }
    }
    let mut output = String::new();
    let mut copied = 0;
    for (line, done) in tasks::lines(body) {
        let source = &body[line.clone()];
        if done || source.contains("@due(") {
            continue;
        }
        if let Some(count) = existing.get_mut(source.trim_end()).filter(|n| **n > 0) {
            *count -= 1;
            continue;
        }
        // Replace the title only, preserving the prefix, manual priority,
        // trailing whitespace (Markdown hard breaks) and original line endings.
        let end = tasks::metadata_range(source).map_or(source.len(), |r| r.start);
        let text = source[..end].trim_end();
        let title = text[3..].trim_start();
        if let Some(parsed) = natural::parse(title, now) {
            let title_end = line.start + text.len();
            output.push_str(&body[copied..title_end - title.len()]);
            output.push_str(&scheduled(parsed));
            copied = title_end;
        }
    }
    output.push_str(&body[copied..]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, 4)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap()
    }

    #[test]
    fn auto_requires_a_single_paragraph_and_a_clock() {
        let text = "завтра в 10:00 созвон с коллегой #работа";
        assert_eq!(
            prepare(text, None, true, now()),
            "- [ ] созвон с коллегой #работа @due(2026-03-05T10:00)"
        );
        assert_eq!(prepare(text, None, false, now()), text);
        for body in [
            "завтра созвон",
            "завтра в 10:00 созвон\nплан",
            "    завтра в 10:00 код",
            "# завтра в 10:00 план",
            "- завтра в 10:00 список",
            "`завтра в 10:00` код",
        ] {
            assert_eq!(prepare(body, None, true, now()), body);
        }
    }

    #[test]
    fn explicit_checklists_preserve_old_tasks_code_spacing_and_priority() {
        let previous = "- [ ] завтра сверить";
        let body = concat!(
            "План\r\n- [ ] завтра сверить\r\n",
            "  - [ ] завтра сверить\r\n",
            "  - [ ]  завтра в 10:00 **тест** #работа @p2  \r\n",
            "- [x] завтра готово\r\n",
            "- [ ] завтра вручную @due(2026-03-11)\r\n",
            "\r\n```md\r\n- [ ] завтра код\r\n```"
        );
        let expected = body
            .replace("  - [ ] завтра сверить", "  - [ ] сверить @due(2026-03-05)")
            .replace(
                "завтра в 10:00 **тест** #работа",
                "**тест** #работа @due(2026-03-05T10:00)",
            );
        assert_eq!(prepare(body, Some(previous), false, now()), expected);
        assert_eq!(prepare(body, Some(body), true, now()), body);
    }
}
