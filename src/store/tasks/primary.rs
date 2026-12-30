//! A standalone task owns the first checkbox of its entry. The remaining
//! Markdown is its description. A checklist never becomes a standalone task
//! just because its first line happens to be a checkbox.
use super::{lines, metadata_range};
use crate::{snippets, tags};
use std::{borrow::Cow, ops::Range};

pub const ROOT: &str = "tasks";

/// Only reserve the exact name. Existing #tasks/foo labels remain user tags.
pub fn builtin(tag: &str) -> bool {
    tag.trim_start_matches('#').eq_ignore_ascii_case(ROOT)
}

fn head(body: &str) -> Option<Range<usize>> {
    let first = body.lines().next()?;
    if !first.trim_start().starts_with(['-', '+', '*']) || !first.contains('[') {
        return None;
    }
    let (range, _) = lines(first).next()?;
    matches!(first[..range.start].trim(), "-" | "+" | "*").then_some(range)
}

/// For a non-snippet entry. Old quick tasks have no explicit type label;
/// recognize them in place, without a migration or changes to their offsets.
pub fn primary(body: &str, tags: &[String]) -> bool {
    !tags.iter().any(|s| snippets::is_snippet(s))
        && primary_marker(body, tags.iter().any(|s| builtin(s))).is_some()
}

pub(in crate::store) fn primary_marker(body: &str, tagged: bool) -> Option<usize> {
    let range = head(body)?;
    (tagged || body[range.end..].trim().is_empty()).then_some(range.start)
}

pub fn assign(tags: &mut Vec<String>) {
    tags.retain(|tag| !snippets::is_snippet(tag) && !builtin(tag));
    tags.push(ROOT.into());
}

/// A manual or inline system tag turns the first line into a checkbox.
/// This is idempotent and leaves the rest of the entry byte-for-byte intact.
pub fn prepare_entry(body: &str, tags: &[String]) -> String {
    prepared(body, tags).into_owned()
}

pub(in crate::store) fn prepared<'a>(body: &'a str, labels: &[String]) -> Cow<'a, str> {
    let explicit = labels.iter().any(|s| builtin(s));
    if !explicit && !body.contains('#') || snippets::manual(labels).is_some() {
        return Cow::Borrowed(body);
    }
    if !explicit {
        if !body
            .as_bytes()
            .windows(ROOT.len() + 1)
            .any(|s| s.eq_ignore_ascii_case(b"#tasks"))
        {
            return Cow::Borrowed(body);
        }
        let inline = tags::inline(body);
        if !inline.iter().any(|t| builtin(t)) || snippets::manual(&inline).is_some() {
            return Cow::Borrowed(body);
        }
    }
    if body.trim().is_empty() || head(body).is_some() {
        return Cow::Borrowed(body);
    }
    Cow::Owned(format!("- [ ] {body}"))
}

