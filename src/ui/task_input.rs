//! Preview a deadline without rewriting the editor buffer. Canonical Markdown
//! is produced only at the save boundary, never while typing or on load.
use super::*;
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use pulldown_cmark::{Event as Markdown, Parser, Tag};
use stash::{
    natural::{self, Parsed},
    store::tasks,
};
use std::{collections::HashMap, ops::Range, sync::Arc};

pub(super) const MAX_LIVE_BYTES: usize = 64 * 1024;

type Parse = fn(&str, NaiveDateTime) -> Option<Parsed>;

pub(crate) fn suggest(body: &str, now: NaiveDateTime) -> Option<Parsed> {
    implicit(body, now, natural::parse)
}

fn implicit(body: &str, now: NaiveDateTime, parse: Parse) -> Option<Parsed> {
    // Limit automatic detection in the hot path to a short, plain paragraph.
    // In particular, keep pasted logs, indented code, lists and headings intact.
    if body.len() > 4096
        || body.contains(['\n', '\r'])
        || body.contains("@due(")
        || body.contains("@repeat(")
        || !matches!(
            Parser::new(body).next(),
            Some(Markdown::Start(Tag::Paragraph))
        )
    {
        return None;
    }
    let parsed = parse(body, now)?;
    (parsed.time.is_some() || parsed.repeat.is_some()).then_some(parsed)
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
    let (label, schedule) = if let Some(repeat) = suggestion.repeat {
        let rule = repeat.label();
        let mut label = format!("{}  {rule}{time}  {}", icon::REPEAT, icon::X);
        let width = ui
            .painter()
            .layout_no_wrap(label.clone(), FontId::proportional(13.5), Color32::WHITE)
            .size()
            .x;
        if width > 200. {
            label = format!("{}  Повтор{time}  {}", icon::REPEAT, icon::X);
        }
        (
            label,
            format!("{rule}{time}\nБлижайший срок · {date}{time}"),
        )
    } else {
        (
            format!("Задача · {date}{time}  {}", icon::X),
            format!("{date}{time}"),
        )
    };
    let response = if *disabled {
        compact_button(ui, format!("{}  Заметка", icon::NOTE_PENCIL))
            .on_hover_text(format!("Сохранить как задачу · {schedule}"))
    } else {
        tag_chip(ui, &label).on_hover_text(format!("{schedule}\nОставить обычной заметкой"))
    };
    if response.clicked() {
        *disabled = !*disabled;
    }
}

fn scheduled(parsed: Parsed) -> String {
    let time = parsed
        .time
        .map_or_else(String::new, |time| format!("T{}", time.format("%H:%M")));
    let repeat = parsed
        .repeat
        .map_or_else(String::new, |rule| format!(" @repeat({rule})"));
    format!("{} @due({}{time}){repeat}", parsed.title, parsed.due)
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
    let mut output = String::new();
    let mut copied = 0;
    checkboxes(body, previous, now, natural::parse, |range, parsed| {
        output.push_str(&body[copied..range.start]);
        output.push_str(&scheduled(parsed));
        copied = range.end;
    });
    output.push_str(&body[copied..]);
    output
}

