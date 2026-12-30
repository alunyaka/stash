//! Upgrade independent pre-0.1.23 syntax choices into manual snippet tags.
//! entries.syntax remains a derived cache for SQL task filtering.
use super::*;
use crate::snippets;

pub(super) fn upgrade(db: &Connection) -> Result<()> {
    if !db
        .prepare("SELECT 1 FROM pragma_table_info('entries') WHERE name='syntax'")?
        .exists([])?
    {
        db.execute("ALTER TABLE entries ADD COLUMN syntax TEXT", [])?;
    }
    Ok(())
}

/// FTS5 doesn't support ADD COLUMN. Replace its table in a single transaction,
/// retaining rowids, tags, file contents and OCR without re-reading attachments.
pub(super) fn upgrade_titles(db: &mut Connection) -> Result<()> {
    if db
        .prepare("SELECT 1 FROM pragma_table_info('content') WHERE name='snippet_title'")?
        .exists([])?
    {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE VIRTUAL TABLE content_with_titles USING fts5(
             body, tags, file_text, tag_keys UNINDEXED, snippet_title, tokenize='unicode61'
         );
         INSERT INTO content_with_titles(rowid,body,tags,file_text,tag_keys,snippet_title)
             SELECT rowid,body,tags,file_text,tag_keys,'' FROM content;
         DROP TABLE content;
         ALTER TABLE content_with_titles RENAME TO content;",
    )
    .context("Не удалось обновить поиск по названиям сниппетов")?;
    tx.commit()?;
    Ok(())
}

pub(super) const VERSION: u32 = 2;

pub(super) fn migrate(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
    if version >= VERSION {
        return Ok(());
    }
    if version == 0 {
        migrate_syntax(&tx)?;
    }
    migrate_types(&tx)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    Ok(())
}