/// Convert just the parent task to prose. Its scheduling suffix belongs to
/// the removed checkbox, so repeated reminders stop. Keep all child tasks.
pub fn unassign(body: &str, labels: &mut Vec<String>) -> String {
    labels.retain(|s| !builtin(s));
    let Some(range) = head(body) else {
        return tags::rewrite(body, |s| builtin(s).then(String::new));
    };
    let mut output = body.to_owned();
    if let Some(suffix) = metadata_range(&body[range.clone()]) {
        output.replace_range(range.start + suffix.start..range.start + suffix.end, "");
    }
    let end = range.start + 3;
    let space = usize::from(output[end..].starts_with([' ', '\t']));
    output.drain(..end + space);
    if output.contains('#') {
        output = tags::rewrite(&output, |s| builtin(s).then(String::new));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{
        links::Target::{File, Note, Snippet, Task},
        Draft, Filter, Incoming, LibraryIndex, Store,
    };
    use anyhow::Result;

    fn note(body: &str) -> Draft {
        Draft {
            body: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn conversion_is_idempotent_and_respects_code_and_nested_labels() {
        let mut tags = vec![
            "Работа".into(),
            "snippets/python".into(),
            "tasks/team".into(),
        ];
        assign(&mut tags);
        assign(&mut tags);
        assert_eq!(tags, ["Работа", "tasks/team", "tasks"]);
        let original = "Сводка  \r\n\r\n- [ ] Подзадача #личное @p1\r\n";
        let task = prepare_entry(original, &tags);
        assert_eq!(task, format!("- [ ] {original}"));
        assert_eq!(prepare_entry(&task, &tags), task);
        assert!(primary(&task, &tags));
        assert!(!primary(&task, &[]));
        assert_eq!(unassign(&task, &mut tags), original);
        assert_eq!(tags, ["Работа", "tasks/team"]);
        assert_eq!(prepare_entry(original, &tags), original);
        for literal in ["`#tasks`", "~~~\n#TASKS\n~~~", "#tasks/team", "#tasks2"] {
            assert_eq!(prepare_entry(literal, &[]), literal);
        }
        let code = "print('x') #tasks";
        assert_eq!(prepare_entry(code, &["snippets/python".into()]), code);
        assert_eq!(prepare_entry("Отчёт #TASKS", &[]), "- [ ] Отчёт #TASKS");
        assert_eq!(
            unassign("- [X] Отчёт #TASKS @due(2024-01-02T10:15) @p1", &mut tags),
            "Отчёт"
        );
        assign(&mut tags);
        snippets::assign(&mut tags, "snippets/sql");
        assert_eq!(tags, ["Работа", "tasks/team", "snippets/sql"]);
    }

    #[test]
    fn converting_a_card_preserves_links_history_files_and_its_identity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let target = Note(db.insert(&note("Справка"))?);
        let id = db.insert(&Draft {
            files: vec![Incoming::Png(vec![1, 2, 3])],
            starred: true,
            tags: vec!["Работа".into()],
            ..note("Звонок\r\nДетали [[Справка]]\r\n- [ ] Подготовить")
        })?;
        let original = db.editor_entry(id)?;
        let from = Note(db.insert(&note("Журнал\n[[Звонок]]"))?);
        let child = Task(id, db.tasks()?[0].marker);
        db.set_link(target, Note(id), true)?;
        db.set_link(Note(id), File(id, 0), true)?;
        db.set_link(from, child, true)?;
        db.record_visit(Note(id))?;
        assert_eq!(db.links()?.resolve("Звонок").unwrap().target, Note(id));

        assert_eq!(db.add_tag_to_entries(&[id, id], "#tasks")?, 1);
        assert!(!db.add_tag(id, "TASKS")?);
        let card = db.editor_entry(id)?;
        assert!(card.starred);
        assert_eq!(card.body, format!("- [ ] {}", original.body));
        assert_eq!(card.files, original.files);
        assert_eq!(card.manual_tags(), ["Работа", "tasks"]);
        let mut cache = LibraryIndex::default();
        let (links, tasks, catalog) = db.refresh_index(&mut cache)?;
        assert_eq!(catalog, db.catalog()?);
        assert_eq!(tasks.len(), 2);
        assert!(tasks.iter().all(|t| t.inherited_tags == ["Работа"]));
        let parent = Task(id, tasks[0].marker);
        assert_eq!(links.resolve("Звонок").unwrap().target, parent);
        assert!(links.get(Note(id)).is_none());
        assert!(links.manual(target, parent));
        assert!(links.manual(parent, File(id, 0)));
        assert!(links.manual(from, Task(id, tasks[1].marker)));
        assert_eq!(db.recent_items()?.0, [parent]);
        assert!(links
            .backlinks(target)
            .iter()
            .any(|item| item.target == parent));
        assert!(!links.unresolved(from));
        assert_eq!(db.quick_targets("", Some(id), 1)?[0].1, "Звонок");

        db.set_editor_tags(id, &["Работа".into()])?;
        let (links, tasks, catalog) = db.refresh_index(&mut cache)?;
        assert_eq!(catalog, db.catalog()?);
        assert_eq!(db.editor_entry(id)?.body, original.body);
        assert_eq!(tasks.len(), 1);
        assert!(links.manual(target, Note(id)));
        assert!(links.manual(from, child));
        assert!(links.manual(Note(id), File(id, 0)));
        assert_eq!(db.recent_items()?.0, [Note(id)]);

        db.add_tag(id, "tasks")?;
        db.add_tag(id, "snippets/python")?;
        let code = db.editor_entry(id)?;
        assert_eq!(code.body, original.body);
        assert_eq!(code.manual_tags(), ["Работа", "snippets/python"]);
        assert_eq!(code.files, original.files);
        assert!(db.tasks()?.is_empty());
        assert!(db.links()?.manual(target, Snippet(id)));
        assert_eq!(db.links()?.resolve("Звонок").unwrap().target, Snippet(id));
        assert!(!db.versions(id)?.is_empty());
        Ok(())
    }

    #[test]
    fn old_tasks_and_checklists_are_found_once_without_rewriting_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let text = "- [ ] Созвон @due(2020-01-01T10:00) @p2";
        let legacy = db.insert(&note(text))?;
        let list = db.insert(&note("- [ ] Раз\n- [ ] Два"))?;
        let sample = db.insert(&note("~~~\n- [ ] Пример\n~~~"))?;
        let snippet = db.insert(&Draft {
            tags: vec!["snippets/python".into()],
            ..note("- [ ] code #tasks")
        })?;
        let parent = db.insert(&Draft {
            tags: vec!["tasks".into()],
            ..note("Дело\nКомментарий\n- [ ] Шаг")
        })?;
        drop(db);
        let mut db = Store::open(dir.path())?;
        assert_eq!(db.editor_entry(legacy)?.body, text);
        assert!(db.editor_entry(legacy)?.tags.is_empty());
        assert!(db.versions(legacy)?.is_empty());
        assert_eq!(db.search("", false, 9)?.len(), 5);
        assert_eq!(
            db.search("#TASKS", false, 9)?
                .iter()
                .map(|e| e.id)
                .collect::<Vec<_>>(),
            [parent, list, legacy]
        );
        assert_eq!(db.search_tags("#snippets", false, 9, false)?[0].id, snippet);
        assert!(db.links()?.get(Note(list)).is_some());
        assert_eq!(db.catalog()?.notes, 2);
        assert_eq!(db.catalog()?.untagged, 5);
        assert_eq!(db.search_filtered("", Filter::Untagged, 9, true)?.len(), 5);
        assert!(db.links()?.get(Note(sample)).is_some());
        db.tag_untagged(&[snippet, parent], &["входящие".into()])?;
        assert_eq!(db.catalog()?.untagged, 3);
        assert_eq!(db.editor_entry(snippet)?.syntax.as_deref(), Some("python"));
        assert_eq!(
            db.editor_entry(parent)?.manual_tags(),
            ["tasks", "входящие"]
        );
        db.set_editor_tags(legacy, &[])?;
        assert_eq!(db.editor_entry(legacy)?.body, "Созвон");
        assert!(db
            .take_due_reminders(chrono::Local::now().naive_local())?
            .is_empty());
        assert!(db.links()?.get(Note(legacy)).is_some());
        Ok(())
    }

    #[test]
    fn a_typed_task_tag_survives_a_rename_and_a_new_subtask_without_stealing_links() -> Result<()> {
        use super::super::TaskDraft;
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&note("Созвон #tasks\nОписание"))?;
        let first = db.tasks()?.remove(0);
        let src = Note(db.insert(&note("Источник"))?);
        let parent = Task(id, first.marker);
        db.set_link(src, parent, true)?;
        db.edit_task(
            &first,
            &TaskDraft {
                title: "Встреча".into(),
                ..TaskDraft::from(&first)
            },
        )?;
        let entry = db.editor_entry(id)?;
        assert!(primary(&entry.body, &entry.tags));
        db.update_checked(
            &entry,
            &Draft {
                tags: entry.manual_tags().to_vec(),
                ..note("- [ ] Разговор\nОписание\n- [ ] Встреча")
            },
        )?;
        assert!(db.links()?.manual(src, parent));
        assert_eq!(db.links()?.get(parent).unwrap().title, "Разговор");
        db.set_editor_tags(id, &[])?;
        assert_eq!(
            db.editor_entry(id)?.body,
            "Разговор\nОписание\n- [ ] Встреча"
        );
        Ok(())
    }

    #[test]
    fn undo_promotion_separates_existing_parent_and_first_checkbox_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&note("- [ ] Раз\n- [ ] Два"))?;
        let parent = Note(id);
        let first = Task(id, 2);
        let a = Note(db.insert(&note("Ссылка на заметку"))?);
        let b = Note(db.insert(&note("Ссылка на задачу"))?);
        db.set_link(a, parent, true)?;
        db.set_link(b, first, true)?;
        let (_, undo) = db.reversible(|db| db.add_tag(id, ROOT))?;
        let links = db.links()?;
        assert!(links.manual(a, first));
        assert!(links.manual(b, first));
        db.undo_change(undo.unwrap())?;
        let links = db.links()?;
        assert!(links.manual(a, parent));
        assert!(links.manual(b, first));
        assert!(!links.manual(a, first));
        assert!(!links.manual(b, parent));
        Ok(())
    }

    #[test]
    fn protected_root_keeps_legacy_user_labels_and_rejects_partial_drops() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let catalog = db.catalog()?.with_snippets();
        assert!(catalog.contains_tag("TaSkS"));
        assert!(catalog.tag_delete("tasks").is_err());
        assert!(catalog.tag_rename("tasks", "x").is_err());
        assert!(db.set_tag_pin("tasks", true).is_err());
        assert!(db.set_tag_icon("tasks", None).is_err());
        let id = db.insert(&note("Текст #tasks/личное"))?;
        let plan = db.catalog()?.tag_rename("tasks/личное", "команда")?;
        db.apply_tag_change(&plan)?;
        assert_eq!(db.editor_entry(id)?.body, "Текст #tasks/команда");
        // Simulate a pre-existing reserved spelling, without a conversion.
        db.db.execute(
            "UPDATE content SET tags='Tasks',tag_keys=char(10)||'tasks'||char(10) WHERE rowid=?",
            [id],
        )?;
        db.db
            .execute("UPDATE entries SET manual_tag_count=1 WHERE id=?", [id])?;
        drop(db);
        let mut db = Store::open(dir.path())?;
        let old = db.editor_entry(id)?;
        assert_eq!(old.body, "Текст #tasks/команда");
        assert!(db.tasks()?.is_empty());
        assert_eq!(db.search("#tasks", false, 10)?[0].id, id);
        assert!(db.add_tag_to_entries(&[id, i64::MAX], "tasks").is_err());
        assert_eq!(db.editor_entry(id)?.body, old.body);
        assert!(db.add_tag(id, "tasks")?);
        assert_eq!(db.tasks()?[0].title, "Текст");
        Ok(())
    }
}
