//! Explicit changes of type operate on the full stored entry, never a list
//! preview. Keep the same row, attachments, link targets and revision history.
use super::*;
use crate::{snippets, tags};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    Note,
    Task,
    Snippet,
}

fn kind(body: &str, labels: &str, snippet: bool) -> EntryKind {
    if snippet {
        EntryKind::Snippet
    } else if tasks::primary_marker(body, labels.lines().any(tasks::builtin)).is_some() {
        EntryKind::Task
    } else {
        EntryKind::Note
    }
}

impl Store {
    pub fn convert_entry(&mut self, id: i64, to: EntryKind) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (mut body, title, labels, count, syntax): (
            String,
            String,
            String,
            Option<usize>,
            Option<String>,
        ) = tx
            .query_row(
                "SELECT c.body,coalesce(c.snippet_title,''),c.tags,e.manual_tag_count,e.syntax
                 FROM entries e JOIN content c ON c.rowid=e.id
                 WHERE e.id=? AND e.id NOT IN (SELECT entry_id FROM shelves)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .context("Запись больше недоступна")?;
        let mut manual = tasks::manual_tags(&labels, count)?;
        let from = kind(&body, &labels, syntax.is_some());
        ensure!(from != to, "У записи уже выбран этот тип");
        if from == EntryKind::Task {
            body = tasks::unassign(&body, &mut manual);
        }
        if let Some(lang) = syntax {
            // Only an inline type marker is markup. A manually labelled
            // snippet may contain the same token as literal source code.
            if !manual.iter().any(|tag| snippets::is_snippet(tag)) {
                body = tags::rewrite(&body, |tag| snippets::is_snippet(tag).then(String::new));
            }
            manual.retain(|tag| !snippets::is_snippet(tag));
            // Literal examples must not create unexpected reminders or
            // switch the converted entry straight back into a snippet.
            if tasks::contains_task(&body)
                || tags::inline(&body)
                    .iter()
                    .any(|s| tasks::builtin(s) || snippets::is_snippet(s))
            {
                let longest = body.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(3.max(longest + 1));
                body = format!("{fence}{lang}\n{body}\n{fence}");
                // A task marker directly in front of the opening fence
                // would expose example checkboxes as real reminders.
                if title.is_empty() && to == EntryKind::Task {
                    body.insert_str(0, "Сниппет\n\n");
                }
            }
            if !title.is_empty() {
                let heading = if to == EntryKind::Note { "# " } else { "" };
                body.insert_str(0, &format!("{heading}{title}\n\n"));
            }
        }

        ensure!(
            !body.trim().is_empty(),
            "Для смены типа добавьте текст к записи"
        );
        let mut snippet_title = None;
        match to {
            EntryKind::Snippet => {
                // Inline hashtags no longer participate in indexing in code.
                // Retain their existing assignments without editing the source.
                manual = labels
                    .lines()
                    .filter(|s| !tasks::builtin(s))
                    .map(str::to_owned)
                    .collect();
                snippets::assign(&mut manual, snippets::ROOT);
                if from == EntryKind::Note {
                    if let Some((title, code)) = heading_and_body(&body) {
                        snippet_title = Some(title.to_owned());
                        body = code.to_owned();
                    }
                }
            }
            EntryKind::Task => {
                tasks::assign(&mut manual);
                if from == EntryKind::Note && heading_and_body(&body).is_some() {
                    body.drain(..2);
                }
                body = tasks::prepare_entry(body.trim_start_matches(['\r', '\n']), &manual);
            }
            EntryKind::Note => {}
        }
        let index = TagIndex::new(&body, &manual);
        ensure!(
            kind(&body, &index.labels, index.syntax.is_some()) == to,
            "Проверьте теги типа и первую строку записи"
        );
        index.apply(&tx, id, &body)?;
        if let Some(title) = snippet_title {
            tx.execute(
                "UPDATE content SET snippet_title=? WHERE rowid=?",
                params![title, id],
            )?;
        }
        tag_icons::reconcile(&tx, None)?;
        tx.commit()?;
        Ok(())
    }
}

