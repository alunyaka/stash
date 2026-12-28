//! Storage checks open a separate read-only connection. They never run
//! migrations, create an empty store or try to repair or delete user files.
mod snapshot;
use super::relocation::{real_dir, regular_file};
use super::*;
use rusqlite::OpenFlags;
pub use snapshot::{automatic, create, list, restore, verify, Snapshot};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct Report {
    pub database: u64,
    pub entries: u64,
    pub files: u64,
    pub total: u64,
    pub formats: Vec<Usage>,
}

#[derive(Debug)]
pub struct Usage {
    pub format: String,
    pub count: u64,
    pub bytes: u64,
}

fn reader(root: &Path) -> Result<Store> {
    let path = root.join("stash.sqlite3");
    let attachments = root.join("attachments");
    ensure!(
        real_dir(root)? && real_dir(&attachments)? && regular_file(&path)?,
        "Ожидается папка Stash с обычной базой и папкой вложений без ссылок."
    );
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(Store { db, attachments })
}

fn check_database(db: &Connection) -> Result<()> {
    let result: String = db.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    ensure!(result == "ok", "Ошибка целостности SQLite. {result}");
    ensure!(
        !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "Нарушена связь между таблицами Stash."
    );
    let invalid = db.prepare(
        "SELECT e.id FROM entries e LEFT JOIN content c ON e.id=c.rowid WHERE c.rowid IS NULL
         UNION ALL SELECT c.rowid FROM content c LEFT JOIN entries e ON c.rowid=e.id WHERE e.id IS NULL
         LIMIT 1"
    )?.exists([])?;
    ensure!(
        !invalid,
        "Список записей не совпадает с содержимым текстового индекса."
    );
    Ok(())
}

fn visit_files(store: &Store, mut visit: impl FnMut(&Path, &str, u64) -> Result<()>) -> Result<()> {
    let mut statement = store.db.prepare(
        "SELECT e.folder,f.position,f.name,f.size FROM files f
         LEFT JOIN entries e ON e.id=f.entry_id ORDER BY f.entry_id,f.position",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(2)?;
        let folder: String = row.get(0)?;
        let dir = store.folder_path(&folder)?;
        let path = copy_path(&dir, row.get(1)?, &name);
        let expected = row.get::<_, u64>(3)?;
        let check = || -> Result<()> {
            ensure!(
                real_dir(&dir)? && regular_file(&path)?,
                "Путь содержит ссылку."
            );
            let bytes = File::open(&path)?.metadata()?.len();
            ensure!(
                bytes == expected,
                "Ожидалось {expected} Б, на диске {bytes} Б."
            );
            Ok(())
        };
        check().with_context(|| {
            format!(
                "Повреждено или недоступно вложение «{name}» ({})",
                path.display()
            )
        })?;
        visit(&path, &name, expected)?;
    }
    Ok(())
}

pub fn inspect(root: &Path) -> Result<Report> {
    let store = reader(root)?;
    store.db.execute_batch("BEGIN")?;
    check_database(&store.db)?;
    let entries = store
        .db
        .query_row("SELECT count(*) FROM entries", [], |r| r.get(0))?;
    let database = fs::metadata(root.join("stash.sqlite3"))?.len();
    let mut report = Report {
        database,
        entries,
        files: 0,
        total: database,
        formats: vec![],
    };
    let mut formats = BTreeMap::<String, (u64, u64)>::new();
    visit_files(&store, |_, name, size| {
        let group = formats.entry(file_format(name)).or_default();
        group.0 += 1;
        group.1 += size;
        report.files += 1;
        report.total += size;
        Ok(())
    })?;
    report.formats = formats
        .into_iter()
        .map(|(format, (count, bytes))| Usage {
            format,
            count,
            bytes,
        })
        .collect();
    report
        .formats
        .sort_by_key(|item| std::cmp::Reverse(item.bytes));
    Ok(report)
}

#[cfg(test)]
mod tests;
