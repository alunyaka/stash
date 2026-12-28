//! SQLite's backup API captures a complete logical snapshot, including WAL
//! pages. Live attachments are immutable per slot and copied byte-for-byte.
//! A small manifest is written last. Incomplete folders are never scheduled
//! for rotation and are never presented as restorable snapshots.
use super::*;
use chrono::Utc;
use rusqlite::DatabaseName;

const MANIFEST: &str = "stash-backup.txt";
const VERSION: &str = "STASH-BACKUP-1";
const AUTO: &str = "Stash-auto-";
const MANUAL: &str = "Stash-manual-";

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub path: PathBuf,
    pub created: i64,
    pub automatic: bool,
    checksum: u32,
}

impl Snapshot {
    fn encode(&self) -> String {
        let kind = if self.automatic { "auto" } else { "manual" };
        format!("{VERSION} {kind} {} {:08x}\n", self.created, self.checksum)
    }

    fn load(path: &Path) -> Result<Self> {
        let manifest = path.join(MANIFEST);
        ensure!(
            real_dir(path)? && regular_file(&manifest)?,
            "Некорректная папка копии."
        );
        let mut text = String::new();
        File::open(manifest)?.take(257).read_to_string(&mut text)?;
        let mut parts = text.split_whitespace();
        ensure!(
            text.len() <= 256 && parts.next() == Some(VERSION),
            "Неизвестный формат копии."
        );
        let automatic = match parts.next() {
            Some("auto") => true,
            Some("manual") => false,
            _ => anyhow::bail!("Неизвестный тип копии."),
        };
        let created = parts.next().context("Нет даты создания копии.")?.parse()?;
        let checksum = u32::from_str_radix(parts.next().context("Нет контрольной суммы.")?, 16)?;
        ensure!(
            parts.next().is_none() && created > 0,
            "Некорректные данные копии."
        );
        Ok(Self {
            path: path.into(),
            created,
            automatic,
            checksum,
        })
    }
}

/// CRC32 detects accidental damage, including a same-size edit. Paths and
/// lengths delimit the records. Never take a path from the manifest.
fn checksum(store: &Store) -> Result<u32> {
    let mut crc = crc32fast::Hasher::new();
    let mut buffer = vec![0u8; 128 * 1024];
    let mut add = |path: &Path| -> Result<()> {
        let mut file = File::open(path)?;
        let relative = path
            .strip_prefix(store.root())?
            .to_string_lossy()
            .replace('\\', "/");
        crc.update(relative.as_bytes());
        crc.update(&[0]);
        crc.update(&file.metadata()?.len().to_le_bytes());
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            crc.update(&buffer[..count]);
        }
        Ok(())
    };
    add(&store.root().join("stash.sqlite3"))?;
    visit_files(store, |path, _, _| add(path))?;
    Ok(crc.finalize())
}

fn checked(path: &Path) -> Result<Store> {
    let meta = Snapshot::load(path).context("Не удалось прочитать описание резервной копии")?;
    for name in [
        "stash.sqlite3-wal",
        "stash.sqlite3-shm",
        "stash.sqlite3-journal",
    ] {
        ensure!(
            matches!(fs::symlink_metadata(path.join(name)), Err(e) if e.kind() == io::ErrorKind::NotFound),
            "Обнаружен внешний журнал базы. Выберите неизменённую резервную копию."
        );
    }
    let store = reader(path)?;
    check_database(&store.db)?;
    ensure!(
        checksum(&store)? == meta.checksum,
        "Контрольная сумма базы или вложений не совпадает."
    );
    Ok(store)
}

pub fn verify(path: &Path) -> Result<()> {
    checked(path).map(drop)
}

pub fn list(parent: &Path) -> Result<Vec<Snapshot>> {
    if !parent.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(real_dir(parent)?, "Папка резервных копий является ссылкой.");
    let mut list = Vec::new();
    for item in fs::read_dir(parent)? {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let name = item.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with(AUTO) || name.starts_with(MANUAL)) {
            continue;
        }
        if let Ok(snapshot) = Snapshot::load(&item.path()) {
            if snapshot.automatic == name.starts_with(AUTO) {
                list.push(snapshot);
            }
        }
    }
    list.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.path.cmp(&a.path)));
    Ok(list)
}

pub fn create(root: &Path, parent: &Path, automatic: bool) -> Result<Snapshot> {
    let original = reader(root)?;
    fs::create_dir_all(parent)?;
    ensure!(
        real_dir(parent)?
            && !parent
                .canonicalize()?
                .starts_with(original.attachments.canonicalize()?),
        "Выберите папку вне вложений Stash."
    );
    let now = Utc::now();
    let kind = if automatic { AUTO } else { MANUAL };
    let folder = tempfile::Builder::new()
        .prefix(&format!("{kind}{}-", now.format("%Y%m%d-%H%M%S")))
        .tempdir_in(parent)?;
    let path = folder.path();
    fs::create_dir(path.join("attachments"))?;
    let database = path.join("stash.sqlite3");
    original
        .db
        .backup(DatabaseName::Main, &database, None)
        .context("Не удалось создать снимок базы данных")?;
    // A copy of a WAL database inherits its journal mode. Normalize only the
    // private copy before checksumming so later reads require no sidecars.
    let standalone = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let mode: String = standalone.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    ensure!(mode == "delete", "Не удалось создать автономный файл базы.");
    drop(standalone);
    File::options().write(true).open(database)?.sync_all()?;
    let copy = reader(path)?;
    check_database(&copy.db)?;
    copy.copy_snapshot_files(root)?;
    let snapshot = Snapshot {
        path: path.into(),
        created: now.timestamp(),
        automatic,
        checksum: checksum(&copy)?,
    };
    drop(copy);
    let mut marker = File::create_new(path.join(MANIFEST))?;
    marker.write_all(snapshot.encode().as_bytes())?;
    marker.sync_all()?;
    let _ = folder.keep();
    Ok(snapshot)
}

