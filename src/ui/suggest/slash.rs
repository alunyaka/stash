//! Markdown block insertion at the start of a line. The menu shares navigation
//! and dismissal with links/tags, but never activates in code or tag fields.
use super::*;

struct Command {
    name: &'static str,
    alias: &'static str,
    hint: &'static str,
    // ¦ marks the caret or both ends of a selected placeholder.
    template: &'static str,
}

const COMMANDS: &[Command] = &[
    Command {
        name: "Заголовок 1",
        alias: "h1 heading",
        hint: "#",
        template: "# ¦",
    },
    Command {
        name: "Заголовок 2",
        alias: "h2 heading",
        hint: "##",
        template: "## ¦",
    },
    Command {
        name: "Заголовок 3",
        alias: "h3 heading",
        hint: "###",
        template: "### ¦",
    },
    Command {
        name: "Задача",
        alias: "task todo",
        hint: "○",
        template: "- [ ] ¦",
    },
    Command {
        name: "Чек-лист",
        alias: "чекбокс checklist checkbox",
        hint: "[ ]",
        template: "- [ ] ¦",
    },
    Command {
        name: "Список",
        alias: "маркированный list bullet",
        hint: "-",
        template: "- ¦",
    },
    Command {
        name: "Нумерованный список",
        alias: "number ordered list",
        hint: "1.",
        template: "1. ¦",
    },
    Command {
        name: "Блок кода",
        alias: "код code",
        hint: "```",
        template: "```\n¦\n```",
    },
    Command {
        name: "Таблица",
        alias: "table",
        hint: "| |",
        template: "| ¦Столбец 1¦ | Столбец 2 |\n| --- | --- |\n|   |   |",
    },
    Command {
        name: "Цитата",
        alias: "quote",
        hint: ">",
        template: "> ¦",
    },
    Command {
        name: "Выделение",
        alias: "маркер подсветка highlight mark",
        hint: "==",
        template: "==¦==",
    },
    Command {
        name: "Ссылка на запись",
        alias: "link wiki",
        hint: "[[ ]]",
        template: "[[¦]]",
    },
    Command {
        name: "Разделитель",
        alias: "rule divider",
        hint: "---",
        template: "\n---\n¦",
    },
];

pub(super) struct Matches(Vec<&'static Command>);

pub(super) fn active(text: &str, cursor: usize, source: Source) -> Option<(Range<usize>, Matches)> {
    if source != Source::Body || !text.contains('/') {
        return None;
    }
    let byte = text.byte_index_from_char_index(cursor);
    let (left, right) = text.split_at(byte);
    if !right.is_empty() && !right.starts_with(['\n', '\r']) {
        return None;
    }
    let line = left.rsplit('\n').next()?.trim_start_matches([' ', '\t']);
    let query = line.strip_prefix('/')?;
    if !query.chars().all(char::is_alphanumeric) {
        return None;
    }
    let query = query.to_lowercase();
    let commands: Vec<_> = COMMANDS
        .iter()
        .filter(|cmd| {
            cmd.name
                .to_lowercase()
                .split_whitespace()
                .chain(cmd.alias.split_whitespace())
                .any(|word| word.starts_with(&query))
        })
        .collect();
    if commands.is_empty() || stash::tags::protected_at(text, byte - line.len()) {
        return None;
    }
    Some((cursor - line.chars().count()..cursor, Matches(commands)))
}

impl Matches {
    pub(super) fn task(&self, index: usize) -> bool {
        self.0[index].alias == "task todo"
    }
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn replacement(&self, index: usize) -> String {
        self.0[index].template.replace('¦', "")
    }

    pub(super) fn cursor(&self, index: usize, offset: usize) -> CCursorRange {
        let template = self.0[index].template;
        let (prefix, rest) = template.split_once('¦').unwrap();
        let start = offset + prefix.chars().count();
        let end = start + rest.split_once('¦').map_or(0, |(s, _)| s.chars().count());
        CCursorRange::two(CCursor::new(start), CCursor::new(end))
    }

    pub(super) fn draw(&self, ui: &Ui, row: Rect, i: usize, selected: bool, colors: Palette) {
        let command = self.0[i];
        let painter = ui.painter().with_clip_rect(row.shrink(3.));
        painter.text(
            row.left_center() + vec2(23., 0.),
            Align2::CENTER_CENTER,
            command.hint,
            FontId::monospace(12.),
            if selected {
                colors.accent
            } else {
                colors.muted
            },
        );
        painter.text(
            row.left_center() + vec2(47., 0.),
            Align2::LEFT_CENTER,
            command.name,
            FontId::proportional(14.),
            if selected { colors.accent } else { colors.ink },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frame, press};
    use super::*;

    #[test]
    fn only_a_command_at_the_start_of_a_plain_line_triggers() {
        for text in ["https://", "  /tmp/", "имя /", "#tag/", "```\n/ко", "    /"] {
            assert!(active(text, text.chars().count(), Source::Body).is_none());
        }
        assert!(active("/end", 1, Source::Body).is_none());
        for source in [
            Source::Manual,
            Source::Code,
            Source::InlineSnippet,
            Source::TaskTitle,
        ] {
            assert!(active("/", 1, source).is_none());
        }
        let (span, matches) = active("ёж\n  /ТАБ", 9, Source::Body).unwrap();
        assert_eq!(span, 5..9);
        assert!(matches.replacement(0).contains("Столбец"));
    }

    #[test]
    fn enter_and_tab_apply_templates_and_place_the_cursor() {
        for (command, key, expected) in [
            ("/код", Key::Enter, "ёж\n```\nx\n```"),
            ("/highlight", Key::Tab, "ёж\n==x=="),
            (
                "/таб",
                Key::Enter,
                "ёж\n| x | Столбец 2 |\n| --- | --- |\n|   |   |",
            ),
            ("/задача", Key::Enter, "ёж\n- [ ] x"),
        ] {
            let ctx = Context::default();
            let mut text = "ёж\n".to_owned();
            ctx.memory_mut(|m| m.request_focus(Id::new("field")));
            frame(&ctx, &mut text, true, vec![]);
            frame(&ctx, &mut text, true, vec![Event::Text(command.into())]);
            frame(&ctx, &mut text, true, vec![press(key)]);
            frame(&ctx, &mut text, true, vec![Event::Text("x".into())]);
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn escape_leaves_literal_slash() {
        let ctx = Context::default();
        let mut text = String::new();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, &mut text, true, vec![]);
        frame(&ctx, &mut text, true, vec![Event::Text("/".into())]);
        frame(&ctx, &mut text, true, vec![press(Key::Escape)]);
        frame(&ctx, &mut text, true, vec![press(Key::Enter)]);
        assert_eq!(text, "/\n");
    }
}
