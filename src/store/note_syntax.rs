//! The body stays verbatim. Only Markdown participates in inline tag and task parsing.
use super::*;

pub const SYNTAXES: &[(&str, &str)] = &[
    ("text", "Обычный текст"),
    ("auto", "Код · авто"),
    ("bash", "Bash"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("go", "Go"),
    ("java", "Java"),
    ("js", "JavaScript"),
    ("json", "JSON"),
    ("powershell", "PowerShell"),
    ("python", "Python"),
    ("rust", "Rust"),
    ("sql", "SQL"),
    ("ts", "TypeScript"),
];

pub(super) fn upgrade(db: &Connection) -> Result<()> {
    if !db
        .prepare("SELECT 1 FROM pragma_table_info('entries') WHERE name='syntax'")?
        .exists([])?
    {
        db.execute("ALTER TABLE entries ADD COLUMN syntax TEXT", [])?;
    }
    Ok(())
}

pub(super) fn validate(language: Option<&str>) -> Result<()> {
    ensure!(
        language.is_none_or(|value| SYNTAXES.iter().any(|(key, _)| *key == value)),
        "Неизвестный синтаксис"
    );
    Ok(())
}

impl Store {
    pub fn set_syntax(&mut self, id: i64, language: Option<&str>) -> Result<()> {
        validate(language)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (body,tags,count):(String,String,Option<usize>)=tx.query_row(
            "SELECT c.body,c.tags,e.manual_tag_count FROM entries e JOIN content c ON e.id=c.rowid
             LEFT JOIN shelves s ON s.entry_id=e.id WHERE e.id=? AND s.trashed_at IS NULL",
            [id], |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))
        ).context("Запись недоступна")?;
        let manual: Vec<_> = tags
            .lines()
            .take(count.unwrap_or(usize::MAX))
            .map(str::to_owned)
            .collect();
        tx.execute(
            "UPDATE entries SET syntax=? WHERE id=?",
            params![language, id],
        )?;
        let index = TagIndex::for_note(&body, &manual, language.is_some());
        if index.labels != tags {
            index.apply(&tx, id, &body)?;
            tag_icons::reconcile(&tx, None)?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_literal_across_retagging_and_reopening() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let body = "  #рабочее\n\tprint('привет')  \n- [ ] задача @due(2025-04-06T11:35)\n";
        let id = db.insert(&Draft {
            body: body.into(),
            syntax: Some("python".into()),
            tags: vec!["код".into()],
            ..Default::default()
        })?;
        assert!(db.tasks()?.is_empty());
        assert!(db.search("#рабочее", false, 1)?.is_empty());
        let other = db.insert(&Draft {
            body: "другая #рабочее".into(),
            ..Default::default()
        })?;
        assert!(db.add_tag(id, "рабочее")?);
        let plan = db.catalog()?.tag_rename("рабочее", "проект")?;
        db.apply_tag_change(&plan)?;
        db.set_tags(id, &["скрипты".into()])?;
        db.delete(other)?;
        drop(db);
        let db = Store::open(dir.path())?;
        let saved = db.search("привет #скрипты", false, 1)?.remove(0);
        assert_eq!(saved.syntax.as_deref(), Some("python"));
        assert_eq!(saved.body, body);
        assert_eq!(saved.tags, ["скрипты"]);
        assert_eq!(saved.manual_tags(), ["скрипты"]);
        Ok(())
    }

    #[test]
    fn switching_syntax_reindexes_markdown_without_replacing_files_or_copying_text() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let body = "- [ ] купить #молоко\n";
        let id = db.insert(&Draft {
            body: body.into(),
            files: vec![Incoming::Png(vec![42; 16])],
            tags: vec!["магазин".into()],
            ..Default::default()
        })?;
        let original = db.search("#молоко", false, 1)?.remove(0);
        let task = db.tasks()?.remove(0);
        db.set_syntax(id, Some("text"))?;
        assert!(db.tasks()?.is_empty());
        assert!(db.set_task_done(&task, true).is_err());
        assert!(db.search("#молоко", false, 1)?.is_empty());
        assert_eq!(db.search("#магазин", false, 1)?.len(), 1);
        db.set_syntax(id, None)?;
        assert_eq!(db.tasks()?.len(), 1);
        assert!(db.set_syntax(id, Some("unknown")).is_err());
        let restored = db.search("#молоко", false, 1)?.remove(0);
        assert_eq!(restored.syntax, None);
        assert_eq!(restored.body, body);
        assert_eq!(restored.files[0].path, original.files[0].path);
        db.change_shelf(&[id], ShelfAction::Trash, 1)?;
        assert!(db.set_syntax(id, Some("python")).is_err());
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
        db.db
            .execute("ALTER TABLE entries DROP COLUMN syntax", [])?;
        drop(db);
        let mut db = Store::open(dir.path())?;
        assert_eq!(db.search("#рабочее", false, 1)?[0].syntax, None);
        assert_eq!(db.tasks()?.len(), 1);
        db.set_syntax(id, Some("bash"))?;
        assert!(db.tasks()?.is_empty());
        Ok(())
    }
}