/// Populate and check a *new* directory before swapping the profile pointer.
/// The current library and the selected backup are never opened for writing.
/// The caller stops all writes, then exits on success to drop all old caches.
pub fn restore(
    location: &crate::location::Location,
    current: &Path,
    backup: &Path,
    parent: &Path,
) -> Result<PathBuf> {
    ensure!(
        location.resolve()? == current,
        "Хранилище уже изменилось. Перезапустите Stash."
    );
    ensure!(
        parent.is_absolute() && real_dir(parent)?,
        "Выберите доступную папку для восстановления."
    );
    let destination = parent.canonicalize()?;
    ensure!(
        !destination.starts_with(current.canonicalize()?)
            && !destination.starts_with(backup.canonicalize()?),
        "Выберите папку вне действующего хранилища и резервной копии."
    );
    let snapshot = Snapshot::load(backup)?;
    let source = checked(backup)?;
    let folder = tempfile::Builder::new()
        .prefix(&format!(
            "Stash-restored-{}-",
            Utc::now().format("%Y%m%d-%H%M%S")
        ))
        .tempdir_in(parent)?;
    let path = folder.path();
    fs::create_dir(path.join("attachments"))?;
    let mut from = File::open(source.root().join("stash.sqlite3"))?;
    let mut to = File::create_new(path.join("stash.sqlite3"))?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    drop(to);
    let restored = reader(path)?;
    check_database(&restored.db)?;
    restored.copy_snapshot_files(source.root())?;
    ensure!(
        checksum(&restored)? == snapshot.checksum,
        "Восстановленные данные не совпадают с копией."
    );
    drop(restored);
    // Migrations, if needed, are applied only to the new library.
    let reopened = Store::open_existing(path)?;
    reopened.catalog()?;
    reopened.search("", false, 1)?;
    drop(reopened);
    inspect(path)?;
    ensure!(
        location.resolve()? == current,
        "Путь хранилища изменился во время восстановления."
    );
    location.save(path)?;
    Ok(folder.keep())
}

/// Only retire completed, automatic copies. A folder with an extra file or
/// a changed checksum is left alone. There is deliberately no recursive delete.
fn retire(snapshot: &Snapshot, active: &Path) -> Result<()> {
    let path = &snapshot.path;
    let current = Snapshot::load(path)?;
    ensure!(
        current.automatic
            && current.checksum == snapshot.checksum
            && current.created == snapshot.created
            && !active.canonicalize()?.starts_with(path.canonicalize()?),
        "Папка автокопии изменилась."
    );
    let copy = checked(path)?;
    let mut files = vec![path.join("stash.sqlite3"), path.join(MANIFEST)];
    let mut dirs = HashSet::from([path.to_owned(), copy.attachments.clone()]);
    visit_files(&copy, |file, _, _| {
        dirs.insert(file.parent().unwrap().to_owned());
        files.push(file.to_owned());
        Ok(())
    })?;
    drop(copy);
    let known: HashSet<_> = files.iter().chain(&dirs).collect();
    for dir in &dirs {
        ensure!(real_dir(dir)?, "Папка автокопии содержит ссылку.");
        for entry in fs::read_dir(dir)? {
            ensure!(
                known.contains(&entry?.path()),
                "В папке автокопии есть посторонние файлы."
            );
        }
    }
    drop(known);
    let mut dirs: Vec<_> = dirs.into_iter().collect();
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    for file in files {
        fs::remove_file(file)?;
    }
    for dir in dirs {
        fs::remove_dir(dir)?;
    }
    Ok(())
}

pub fn automatic(root: &Path, parent: &Path, keep: usize) -> Result<(Snapshot, Option<String>)> {
    ensure!(
        (1..=crate::location::BackupPolicy::MAX_KEEP).contains(&keep),
        "Неверное число автокопий."
    );
    let newest = create(root, parent, true)?;
    let older = list(parent)?;
    let mut expired = older
        .iter()
        .filter(|s| s.automatic && s.path != newest.path)
        .skip(keep - 1)
        .peekable();
    if expired.peek().is_some() {
        // Never rotate on a failed or incomplete backup.
        verify(&newest.path)?;
    }
    let mut warning = None;
    for snapshot in expired {
        if let Err(err) = retire(snapshot, root) {
            warning.get_or_insert_with(|| {
                format!(
                    "Копия создана. Не удалось удалить старую автокопию {}. {err:#}",
                    snapshot.path.display()
                )
            });
        }
    }
    Ok((newest, warning))
}
