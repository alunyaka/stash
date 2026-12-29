use super::*;
use crate::location::Location;
use std::sync::{atomic::AtomicBool, Arc};

fn source() -> CaptureSource {
    CaptureSource {
        app: "PrivateEditor".into(),
        title: "Заголовок #скрытый [[Секрет]]".into(),
        url: "https://example.test/hiddenpage".into(),
    }
}

fn note(files: Vec<Incoming>) -> Draft {
    Draft {
        body: "Содержимое".into(),
        files,
        ..Default::default()
    }
}

fn file(base: &Path, dir: &str) -> Result<PathBuf> {
    let folder = base.join(dir);
    fs::create_dir_all(&folder)?;
    let path = folder.join("log.txt");
    fs::write(&path, "same text")?;
    Ok(path)
}

fn stage(db: &Store, to: SaveTo, files: Vec<Incoming>) -> Result<ReadyImport> {
    db.plan_import(to, Arc::new(note(files)))?
        .record_paths(true)
        .stage(&AtomicBool::new(false))
}

fn entry(db: &Store) -> Result<Entry> {
    Ok(db.search("", false, 1)?.remove(0))
}

#[test]
fn upgrade_and_unchecked_imports_never_backfill_paths() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let input = file(dir.path(), "Старое")?;
    let id = db.insert(&note(vec![Incoming::File(input.clone())]))?;
    db.db
        .execute_batch("DROP TABLE capture_sources; DROP TABLE file_sources;")?;
    drop(db);
    let mut db = Store::open(dir.path())?;
    assert!(db.sources(id)?.is_empty());
    let original = entry(&db)?;
    let draft = Arc::new(note(vec![
        Incoming::File(original.files[0].path.clone()),
        Incoming::File(input),
    ]));
    db.plan_import(SaveTo::Edit(id), draft)?
        .stage(&AtomicBool::new(false))?
        .commit(&mut db, Some(&original))?;
    assert!(db.sources(id)?.is_empty());
    let current = entry(&db)?;
    stage(
        &db,
        SaveTo::Edit(id),
        vec![Incoming::File(current.files[1].path.clone())],
    )?
    .commit(&mut db, Some(&current))?;
    assert_eq!(entry(&db)?.files.len(), 1);
    assert!(db.sources(id)?.is_empty());
    let empty = db.insert_captured(&note(vec![]), &CaptureSource::default())?;
    assert!(db.sources(empty)?.is_empty());
    assert!(!db.db.prepare("SELECT 1 FROM capture_sources")?.exists([])?);
    Ok(())
}

#[test]
fn capture_and_paths_survive_move_but_stay_out_of_search_body_links_and_export() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(&dir.path().join("profile"))?;
    let path = file(dir.path(), "hiddenfolder")?;
    let mut db = Store::open_profile(&profile)?;
    let id = db.insert_captured(&note(vec![]), &source())?;
    stage(&db, SaveTo::Append(id), vec![Incoming::File(path.clone())])?.commit(&mut db, None)?;
    let expected = EntrySources {
        capture: source(),
        files: vec![(0, path.display().to_string())],
    };
    assert_eq!(db.sources(id)?, expected);
    let row = entry(&db)?;
    assert_eq!(row.body, "Содержимое\nСодержимое");
    assert!(row.tags.is_empty());
    for term in [
        "PrivateEditor",
        "скрытый",
        "Секрет",
        "hiddenpage",
        "hiddenfolder",
    ] {
        assert!(db.search(term, false, 1)?.is_empty());
    }
    let links = db.links()?;
    assert!(!links.unresolved(links::Target::Note(id)));
    let out = tempfile::tempdir()?;
    let md = export::run(
        db.root(),
        out.path(),
        &links,
        false,
        &export::Progress::default(),
    )?;
    let page = fs::read_to_string(fs::read_dir(md.join("notes"))?.next().unwrap()?.path())?;
    for text in [fs::read_to_string(md.join("index.md"))?, page] {
        assert!(
            !text.contains("PrivateEditor")
                && !text.contains("Заголовок")
                && !text.contains("hiddenpage")
                && !text.contains("hiddenfolder")
        );
    }
    let target = dir.path().join("storage");
    fs::create_dir(&target)?;
    db.move_to(&profile, &target)?;
    drop(db);
    let mut db = Store::open_profile(&profile)?;
    assert_eq!(db.sources(id)?, expected);
    db.change_shelf(&[id], ShelfAction::Archive, 1)?;
    db.change_shelf(&[id], ShelfAction::Trash, 2)?;
    assert_eq!(db.sources(id)?, expected);
    db.change_shelf(&[id], ShelfAction::Purge, 3)?;
    assert!(db.sources(id)?.is_empty());
    Ok(())
}

