//! The profile pointer is the commit point. On either side of it at least
//! one complete, usable store exists. Only files owned by Stash are removed.
use super::*;
use crate::location::Location;
use rusqlite::{DatabaseName, OpenFlags, TransactionBehavior};

impl Store {
    /// A successful move may leave old copies behind (e.g. a file open in a viewer).
    /// Never report that as a failed move once storage.txt points to the new library.
    pub fn move_to(&mut self, location: &Location, target: &Path) -> Result<Option<String>> {
        let source = self.root().to_owned();
        validate_folders(&source, target)?;
        ensure!(
            location.resolve()? == source,
            "Путь к хранилищу изменился. Перезапустите Stash."
        );
        let old_db = source.join("stash.sqlite3");
        let new_db = target.join("stash.sqlite3");
        // Block other SQLite writers for the duration of the snapshot and file copy.
        // The backup API requires a separate reader while this lock is held.
        let mut guard = Connection::open_with_flags(&old_db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let lock = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("Не удалось заблокировать базу на время переноса")?;
        let mut created = Copies::new(target);
        created.directory(target.join("attachments"))?;
        drop(created.file(new_db.clone())?);
        self.db
            .backup(DatabaseName::Main, &new_db, None)
            .context("Не удалось скопировать базу Stash")?;
        let next = Self::open_existing(target)?;
        let check: String = next
            .db
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        ensure!(check == "ok", "Копия базы не прошла проверку. {check}");
        next.catalog()?;
        next.search("", false, 1)?;
        next.copy_attachments(&source, &mut created)?;
        location.save(target)?;

        // Commit succeeded. From here on, do not roll back or write to the old DB.
        let paths = std::mem::take(&mut created.paths);
        drop(lock);
        drop(guard);
        *self = next;
        let cleanup = remove_originals(&source, paths);
        Ok(cleanup.err().map(|err| {
            format!(
                "Данные перенесены. В прежней папке {} остались файлы. {err:#}",
                source.display()
            )
        }))
    }

    /// The caller owns a fresh staging directory and an immutable SQLite snapshot.
    /// Use its file inventory, even if the live library changes during the copy.
    pub(super) fn copy_snapshot_files(&self, source: &Path) -> Result<()> {
        let mut created = Copies::new(self.root());
        self.copy_attachments(source, &mut created)?;
        created.paths.clear();
        Ok(())
    }

    fn copy_attachments(&self, source: &Path, created: &mut Copies) -> Result<()> {
        let mut rows = self.db.prepare(
            "SELECT e.folder, f.position, f.name, f.size FROM files f
             LEFT JOIN entries e ON e.id=f.entry_id ORDER BY f.entry_id, f.position",
        )?;
        let mut files = rows.query([])?;
        let mut current = None;
        while let Some(row) = files.next()? {
            let folder: String = row.get(0)?;
            let dir = self.folder_path(&folder)?;
            if current.as_ref() != Some(&folder) {
                let original = source.join("attachments").join(&folder);
                ensure!(
                    real_dir(&original)?,
                    "Некорректная папка {}",
                    original.display()
                );
                created.directory(dir.clone())?;
                current = Some(folder);
            }
            let name: String = row.get(2)?;
            let path = copy_path(&dir, row.get(1)?, &name);
            let from = source.join(path.strip_prefix(&created.root)?);
            let size: u64 = row.get(3)?;
            copy_verified(&from, &path, size, created)
                .with_context(|| format!("Не удалось перенести вложение «{name}»"))?;
        }
        Ok(())
    }
}

fn validate_folders(source: &Path, target: &Path) -> Result<()> {
    ensure!(
        target.is_absolute() && target.is_dir(),
        "Выберите доступную папку."
    );
    let old = source.canonicalize()?;
    let new = target.canonicalize()?;
    ensure!(old != new, "Это текущая папка хранилища.");
    ensure!(
        !new.starts_with(&old) && !old.starts_with(&new),
        "Выберите папку вне текущего хранилища. Папки не должны быть вложены друг в друга."
    );
    ensure!(
        real_dir(&source.join("attachments"))? && regular_file(&source.join("stash.sqlite3"))?,
        "Нельзя перенести хранилище со ссылками на другие папки или файлы."
    );
    for name in [
        "attachments",
        "stash.sqlite3",
        "stash.sqlite3-journal",
        "stash.sqlite3-shm",
        "stash.sqlite3-wal",
    ] {
        match fs::symlink_metadata(target.join(name)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
            Ok(_) => anyhow::bail!("В выбранной папке уже есть «{name}». Выберите другую папку."),
        }
    }
    Ok(())
}

pub(super) fn real_dir(path: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    Ok(meta.is_dir() && !is_link(&meta))
}

pub(super) fn regular_file(path: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    Ok(meta.is_file() && !is_link(&meta))
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points include directory junctions as well as symlinks.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn copy_verified(from: &Path, to: &Path, size: u64, created: &mut Copies) -> Result<()> {
    ensure!(
        regular_file(from)?,
        "Вложение недоступно или является ссылкой."
    );
    let mut src = File::open(from)?;
    let mut dst = created.file(to.to_owned())?;
    ensure!(
        io::copy(&mut src, &mut dst)? == size,
        "Размер вложения изменился."
    );
    dst.sync_all()?;
    drop(dst);
    // Compare in chunks, so even multi-gigabyte logs need only bounded memory.
    use std::io::Seek;
    src.rewind()?;
    let mut check = File::open(to)?;
    let mut a = [0_u8; 32768];
    let mut b = [0_u8; 32768];
    loop {
        let len = src.read(&mut a)?;
        if len == 0 {
            break;
        }
        check.read_exact(&mut b[..len])?;
        ensure!(a[..len] == b[..len], "Копия вложения не прошла проверку.");
    }
    ensure!(
        check.read(&mut b)? == 0,
        "Копия вложения не прошла проверку."
    );
    Ok(())
}

// The user may have other files in either directory. Never recursively delete
// a directory or unlink a path that we did not create successfully.
struct Copies {
    root: PathBuf,
    paths: Vec<PathBuf>,
}

impl Copies {
    fn new(target: &Path) -> Self {
        Self {
            root: target.into(),
            paths: Vec::new(),
        }
    }

    fn directory(&mut self, path: PathBuf) -> Result<()> {
        fs::create_dir(&path).with_context(|| format!("Не удалось создать {}", path.display()))?;
        self.paths.push(path.strip_prefix(&self.root)?.to_owned());
        Ok(())
    }

    fn file(&mut self, path: PathBuf) -> Result<File> {
        let file = File::create_new(&path)
            .with_context(|| format!("Не удалось создать {}", path.display()))?;
        self.paths.push(path.strip_prefix(&self.root)?.to_owned());
        Ok(file)
    }
}

impl Drop for Copies {
    fn drop(&mut self) {
        for path in self.paths.iter().rev() {
            let _ = remove(&self.root.join(path));
        }
    }
}

fn remove(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn remove_originals(source: &Path, paths: Vec<PathBuf>) -> Result<()> {
    // If SQLite is still open elsewhere, leave the complete old copy alone.
    fs::remove_file(source.join("stash.sqlite3"))?;
    let mut result = Ok(());
    for path in paths.iter().rev() {
        if path != Path::new("stash.sqlite3") {
            let file = source.join(path);
            if let Err(err) = remove(&file) {
                if result.is_ok() {
                    result =
                        Err(err).with_context(|| format!("Не удалось удалить {}", file.display()));
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path) -> Result<(Location, Store)> {
        let profile = Location::new(&dir.join("Stash"))?;
        let mut db = Store::open_profile(&profile)?;
        let log = dir.join("Сервер.log");
        fs::write(&log, "connection timeout")?;
        db.insert(&Draft {
            inline: Vec::new(),
            snippet_title: String::new(),
            body: "# Заметка #Проект/Тест".into(),
            tags: vec!["Код".into()],
            starred: true,
            files: vec![Incoming::File(log), Incoming::Png(vec![42; 95_000])],
        })?;
        db.insert(&Draft {
            body: "Только текст".into(),
            ..Draft::default()
        })?;
        Ok((profile, db))
    }

    #[test]
    fn move_verify_restart_write_and_move_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let old = db.root().to_owned();
        let to = tmp.path().join("Мой архив");
        fs::create_dir(&to)?;
        fs::write(old.join("original.txt"), "source")?;
        fs::write(to.join("unrelated.txt"), "other")?;
        let before = db.search("connection #код", true, 10)?.remove(0);
        assert_eq!(db.move_to(&profile, &to)?, None);
        assert!(!old.join("stash.sqlite3").exists());
        assert!(!old.join("attachments").exists());
        assert_eq!(fs::read_to_string(old.join("original.txt"))?, "source");
        assert_eq!(fs::read_to_string(to.join("unrelated.txt"))?, "other");
        assert_eq!(profile.resolve()?, to);
        assert_eq!(db.root(), to);
        let after = db
            .search("connection #код #проект/тест", true, 10)?
            .remove(0);
        assert_eq!(after.manual_tags(), ["Код"]);
        assert_eq!(
            (after.id, after.created_at, after.body, after.tags),
            (before.id, before.created_at, before.body, before.tags)
        );
        assert!(after.files.iter().all(|f| f.path.starts_with(&to)));
        assert_eq!(
            fs::read_to_string(&after.files[0].path)?,
            "connection timeout"
        );
        assert_eq!(fs::read(&after.files[1].path)?, vec![42; 95_000]);
        db.insert(&Draft {
            body: "После переноса".into(),
            ..Default::default()
        })?;
        drop(db);
        let mut db = Store::open_profile(&Location::new(&old)?)?;
        assert_eq!(db.catalog()?.count, 3);
        assert_eq!(db.move_to(&profile, &old)?, None);
        assert_eq!(profile.resolve()?, old);
        assert_eq!(fs::read_to_string(to.join("unrelated.txt"))?, "other");
        assert!(!to.join("attachments").exists());
        assert_eq!(db.search("после", false, 10)?.len(), 1);
        assert!(db.search("Сервер", true, 10)?[0].files[0].path.is_file());
        Ok(())
    }

    #[test]
    fn unavailable_selected_database_never_creates_a_blank_library() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let dest = tmp.path().join("Архив");
        fs::create_dir(&dest)?;
        db.move_to(&profile, &dest)?;
        drop(db);
        let path = dest.join("stash.sqlite3");
        fs::rename(&path, dest.join("original"))?;
        assert!(Store::open_profile(&profile).is_err());
        assert!(!path.exists());
        let unrelated = Connection::open(&path)?;
        unrelated.execute_batch("CREATE TABLE other (body TEXT)")?;
        drop(unrelated);
        let before = fs::read(&path)?;
        assert!(Store::open_profile(&profile).is_err());
        assert!(!profile.default_dir().join("stash.sqlite3").exists());
        assert_eq!(fs::read(&path)?, before);
        Ok(())
    }

    #[test]
    fn rejects_collisions_and_nested_paths_without_touching_them() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let old = db.root().to_owned();
        let other = tmp.path().join("other");
        fs::create_dir(&other)?;
        for dest in [&old, &old.join("attachments"), tmp.path()] {
            assert!(db.move_to(&profile, dest).is_err());
        }
        for name in [
            "stash.sqlite3",
            "attachments",
            "stash.sqlite3-wal",
            "stash.sqlite3-journal",
        ] {
            let file = other.join(name);
            fs::write(&file, "precious")?;
            assert!(db.move_to(&profile, &other).is_err());
            assert_eq!(fs::read_to_string(&file)?, "precious");
            fs::remove_file(file)?;
        }
        assert_eq!(db.catalog()?.count, 2);
        assert_eq!(profile.resolve()?, old);
        Ok(())
    }

    #[test]
    fn missing_or_truncated_attachment_rolls_back_partial_copy() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let old = db.root().to_owned();
        let other = tmp.path().join("other");
        fs::create_dir(&other)?;
        let file = db.search("timeout", false, 1)?[0].files[1].path.clone();
        fs::remove_file(&file)?;
        for _ in 0..2 {
            assert!(db.move_to(&profile, &other).is_err());
            assert_eq!(other.read_dir()?.count(), 0);
            assert_eq!(profile.resolve()?, old);
            assert!(old.join("stash.sqlite3").is_file());
            assert!(db.search("timeout", false, 1)?[0].files[0].path.is_file());
            fs::write(&file, b"truncated")?;
        }
        db.insert(&Draft {
            body: "still writable".into(),
            ..Default::default()
        })?;
        fs::write(file, vec![42; 95_000])?;
        assert_eq!(db.move_to(&profile, &other)?, None);
        assert_eq!(db.catalog()?.count, 3);
        Ok(())
    }

    #[test]
    fn unrelated_files_under_attachments_are_never_deleted() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let other = tmp.path().join("other");
        fs::create_dir(&other)?;
        let extra = db.root().join("attachments").join("other.txt");
        fs::write(&extra, "unrelated")?;
        assert!(db.move_to(&profile, &other)?.is_some());
        assert_eq!(fs::read_to_string(extra)?, "unrelated");
        assert_eq!(db.root(), other);
        assert_eq!(profile.resolve()?, other);
        assert!(!other.join("attachments").join("other.txt").exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn locked_pointer_stops_a_second_move_and_rolls_back() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let first = tmp.path().join("first");
        fs::create_dir(&first)?;
        db.move_to(&profile, &first)?;
        // Share for reading and writing, but not for atomic replacement.
        let _locked = File::options()
            .read(true)
            .share_mode(3)
            .open(profile.default_dir().join("storage.txt"))?;
        let second = tmp.path().join("second");
        fs::create_dir(&second)?;
        assert!(db.move_to(&profile, &second).is_err());
        assert_eq!(second.read_dir()?.count(), 0);
        assert_eq!(profile.resolve()?, first);
        assert_eq!(db.root(), first);
        assert!(db.search("timeout", true, 1)?[0].files[1].path.is_file());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn failed_settings_commit_keeps_original_store_and_removes_copy() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (profile, mut db) = fixture(tmp.path())?;
        let invalid_path = tmp.path().join("invalid\npath");
        fs::create_dir(&invalid_path)?;
        assert!(db.move_to(&profile, &invalid_path).is_err());
        assert_eq!(invalid_path.read_dir()?.count(), 0);
        assert_eq!(profile.resolve()?, db.root());
        assert_eq!(db.catalog()?.count, 2);
        assert!(db.search("timeout", true, 1)?[0].files[1].path.is_file());
        Ok(())
    }
}
