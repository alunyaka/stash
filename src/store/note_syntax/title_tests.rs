use super::*;

#[test]
fn title_is_searchable_but_not_code_tags_or_tasks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let mut draft = Draft {
        snippet_title: "  Проверка приветствия #внешний  ".into(),
        body: "  rule Greeting {\r\n\tcondition: true\r\n}\r\n".into(),
        tags: vec!["snippets/yara".into(), "Работа/Правила".into()],
        files: vec![Incoming::Png(vec![0, 1])],
        ..Default::default()
    };
    let id = db.insert(&draft)?;
    drop(db);
    let mut db = Store::open(dir.path())?;
    let note = db
        .search_filtered("ПРОВЕР greeting #snippets #работа", Filter::All, 1, true)?
        .remove(0);
    assert_eq!(note.id, id);
    assert_eq!(note.body, draft.body);
    assert_eq!(note.snippet_title, draft.snippet_title.trim());
    assert_eq!(note.tags, draft.tags);
    assert!(db.search("#внешний", false, 1)?.is_empty());

    draft.files = vec![Incoming::File(note.files[0].path.clone())];
    draft.snippet_title = "Нельзя\nв две строки".into();
    assert!(db.update(id, &draft).is_err());
    assert_eq!(
        db.search("провер", false, 1)?[0].snippet_title,
        note.snippet_title
    );
    draft.snippet_title = "- [ ] Поздороваться завтра в 10:00".into();
    db.update(id, &draft)?;
    assert!(db.search("провер", false, 1)?.is_empty());
    assert!(db.tasks()?.is_empty());
    db.add_tag(id, "snippets/python")?;
    assert_eq!(
        db.search("поздор #snippets/python", false, 1)?[0].body,
        draft.body
    );
    db.change_shelf(&[id], ShelfAction::Archive, 1)?;
    assert!(db.gallery("поздор", false, 1)?.is_empty());
    let image = db.gallery("поздор #работа", true, 1)?.remove(0);
    assert_eq!(image.title, draft.snippet_title);
    assert_eq!(image.file.path, note.files[0].path);
    db.change_shelf(&[id], ShelfAction::Unarchive, 2)?;
    db.set_tags(id, &["Работа".into()])?;
    assert!(db.search("поздор", false, 1)?.is_empty());
    assert!(db.search("greeting", false, 1)?[0].snippet_title.is_empty());
    Ok(())
}

#[test]
fn v23_fts_upgrade_preserves_rowids_attachments_and_ocr_through_a_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    // A gap makes any accidental renumbering of FTS rows visible.
    let obsolete = db.insert(&Draft {
        body: "удалено".into(),
        ..Default::default()
    })?;
    db.change_shelf(&[obsolete], ShelfAction::Trash, 1)?;
    db.change_shelf(&[obsolete], ShelfAction::Purge, 2)?;
    let log = dir.path().join("отчёт.log");
    fs::write(&log, "Содержимое журнала")?;
    let id = db.insert(&Draft {
        body: "SELECT 12;\n".into(),
        tags: vec!["snippets/sql".into(), "Проверки/Сайт".into()],
        files: vec![Incoming::File(log), Incoming::Png(vec![0, 1])],
        ..Default::default()
    })?;
    let image = db.next_image()?.unwrap();
    db.save_ocr(&image, Ok("Распознанный текст".into()))?;
    db.set_note_pin(id, Some("snippets/sql"), true)?;
    let original = db.search("", false, 1)?.remove(0);
    db.db.execute_batch(
        "CREATE VIRTUAL TABLE v23 USING fts5(
            body, tags, file_text, tag_keys UNINDEXED, tokenize='unicode61'
         );
         INSERT INTO v23(rowid,body,tags,file_text,tag_keys)
            SELECT rowid,body,tags,file_text,tag_keys FROM content;
         DROP TABLE content;
         ALTER TABLE v23 RENAME TO content;
         CREATE VIEW blocked AS SELECT rowid,body FROM content;",
    )?;
    drop(db);

    // The dependent view blocks ALTER during the final swap, after DROP.
    // The original FTS table and its index must both be back after rollback.
    assert!(Store::open(dir.path()).is_err());
    let conn = Connection::open(dir.path().join("stash.sqlite3"))?;
    let old_id: i64 = conn.query_row(
        "SELECT rowid FROM content WHERE content MATCH 'распознанный'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(old_id, id);
    assert!(!conn
        .prepare("SELECT 1 FROM pragma_table_info('content') WHERE name='snippet_title'")?
        .exists([])?);
    conn.execute("DROP VIEW blocked", [])?;
    drop(conn);

    // The upgrade copies the existing index, even if a log is temporarily offline.
    let offline = dir.path().join("offline.log");
    fs::rename(&original.files[0].path, &offline)?;
    let mut db = Store::open(dir.path())?;
    fs::rename(&offline, &original.files[0].path)?;
    let query = "распозн журнал отчёт #проверки #snippets/sql";
    let note = db.search_filtered(query, Filter::All, 1, true)?.remove(0);
    assert_eq!(note.id, id);
    assert!(note.snippet_title.is_empty());
    assert_eq!(note.manual_tags(), original.manual_tags());
    assert_eq!(note.body, original.body);
    assert_eq!(note.files[0].path, original.files[0].path);
    assert_eq!(db.ocr_results(id)?[&1].as_deref(), Ok("Распознанный текст"));
    assert!(db.search("#snippets/sql", false, 1)?[0].pinned);
    db.update(
        id,
        &Draft {
            snippet_title: "Ежедневный запрос".into(),
            body: note.body.clone(),
            tags: note.manual_tags().to_vec(),
            files: note
                .files
                .iter()
                .map(|f| Incoming::File(f.path.clone()))
                .collect(),
            ..Default::default()
        },
    )?;
    drop(db);
    let db = Store::open(dir.path())?;
    assert_eq!(
        db.search_filtered(&format!("{query} ежеднев"), Filter::All, 1, true)?[0].id,
        id
    );
    Ok(())
}