// A Markdown heading followed by a blank line is a separate title. Keep
// source comments and ordinary first lines in the clipboard text.
fn heading_and_body(body: &str) -> Option<(&str, &str)> {
    let first = body.strip_prefix("# ")?;
    let (title, code) = first.split_once('\n')?;
    let title = title.trim_end_matches('\r');
    let code = code
        .strip_prefix("\r\n")
        .or_else(|| code.strip_prefix('\n'))?;
    (!title.trim().is_empty() && !code.trim().is_empty()).then_some((title, code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use links::Target;

    #[test]
    fn named_snippet_becomes_a_heading_or_task_title_and_round_trips_through_a_note() -> Result<()>
    {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let draft = Draft {
            body: "   print(42)\r\n\r\n".into(),
            snippet_title: "Проверка журнала".into(),
            tags: vec!["snippets/python".into(), "Коллеги".into()],
            starred: true,
            files: vec![Incoming::Png(vec![1, 2, 3])],
            ..Default::default()
        };
        let id = db.insert(&draft)?;
        let file = db.file_library("", false, None, 1)?.remove(0);
        db.set_file_tags(&file, "отчёт")?;
        db.set_note_pin(id, None, true)?;
        let peer = db.insert(&Draft {
            body: "Сосед".into(),
            ..Default::default()
        })?;
        db.set_link(Target::Note(peer), Target::Snippet(id), true)?;
        let (_, token) = db.reversible(|db| db.convert_entry(id, EntryKind::Note))?;
        let note = db.editor_entry(id)?;
        assert_eq!(
            note.body,
            format!("# {}\n\n{}", draft.snippet_title, draft.body)
        );
        assert!(note.syntax.is_none() && note.snippet_title.is_empty() && note.starred);
        assert_eq!(note.manual_tags(), ["Коллеги"]);
        assert_eq!(note.files[0], file.file);
        assert!(db.links()?.manual(Target::Note(peer), Target::Note(id)));
        db.undo_change(token.unwrap())?;
        assert_eq!(db.editor_entry(id)?.snippet_title, draft.snippet_title);
        assert_eq!(db.editor_entry(id)?.syntax.as_deref(), Some("python"));
        db.convert_entry(id, EntryKind::Note)?;
        db.convert_entry(id, EntryKind::Snippet)?;
        let snippet = db.editor_entry(id)?;
        assert_eq!(snippet.body, draft.body);
        assert_eq!(snippet.snippet_title, draft.snippet_title);
        db.convert_entry(id, EntryKind::Task)?;
        let task = db.tasks()?.remove(0);
        assert_eq!(task.title, draft.snippet_title);
        assert!(db
            .links()?
            .manual(Target::Note(peer), Target::Task(id, task.marker)));
        assert_eq!(
            db.file_library("#отчёт", false, None, 2)?[0].file,
            file.file
        );
        assert!(db.list_page("", Filter::All, 2, true, None)?[0].pinned);
        Ok(())
    }

    #[test]
    fn remove_only_the_parent_schedule_and_never_activate_tasks_from_literal_code() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let id = db.insert(&Draft {
            body: "- [ ] Несколько дел #tasks @due(2028-01-01T09:00) @p1\n- [ ] Проверить".into(),
            ..Default::default()
        })?;
        db.convert_entry(id, EntryKind::Note)?;
        assert_eq!(db.editor_entry(id)?.body, "Несколько дел\n- [ ] Проверить");
        assert_eq!(db.tasks()?.len(), 1);
        let code = "- [ ] Не напоминать #tasks @due(2030-01-02T13:10)\n```\nprint(42)";
        let second = db.insert(&Draft {
            body: code.into(),
            tags: vec!["snippets/python".into()],
            ..Default::default()
        })?;
        let (_, undo) = db.reversible(|db| db.convert_entry(second, EntryKind::Task))?;
        let tasks = db.tasks()?;
        assert_eq!(
            tasks.iter().filter(|task| task.entry_id == second).count(),
            1
        );
        assert!(tasks.iter().all(|task| task.due.is_none()));
        db.undo_change(undo.unwrap())?;
        db.convert_entry(second, EntryKind::Note)?;
        let entry = db.editor_entry(second)?;
        assert!(entry.body.contains(code));
        assert!(entry.tags.is_empty() && entry.syntax.is_none());
        assert_eq!(db.tasks()?.len(), 1);
        let third = db.insert(&Draft {
            body: "Текст #snippets/sql".into(),
            ..Default::default()
        })?;
        db.convert_entry(third, EntryKind::Note)?;
        assert_eq!(db.editor_entry(third)?.body, "Текст");
        db.change_shelf(&[third], ShelfAction::Trash, 1)?;
        assert!(db.convert_entry(third, EntryKind::Task).is_err());
        assert_eq!(db.editor_entry(third)?.body, "Текст");
        Ok(())
    }
}
