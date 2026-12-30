use super::*;
use crate::location::Location;

fn fixture(dir: &Path) -> Result<(Location, Store)> {
    let profile = Location::new(&dir.join("Профиль"))?;
    let mut db = Store::open_profile(&profile)?;
    let log = dir.join("Пример.log");
    fs::write(&log, b"example")?;
    db.insert(&Draft {
        body: "# Важная заметка #проект\n\n- [ ] Проверить".into(),
        tags: vec!["Код".into()],
        starred: true,
        files: vec![Incoming::File(log), Incoming::Png(vec![42; 95_000])],
        ..Default::default()
    })?;
    db.insert(&Draft {
        body: "Только текст".into(),
        ..Draft::default()
    })?;
    Ok((profile, db))
}

fn first_file(store: &Store) -> Result<PathBuf> {
    let mut paths = Vec::new();
    visit_files(store, |path, _, _| {
        paths.push(path.to_owned());
        Ok(())
    })?;
    Ok(paths.remove(0))
}

#[test]
fn usage_includes_all_registered_files_but_not_unrelated_user_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, store) = fixture(tmp.path())?;
    fs::write(store.attachments.join("чужой.log"), "unrelated")?;
    let report = inspect(store.root())?;
    assert_eq!(report.entries, 2);
    assert_eq!(report.files, 2);
    assert_eq!(report.total - report.database, 95_007);
    assert_eq!(report.formats.len(), 2);
    assert_eq!(report.formats[0].format, "PNG");
    assert_eq!(report.formats[1].bytes, 7);
    Ok(())
}

#[test]
fn missing_truncated_and_broken_records_are_reported_without_repair() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, store) = fixture(tmp.path())?;
    let path = first_file(&store)?;
    fs::write(&path, "x")?;
    assert!(inspect(store.root())
        .unwrap_err()
        .to_string()
        .contains("Пример.log"));
    assert_eq!(fs::read(&path)?, b"x");
    fs::remove_file(&path)?;
    assert!(inspect(store.root()).is_err());
    assert!(!path.exists());
    fs::write(&path, b"example")?;
    store.db.execute("DELETE FROM content WHERE rowid=1", [])?;
    assert!(inspect(store.root())
        .unwrap_err()
        .to_string()
        .contains("индекса"));
    let empty = tmp.path().join("пусто");
    fs::create_dir(&empty)?;
    assert!(inspect(&empty).is_err());
    assert!(!empty.join("stash.sqlite3").exists());
    Ok(())
}

#[test]
#[cfg(unix)]
fn borrowed_files_and_symlinks_are_never_followed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, store) = fixture(tmp.path())?;
    let path = first_file(&store)?;
    fs::remove_file(&path)?;
    std::os::unix::fs::symlink(tmp.path().join("Пример.log"), path)?;
    assert!(inspect(store.root()).is_err());
    Ok(())
}

#[test]
fn manual_snapshot_roundtrips_and_rejects_same_length_corruption() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, mut store) = fixture(tmp.path())?;
    let parent = store.root().join("backups");
    let copy = create(store.root(), &parent, false)?;
    verify(&copy.path)?;
    store.insert(&Draft {
        body: "Изменения после копии".into(),
        ..Draft::default()
    })?;
    assert_eq!(inspect(&copy.path)?.entries, 2);
    assert_eq!(inspect(store.root())?.entries, 3);
    let saved = list(&parent)?;
    assert_eq!(saved.len(), 1);
    assert!(!saved[0].automatic);
    assert_eq!(saved[0].path, copy.path);
    let file = first_file(&reader(&copy.path)?)?;
    fs::write(file, "changed")?;
    assert!(verify(&copy.path)
        .unwrap_err()
        .to_string()
        .contains("сумма"));
    assert_eq!(fs::read(first_file(&store)?)?, b"example");
    Ok(())
}

#[test]
fn partial_or_missing_copies_are_not_listed_or_accepted() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, store) = fixture(tmp.path())?;
    let parent = tmp.path().join("копии");
    let fake = parent.join("Stash-auto-partial");
    fs::create_dir_all(&fake)?;
    fs::remove_file(first_file(&store)?)?;
    assert!(create(store.root(), &parent, false).is_err());
    assert_eq!(fs::read_dir(&parent)?.count(), 1);
    assert!(list(&parent)?.is_empty());
    assert!(verify(&fake).is_err());
    assert!(verify(store.root()).is_err());
    Ok(())
}

#[test]
fn active_wal_pages_are_included_in_a_self_contained_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut store) = fixture(dir.path())?;
    store.db.pragma_update(None, "journal_mode", "WAL")?;
    store.insert(&Draft {
        body: "Из журнала SQLite".into(),
        ..Draft::default()
    })?;
    let saved = create(store.root(), &dir.path().join("copies"), false)?;
    verify(&saved.path)?;
    assert_eq!(inspect(&saved.path)?.entries, 3);
    Ok(())
}