#[test]
fn paths_track_only_their_own_slots_through_rename_append_reorder_and_replacement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let a = file(dir.path(), "А")?;
    let b = file(dir.path(), "Б")?;
    let c = file(dir.path(), "В")?;
    let id = stage(
        &db,
        SaveTo::New,
        vec![Incoming::File(a.clone()), Incoming::Png(vec![7])],
    )?
    .commit(&mut db, None)?;
    let path = entry(&db)?.files[0].path.clone();
    db.rename_file(id, 0, &path, "renamed.txt")?;
    stage(&db, SaveTo::Append(id), vec![Incoming::File(b.clone())])?.commit(&mut db, None)?;
    assert_eq!(
        db.sources(id)?.files,
        [(0, a.display().to_string()), (2, b.display().to_string())]
    );
    let old = entry(&db)?;
    let edits = vec![
        Incoming::File(old.files[2].path.clone()),
        Incoming::File(c.clone()),
        Incoming::File(old.files[0].path.clone()),
    ];
    stage(&db, SaveTo::Edit(id), edits)?.commit(&mut db, Some(&old))?;
    assert_eq!(entry(&db)?.files[2].name, "renamed.txt");
    assert_eq!(
        db.sources(id)?.files,
        [
            (0, b.display().to_string()),
            (1, c.display().to_string()),
            (2, a.display().to_string())
        ]
    );
    db.forget_file_source(id, 1)?;
    assert!(db.file_source(id, 1)?.is_none());
    let retained = entry(&db)?.files[2].path.clone();
    db.update(id, &note(vec![Incoming::File(retained), Incoming::File(b)]))?;
    assert_eq!(db.sources(id)?.files, [(0, a.display().to_string())]);
    assert_eq!(db.file_source(id, 0)?, Some(a.display().to_string()));
    Ok(())
}

#[test]
fn merges_internal_attachments_and_clipboard_exports_have_no_new_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let a = file(dir.path(), "source")?;
    let id = stage(&db, SaveTo::New, vec![Incoming::File(a.clone())])?.commit(&mut db, None)?;
    let internal = entry(&db)?.files[0].path.clone();
    let tmp = tempfile::Builder::new().prefix("Stash-").tempdir()?;
    let exported = file(tmp.path(), "0")?;
    let copy = stage(
        &db,
        SaveTo::New,
        vec![Incoming::File(internal), Incoming::File(exported)],
    )?
    .commit(&mut db, None)?;
    assert!(db.sources(copy)?.is_empty());
    let text = db.insert_captured(&note(vec![]), &source())?;
    let merged = db
        .plan_merge(&[id, text], "Итог", vec![])?
        .record_paths(true)
        .stage(&AtomicBool::new(false))?
        .commit(&mut db, None)?;
    assert!(db.sources(merged)?.is_empty());
    assert_eq!(db.sources(text)?.capture, source());
    assert_eq!(db.file_source(id, 0)?, Some(a.display().to_string()));
    db.forget_sources(text)?;
    assert!(db.sources(text)?.is_empty());
    assert!(db.file_source(id, 0)?.is_some());
    db.forget_all_sources()?;
    assert!(db.sources(id)?.is_empty());
    Ok(())
}

#[test]
fn a_staged_edit_cannot_resurrect_forgotten_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert_captured(&note(vec![]), &source())?;
    let a = file(dir.path(), "one")?;
    let b = file(dir.path(), "two")?;
    stage(
        &db,
        SaveTo::Append(id),
        vec![Incoming::File(a), Incoming::File(b)],
    )?
    .commit(&mut db, None)?;
    let old = entry(&db)?;
    let kept = Incoming::File(old.files[1].path.clone());
    let staged = stage(&db, SaveTo::Edit(id), vec![kept])?;
    db.forget_all_sources()?;
    staged.commit(&mut db, Some(&old))?;
    assert!(db.sources(id)?.is_empty());
    assert_eq!(fs::read_to_string(&entry(&db)?.files[0].path)?, "same text");
    Ok(())
}

#[test]
fn metadata_failure_rolls_back_text_files_and_indexes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    db.db.execute_batch(
        "CREATE TRIGGER fail_origin BEFORE INSERT ON capture_sources BEGIN
           SELECT RAISE(FAIL,'origin'); END;
         CREATE TRIGGER fail_path BEFORE INSERT ON file_sources BEGIN
           SELECT RAISE(FAIL,'path'); END;",
    )?;
    assert!(db.insert_captured(&note(vec![]), &source()).is_err());
    let input = file(dir.path(), "new")?;
    let staged = stage(&db, SaveTo::New, vec![Incoming::File(input.clone())])?;
    assert!(staged.commit(&mut db, None).is_err());
    assert!(db.search("", false, 5)?.is_empty());
    assert_eq!(fs::read_dir(&db.attachments)?.count(), 0);
    assert_eq!(db.catalog()?.count, 0);
    let id = db.insert(&note(vec![Incoming::Png(vec![42])]))?;
    let old = entry(&db)?;
    let staged = stage(&db, SaveTo::Append(id), vec![Incoming::File(input)])?;
    assert!(staged.commit(&mut db, None).is_err());
    let after = entry(&db)?;
    assert_eq!(after.files, old.files);
    assert_eq!(after.body, old.body);
    assert_eq!(
        fs::read_dir(old.files[0].path.parent().unwrap())?.count(),
        1
    );
    Ok(())
}

#[test]
fn full_backup_keeps_sources_even_when_later_cleared_in_live_storage() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(&dir.path().join("profile"))?;
    let mut db = Store::open_profile(&profile)?;
    let id = db.insert_captured(&note(vec![]), &source())?;
    let path = file(dir.path(), "images")?;
    stage(&db, SaveTo::Append(id), vec![Incoming::File(path)])?.commit(&mut db, None)?;
    let prior = db.sources(id)?;
    let backup = backup::create(db.root(), &dir.path().join("copies"), false)?;
    db.forget_sources(id)?;
    assert!(db.sources(id)?.is_empty());
    assert_eq!(entry(&db)?.files.len(), 1);
    backup::restore(&profile, db.root(), &backup.path, dir.path())?;
    assert_eq!(Store::open_profile(&profile)?.sources(id)?, prior);
    Ok(())
}