// Use the same Markdown line boundaries and eligibility rules for painting
// and saving. The live preview may also recognize an unfinished title.
fn checkboxes(
    body: &str,
    previous: Option<&str>,
    now: NaiveDateTime,
    parse: Parse,
    mut visit: impl FnMut(Range<usize>, Parsed),
) {
    if !body.contains("[ ]") || previous == Some(body) {
        return;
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
    for (line, done) in tasks::lines(body) {
        let source = &body[line.clone()];
        if done || source.contains("@due(") || source.contains("@repeat(") {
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
        if let Some(parsed) = parse(title, now) {
            let end = line.start + text.len();
            visit(end - title.len()..end, parsed);
        }
    }
}

pub(super) fn spans(
    body: &str,
    previous: Option<&str>,
    auto: bool,
    now: NaiveDateTime,
) -> Vec<Range<usize>> {
    // Don't walk long pasted logs or entire books on each keystroke.
    if body.len() > MAX_LIVE_BYTES || previous.is_some_and(|s| s.len() > MAX_LIVE_BYTES) {
        return vec![];
    }
    if auto {
        if let Some(parsed) = implicit(body, now, natural::preview) {
            return parsed.spans;
        }
    }
    let mut spans = Vec::new();
    checkboxes(body, previous, now, natural::preview, |title, parsed| {
        spans.extend(
            parsed
                .spans
                .into_iter()
                .map(|s| title.start + s.start..title.start + s.end),
        );
    });
    spans
}

/// All ranges are UTF-8 byte offsets into the actual edit buffer. Only the
/// format changes, so egui can still calculate selection and cursor positions.
pub(super) fn highlight(
    ui: &Ui,
    text: &str,
    wrap_width: f32,
    font: FontId,
    spans: &[Range<usize>],
) -> Arc<Galley> {
    let job = highlight_job(ui, text, wrap_width, font, spans);
    ui.fonts(|f| f.layout_job(job))
}

pub(super) fn highlight_job(
    ui: &Ui,
    text: &str,
    wrap_width: f32,
    font: FontId,
    spans: &[Range<usize>],
) -> text::LayoutJob {
    let c = palette(ui.ctx());
    let plain = TextFormat::simple(font, c.ink);
    let highlighted = TextFormat {
        color: theme::mix(c.accent, c.ink, 20),
        background: theme::mix(c.panel, c.accent, if c.dark { 16 } else { 10 }),
        underline: Stroke::new(1_f32, c.accent),
        ..plain.clone()
    };
    let mut job = text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    job.break_on_newline = wrap_width.is_finite();
    let mut start = 0;
    for range in spans {
        if start < range.start {
            job.append(&text[start..range.start], 0., plain.clone());
        }
        job.append(&text[range.clone()], 0., highlighted.clone());
        start = range.end;
    }
    if start < text.len() || text.is_empty() {
        job.append(&text[start..], 0., plain);
    }
    job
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
    fn auto_one_offs_require_a_single_paragraph_and_a_clock() {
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
    fn recognized_weekdays_are_highlighted_but_the_title_and_tags_are_untouched() {
        let rule = "каждый понедельник среду и пятницу в 16:30";
        let input = format!("{rule} Статус по проекту #команда");
        let matches = spans(&input, None, true, now());
        assert_eq!(matches.len(), 1);
        assert_eq!(&input[matches[0].clone()], rule);
        assert_eq!(
            prepare(&input, None, true, now()),
            "- [ ] Статус по проекту #команда @due(2026-03-04T16:30) @repeat(mo,we,fr)"
        );
        assert!(spans(&input, None, false, now()).is_empty());
        assert_eq!(prepare(&input, None, false, now()), input);
        assert!(suggest(rule, now()).is_none());
        assert_eq!(spans(rule, None, true, now()), matches);
        assert_eq!(
            prepare("по будням проверить почту", None, true, now()),
            "- [ ] проверить почту @due(2026-03-04) @repeat(mo,tu,we,th,fr)"
        );
    }

    #[test]
    fn old_completed_canonical_and_code_lines_stay_plain_in_the_editor() {
        let previous = "- [ ] завтра в 10 позвонить";
        let body = concat!(
            "# Список\r\n- [ ] завтра в 10 позвонить\r\n",
            "  - [ ]  📞 по будням сверить планы в 11:00 #команда @p2  \r\n",
            "- [x] каждый день готово\r\n",
            "- [ ] завтра вручную @due(2026-03-11)\r\n",
            "- [ ] завтра в 8 @repeat(fr)\r\n",
            "\r\n~~~md\r\n- [ ] завтра в 10:00 код\r\n~~~"
        );
        let ranges = spans(body, Some(previous), false, now());
        let shown: Vec<_> = ranges.into_iter().map(|r| &body[r]).collect();
        assert_eq!(shown, ["по будням", "в 11:00"]);
        assert_eq!(
            prepare(body, Some(previous), false, now()),
            body.replace(
                "по будням сверить планы в 11:00 #команда",
                "сверить планы #команда @due(2026-03-04T11:00) @repeat(mo,tu,we,th,fr)"
            )
        );
        assert!(spans(body, Some(body), false, now()).is_empty());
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
