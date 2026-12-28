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