#[test]
fn restore_switches_only_on_success_and_preserves_backup_and_original_after_move() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (profile, mut db) = fixture(dir.path())?;
    let copies = profile.default_dir().join("backups");
    let snapshot = create(db.root(), &copies, false)?;
    let moved = dir.path().join("перенос");
    fs::create_dir(&moved)?;
    db.move_to(&profile, &moved)?;
    db.insert(&Draft {
        body: "После переноса".into(),
        ..Draft::default()
    })?;
    let new = restore(&profile, &moved, &snapshot.path, dir.path())?;
    assert_eq!(profile.resolve()?, new);
    assert_ne!(new, moved);
    assert_eq!(inspect(&moved)?.entries, 3);
    assert!(first_file(&db)?.is_file());
    assert_eq!(inspect(&new)?.entries, 2);
    verify(&snapshot.path)?;
    let mut active = Store::open_profile(&profile)?;
    assert_eq!(active.root(), new);
    assert_eq!(fs::read(first_file(&active)?)?, b"example");
    active.insert(&Draft {
        body: "Новое".into(),
        ..Draft::default()
    })?;
    assert_eq!(inspect(active.root())?.entries, 3);
    verify(&snapshot.path)?;
    Ok(())
}

#[test]
fn restoring_an_older_backup_promotes_task_labels_only_in_the_new_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (profile, db) = fixture(dir.path())?;
    db.db.execute_batch(
        "DROP TABLE file_tags;
         PRAGMA user_version=1;
         UPDATE entries SET manual_tag_count=1 WHERE id=1;
         UPDATE content SET body='- [ ] Проверить #tasks/дом',tags='tasks'||char(10)||'tasks/дом',
             tag_keys=char(10)||'tasks'||char(10)||'tasks/дом'||char(10)
         WHERE rowid=1;",
    )?;
    let snapshot = create(db.root(), &dir.path().join("copies"), false)?;
    restore(&profile, db.root(), &snapshot.path, dir.path())?;
    let restored = Store::open_profile(&profile)?;
    assert_eq!(restored.tasks()?[0].tags, ["дом"]);
    assert_eq!(restored.editor_entry(1)?.files.len(), 2);
    assert!(!restored.catalog()?.is_parent("tasks"));
    assert_eq!(db.editor_entry(1)?.body, "- [ ] Проверить #tasks/дом");
    verify(&snapshot.path)?;
    Ok(())
}

#[test]
fn restore_rejects_bad_paths_and_a_damaged_snapshot_before_switching_profiles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (profile, store) = fixture(dir.path())?;
    let destination = dir.path().join("выход");
    fs::create_dir(&destination)?;
    let snapshot = create(store.root(), &dir.path().join("copies"), false)?;
    for invalid in [
        store.root(),
        snapshot.path.as_path(),
        store.attachments.as_path(),
    ] {
        assert!(restore(&profile, store.root(), &snapshot.path, invalid).is_err());
    }
    fs::write(first_file(&reader(&snapshot.path)?)?, "changed")?;
    assert!(restore(&profile, store.root(), &snapshot.path, &destination).is_err());
    assert_eq!(profile.resolve()?, store.root());
    assert_eq!(destination.read_dir()?.count(), 0);
    assert_eq!(inspect(store.root())?.files, 2);
    Ok(())
}

#[test]
fn rotation_keeps_the_new_copy_and_never_touches_manual_or_unrelated_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, store) = fixture(dir.path())?;
    let parent = store.root().join("backups");
    let manual = create(store.root(), &parent, false)?;
    let oldest = create(store.root(), &parent, true)?;
    let extra = create(store.root(), &parent, true)?;
    fs::write(extra.path.join("своё.txt"), "keep")?;
    let (newest, warning) = automatic(store.root(), &parent, 1)?;
    assert!(warning.unwrap().contains("посторонние"));
    assert!(!oldest.path.exists());
    verify(&newest.path)?;
    verify(&manual.path)?;
    verify(&extra.path)?;
    assert_eq!(fs::read(extra.path.join("своё.txt"))?, b"keep");
    assert_eq!(list(&parent)?.len(), 3);
    Ok(())
}

#[test]
fn failed_automatic_backup_never_expires_previous_snapshots() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, store) = fixture(dir.path())?;
    let parent = store.root().join("backups");
    let previous = create(store.root(), &parent, true)?;
    fs::remove_file(first_file(&store)?)?;
    assert!(automatic(store.root(), &parent, 1).is_err());
    verify(&previous.path)?;
    assert_eq!(list(&parent)?.len(), 1);
    Ok(())
}