fn migrate_syntax(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    // FTS rows may move during writes. Read only affected IDs up front.
    // Hidden entries must be ready when they are eventually restored.
    let ids = tx
        .prepare(
            "SELECT e.id FROM entries e JOIN content c ON c.rowid=e.id
         WHERE e.syntax IS NOT NULL OR instr(c.tag_keys, char(10)||'snippets'||char(10))>0
         OR instr(c.tag_keys, char(10)||'snippets/')>0",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    for &id in &ids {
        let (body, labels, count, language): (String, String, Option<usize>, Option<String>) = tx
            .query_row(
            "SELECT c.body,c.tags,e.manual_tag_count,e.syntax FROM content c
             JOIN entries e ON c.rowid=e.id WHERE e.id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let count = count.unwrap_or_else(|| labels.lines().count());
        let mut manual: Vec<_> = labels.lines().take(count).map(str::to_owned).collect();
        ensure!(manual.len() == count, "Повреждены теги записи №{id}");
        if let Some(language) = language {
            let key = if SYNTAXES.iter().any(|(key, _)| *key == language) {
                &language
            } else {
                "text"
            };
            snippets::assign(&mut manual, &snippets::path(key));
        }
        TagIndex::new(&body, &manual).apply(tx, id, &body)?;
    }
    if !ids.is_empty() {
        tag_icons::reconcile(tx, None)?;
    }
    Ok(())
}

/// Before 0.4.4 an ordinary personal tag could be hidden below #tasks.
/// Preserve the type of each existing entry and promote only those labels.
/// This also updates archived and trashed entries, in the same transaction.
fn migrate_types(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    use crate::tags::{normalize_task_paths, promoted_task_label};

    let ids = tx
        .prepare(
            "SELECT rowid FROM content WHERE instr(tag_keys, char(10)||'tasks/')>0
          OR (instr(tag_keys, char(10)||'snippets/')>0
          AND rowid IN (SELECT id FROM entries WHERE syntax='auto'))",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let mut moved = false;
    for id in ids {
        let (labels, count, literal): (String, Option<usize>, bool) = tx.query_row(
            "SELECT c.tags,e.manual_tag_count,e.syntax IS NOT NULL FROM content c
             JOIN entries e ON e.id=c.rowid WHERE e.id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if !labels.lines().any(|t| crate::tags::task_child(t).is_some()) {
            // Old custom snippet labels used auto-detection. Recompute just
            // the syntax cache, without reading, rewriting or versioning code.
            let tags: Vec<_> = labels.lines().map(str::to_owned).collect();
            if snippets::manual(&tags) == Some("text") {
                tx.execute("UPDATE entries SET syntax='text' WHERE id=?", [id])?;
            }
            continue;
        }
        moved = true;
        let mut manual = tasks::manual_tags(&labels, count)?;
        for label in &mut manual {
            if let Some(new) = promoted_task_label(label) {
                *label = new;
            }
        }
        let body: String =
            tx.query_row("SELECT body FROM content WHERE rowid=?", [id], |r| r.get(0))?;
        let text = if literal {
            std::borrow::Cow::Borrowed(body.as_str())
        } else {
            normalize_task_paths(&body, false)
        };
        TagIndex::new(&text, &manual).apply(tx, id, &text)?;
    }
    if moved {
        // Keep the existing destination on collision, just as a user merge
        // would. Scoped pins must move before reconciling unused paths.
        let paths = tx
            .prepare(
                "SELECT path FROM tag_pins WHERE path LIKE 'tasks/%'
             UNION SELECT path FROM tag_icons WHERE path LIKE 'tasks/%'
             UNION SELECT scope FROM note_pins WHERE scope LIKE 'tasks/%'",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for path in paths {
            if let Some(target) = promoted_task_label(&path).filter(|s| !s.is_empty()) {
                tx.execute(
                    "UPDATE OR IGNORE tag_pins SET path=? WHERE path=?",
                    [&target, &path],
                )?;
                tx.execute(
                    "UPDATE OR IGNORE tag_icons SET path=? WHERE path=?",
                    [&target, &path],
                )?;
                tx.execute(
                    "UPDATE OR IGNORE note_pins SET scope=? WHERE scope=?",
                    [&target, &path],
                )?;
            }
        }
        tag_icons::reconcile(tx, None)?;
    }
    Ok(())
}

impl Catalog {
    /// Virtual destinations are available even before the first task or snippet.
    /// Keep them out of the persisted tag index and the untagged count.
    pub fn with_snippets(mut self) -> Self {
        let root = match self.tag_position(snippets::ROOT) {
            Ok(i) => self.tags[i].0.clone(),
            Err(i) => {
                self.tags.insert(i, (snippets::ROOT.to_owned(), 0));
                snippets::ROOT.to_owned()
            }
        };
        for &(key, _) in SYNTAXES {
            if key == "auto" {
                continue;
            }
            let path = format!("{root}/{key}");
            if let Err(i) = self.tag_position(&path) {
                self.tags.insert(i, (path, 0));
            }
        }
        if let Err(i) = self.tag_position(tasks::ROOT) {
            self.tags.insert(i, (tasks::ROOT.to_owned(), 0));
        }
        self.pinned_tags.retain(|tag| !crate::tags::builtin(tag));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_preserves_legacy_tasks_notes_pins_and_literal_snippets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let code = "print(123) #tasks/личное";
        let add = |db: &mut Store,
                   body: &str,
                   labels: &str,
                   count: usize,
                   literal: bool|
         -> Result<i64> {
            let id = db.insert(&Draft {
                body: "Старт".into(),
                ..Draft::default()
            })?;
            db.db.execute(
                "UPDATE entries SET syntax=?, manual_tag_count=? WHERE id=?",
                params![literal.then_some("auto"), count, id],
            )?;
            db.db.execute(
                "UPDATE content SET body=?,tags=?,tag_keys=?,snippet_title=? WHERE rowid=?",
                params![
                    body,
                    labels,
                    format!("\n{}\n", labels.to_lowercase()),
                    if literal { "Мой пример" } else { "" },
                    id
                ],
            )?;
            Ok(id)
        };
        let task = add(
            &mut db,
            "- [ ] Тест #tasks/Личное @p2",
            "tasks\ntasks/Личное",
            1,
            false,
        )?;
        let note = add(
            &mut db,
            "Текст #tasks/Личное `#tasks/код`",
            "tasks/Личное",
            0,
            false,
        )?;
        let archived = add(&mut db, "Архив", "tasks/Проект/Логи\nпроект/логи", 2, false)?;
        let snippet = add(&mut db, code, "snippets/особый\ntasks/Личное", 2, true)?;
        let deleted = add(&mut db, code, "snippets/произвольный", 1, true)?;
        db.set_note_pin(task, Some("tasks/личное"), true)?;
        db.set_tag_pin("tasks/личное", true)?;
        db.set_tag_icon("tasks/личное", Some(TagIcon::Builtin("star".into())))?;
        db.change_shelf(&[archived], ShelfAction::Archive, 10)?;
        db.change_shelf(&[deleted], ShelfAction::Trash, 11)?;
        db.db.execute_batch(
            "PRAGMA user_version=1;
             CREATE TRIGGER interrupt_tags BEFORE UPDATE ON entries WHEN OLD.id=2
             BEGIN SELECT RAISE(ABORT, 'simulate interrupted migration'); END;",
        )?;
        drop(db);
        assert!(Store::open(dir.path()).is_err());
        let conn = Connection::open(dir.path().join("stash.sqlite3"))?;
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?,
            1
        );
        assert_eq!(
            conn.query_row("SELECT body FROM content WHERE rowid=?", [task], |row| {
                row.get::<_, String>(0)
            })?,
            "- [ ] Тест #tasks/Личное @p2"
        );
        conn.execute_batch("DROP TRIGGER interrupt_tags")?;
        drop(conn);
        for _ in 0..2 {
            let db = Store::open(dir.path())?;
            let catalog = db.catalog()?;
            assert!(!catalog.is_parent("tasks"));
            assert_eq!(catalog.pinned_tags, ["Личное"]);
            assert_eq!(catalog.icons["личное"], TagIcon::Builtin("star".into()));
            assert_eq!(db.tasks()?.len(), 1);
            let card = &db.tasks()?[0];
            assert_eq!(card.tags, ["Личное"]);
            assert_eq!(card.priority, 2);
            let found = db.search("#личное", false, 4)?;
            assert_eq!(found.len(), 3);
            assert_eq!(found[0].id, task);
            assert!(found[0].pinned);
            assert_eq!(db.editor_entry(note)?.body, "Текст #Личное `#tasks/код`");
            let archive = db
                .search_filtered("#проект/логи", Filter::Archive, 1, true)?
                .remove(0);
            assert_eq!(archive.manual_tags(), ["Проект/Логи"]);
            for row in [
                db.editor_entry(snippet)?,
                db.search_filtered("", Filter::Trash, 1, true)?.remove(0),
            ] {
                assert_eq!(row.syntax.as_deref(), Some("text"));
                assert_eq!(row.body, code);
                assert_eq!(row.snippet_title, "Мой пример");
            }
            assert_eq!(db.versions(task)?.len(), 1);
            assert!(db.versions(deleted)?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn code_is_literal_across_retagging_and_reopening() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let body = "  #рабочее\n\tprint('привет')  \n- [ ] задача @due(2025-04-06T11:35)\n";
        let id = db.insert(&Draft {
            body: body.into(),
            tags: vec!["код".into(), "snippets/python".into()],
            ..Default::default()
        })?;
        assert!(db.tasks()?.is_empty());
        assert!(db.search("#рабочее", false, 1)?.is_empty());
        assert!(db.add_tag(id, "snippets/yara")?);
        let plan = db.catalog()?.tag_rename("код", "проект")?;
        db.apply_tag_change(&plan)?;
        drop(db);
        let db = Store::open(dir.path())?;
        let saved = db
            .search("привет #проект #snippets/yara", false, 1)?
            .remove(0);
        assert_eq!(saved.syntax.as_deref(), Some("yara"));
        assert_eq!(saved.body, body);
        assert_eq!(saved.tags, ["проект", "snippets/yara"]);
        assert_eq!(saved.manual_tags(), saved.tags);
        assert!(db.search("#snippets/python", false, 1)?.is_empty());
        Ok(())
    }

    #[test]
    fn switching_tags_reindexes_markdown_without_replacing_files_or_copying_text() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let body = "- [ ] купить #молоко\n";
        let id = db.insert(&Draft {
            body: body.into(),
            files: vec![Incoming::Png(vec![42; 16])],
            tags: vec!["магазин".into(), "tasks".into()],
            ..Default::default()
        })?;
        let original = db.search("#молоко", false, 1)?.remove(0);
        let task = db.tasks()?.remove(0);
        db.add_tag(id, "snippets/text")?;
        assert!(db.tasks()?.is_empty());
        assert!(db.set_task_done(&task, true).is_err());
        assert!(db.search("#молоко", false, 1)?.is_empty());
        assert_eq!(db.search("#магазин", false, 1)?.len(), 1);
        // The standalone checkbox and its schedule are not code. Switching
        // back yields an ordinary note unless the task tag is chosen again.
        assert_eq!(db.editor_entry(id)?.body, "купить #молоко\n");
        db.set_tags(id, &["магазин".into()])?;
        assert!(db.tasks()?.is_empty());
        let restored = db.search("#молоко", false, 1)?.remove(0);
        assert_eq!(restored.syntax, None);
        assert_eq!(restored.body, "купить #молоко\n");
        assert_eq!(restored.files[0].path, original.files[0].path);
        db.change_shelf(&[id], ShelfAction::Trash, 1)?;
        assert!(db.add_tag(id, "snippets/python").is_err());
        Ok(())
    }

    #[test]
    fn previous_library_defaults_to_markdown() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            body: "- [ ] задача #рабочее".into(),
            ..Default::default()
        })?;
        // Recreate the pre-syntax schema, which also lacked its partial index.
        db.db.execute_batch(
            "DROP INDEX snippet_entries;
             ALTER TABLE entries DROP COLUMN syntax;",
        )?;
        drop(db);
        let mut db = Store::open(dir.path())?;
        assert_eq!(db.search("#рабочее", false, 1)?[0].syntax, None);
        assert_eq!(db.tasks()?.len(), 1);
        db.add_tag(id, "snippets/bash")?;
        assert!(db.tasks()?.is_empty());
        Ok(())
    }

    #[test]
    fn builtins_are_permanent_empty_drop_targets_outside_tag_maintenance() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            body: "body".into(),
            ..Default::default()
        })?;
        let catalog = db.catalog()?.with_snippets();
        assert_eq!(catalog.untagged, 1);
        assert!(catalog.is_parent("SNIPPETS"));
        for &(key, _) in SYNTAXES {
            let path = snippets::path(key);
            assert!(catalog.contains_tag(&path));
            assert!(catalog.tag_delete(&path).is_err());
            assert!(catalog.tag_move(&path, "snippets").is_err());
            assert!(catalog.tag_rename(&path, "test").is_err());
        }
        assert_eq!(db.add_tag_to_entries(&[id, id], "snippets/python")?, 1);
        assert_eq!(db.add_tag_to_entries(&[id], "snippets/python")?, 0);
        let catalog = db.catalog()?.with_snippets();
        assert_eq!(catalog.untagged, 1);
        assert!(catalog.tags.contains(&("snippets".into(), 1)));
        assert!(db.set_tag_pin("snippets", true).is_err());
        assert!(db.set_tag_icon("Snippets/python", None).is_err());
        assert_eq!(db.search_tags("#snippets", false, 10, true)?.len(), 1);
        Ok(())
    }

    #[test]
    fn bulk_switch_is_atomic_and_preserves_the_original_attachments_and_global_pins() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut ids = Vec::new();
        for body in ["#python\n\treturn 12\n", "    #include <time.h>\n"] {
            ids.push(db.insert(&Draft {
                body: body.into(),
                tags: vec!["work".into(), "snippets/python".into()],
                files: vec![Incoming::Png(vec![88; 14])],
                ..Default::default()
            })?);
        }
        db.set_note_pin(ids[0], None, true)?;
        db.set_note_pin(ids[0], Some("snippets/python"), true)?;
        let before = db.search("", false, 2)?;
        assert!(db
            .add_tag_to_entries(&[ids[0], -1], "snippets/yara")
            .is_err());
        assert_eq!(db.search("#snippets/python", false, 3)?.len(), 2);
        assert_eq!(db.add_tag_to_entries(&ids, "snippets/yara")?, 2);
        let after = db.search("", false, 2)?;
        for (a, b) in before.iter().zip(&after) {
            assert_eq!(
                (a.id, &a.body, a.pinned, a.created_at),
                (b.id, &b.body, b.pinned, b.created_at)
            );
            assert_eq!(a.files[0].path, b.files[0].path);
            assert_eq!(b.syntax.as_deref(), Some("yara"));
            assert_eq!(b.tags, ["work", "snippets/yara"]);
        }
        assert_eq!(db.search("#snippets/yara", false, 5)?.len(), 2);
        assert!(db.search("#snippets/python", false, 5)?.is_empty());
        assert!(!db
            .db
            .prepare("SELECT 1 FROM note_pins WHERE scope='snippets/python'")?
            .exists([])?);
        Ok(())
    }

    #[test]
    fn old_syntax_on_every_shelf_migrates_once_and_rollback_is_atomic() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut ids = Vec::new();
        let code = "  #include <stdio.h>\r\n\t#warning\n- [ ] завтра в 10:00 текст\n";
        for lang in ["python", "auto", "text"] {
            let id = db.insert(&Draft {
                inline: Vec::new(),
                snippet_title: String::new(),
                body: "legacy".into(),
                tags: vec!["work".into()],
                starred: true,
                files: vec![Incoming::Png(vec![47; 15])],
            })?;
            db.db
                .execute("UPDATE entries SET syntax=? WHERE id=?", params![lang, id])?;
            db.db
                .execute("UPDATE content SET body=? WHERE rowid=?", params![code, id])?;
            ids.push(id);
        }
        db.change_shelf(&[ids[1]], ShelfAction::Archive, 11)?;
        db.change_shelf(&[ids[2]], ShelfAction::Trash, 12)?;
        db.db.execute_batch(
            "PRAGMA user_version=0;
            CREATE TRIGGER interrupt_upgrade BEFORE UPDATE ON entries WHEN OLD.id=2
            BEGIN SELECT RAISE(ABORT, 'simulate interrupted upgrade'); END;",
        )?;
        drop(db);
        assert!(Store::open(dir.path()).is_err());
        let conn = Connection::open(dir.path().join("stash.sqlite3"))?;
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, usize>(0))?,
            0
        );
        assert!(!conn
            .prepare("SELECT 1 FROM content WHERE tags <> 'work'")?
            .exists([])?);
        conn.execute_batch("DROP TRIGGER interrupt_upgrade")?;
        drop(conn);
        for _ in 0..2 {
            let db = Store::open(dir.path())?;
            for (filter, key) in [
                (Filter::All, "python"),
                (Filter::Archive, "auto"),
                (Filter::Trash, "text"),
            ] {
                let tag = snippets::path(key);
                let e = db
                    .search_filtered(&format!("#{tag}"), filter, 10, true)?
                    .remove(0);
                assert_eq!(e.syntax.as_deref(), Some(key));
                assert_eq!(e.manual_tags(), ["work", tag.as_str()]);
                assert!(e.starred);
                assert_eq!(e.body, code);
                assert_eq!(fs::read(&e.files[0].path)?, vec![47; 15]);
            }
            assert_eq!(db.catalog()?.count, 1);
            assert!(db.tasks()?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn inline_snippet_path_indexes_only_the_marker_and_can_be_removed_in_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let src = "#Snippets/YARA\n  #counter > 1\n- [ ] hello";
        let id = db.insert(&Draft {
            body: src.to_owned(),
            tags: vec!["lab".into()],
            ..Default::default()
        })?;
        let row = db.search("#snippets/yara", false, 1)?.remove(0);
        assert_eq!(row.tags, ["lab", "Snippets/YARA"]);
        assert_eq!(row.manual_tags(), ["lab"]);
        assert_eq!(row.syntax.as_deref(), Some("yara"));
        assert!(db.tasks()?.is_empty());
        db.update(
            id,
            &Draft {
                body: "- [ ] hello #back".into(),
                tags: row.manual_tags().to_vec(),
                ..Default::default()
            },
        )?;
        assert_eq!(db.tasks()?.len(), 1);
        assert_eq!(db.search("#back", false, 1)?[0].syntax, None);
        Ok(())
    }
}

#[cfg(test)]
mod title_tests;
