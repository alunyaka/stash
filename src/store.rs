//! Local SQLite store. External files are imported only on explicit insertion.

mod relocation;

use anyhow::{ensure, Context, Result};
use rusqlite::{params, params_from_iter, types::Value, Connection};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const FILE_INDEX_LIMIT: usize = 512 * 1024;
const ENTRY_INDEX_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub enum Incoming {
    File(PathBuf),
    Png(Vec<u8>),
}

#[derive(Default, Clone)]
pub struct Draft {
    pub body: String,
    pub tags: Vec<String>,
    pub starred: bool,
    pub files: Vec<Incoming>,
}

impl Draft {
    pub fn rebase_files(&mut self, old: &Path, new: &Path) {
        for input in &mut self.files {
            if let Incoming::File(path) = input {
                if let Ok(relative) = path.strip_prefix(old.join("attachments")) {
                    let moved = new.join("attachments").join(relative);
                    if moved.is_file() {
                        *path = moved;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub body: String,
    pub created_at: i64,
    pub tags: Vec<String>,
    pub starred: bool,
    pub files: Vec<Attachment>,
}

#[derive(Default)]
pub struct Catalog {
    pub count: usize,
    pub starred: usize,
    pub tags: Vec<(String, usize)>,
}

pub struct Store {
    db: Connection,
    attachments: PathBuf,
}

impl Store {
    pub fn root(&self) -> &Path {
        self.attachments.parent().expect("attachments has a parent")
    }

    pub fn open_profile(location: &crate::location::Location) -> Result<Self> {
        // Never create a fresh DB if a selected disk disappears during startup.
        if let Some(root) = location.selected()? {
            return Self::open_existing(&root)
                .with_context(|| format!("Не удалось открыть хранилище {}", root.display()));
        }
        Self::open(location.default_dir())
    }

    pub fn open(root: &Path) -> Result<Self> {
        let path = root.join("stash.sqlite3");
        if path.try_exists()? {
            return Self::open_existing(root)
                .with_context(|| format!("Не удалось открыть хранилище {}", root.display()));
        }
        let attachments = std::path::absolute(root)?.join("attachments");
        fs::create_dir_all(&attachments)?;
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                starred INTEGER NOT NULL,
                folder TEXT UNIQUE
             );
             CREATE TABLE IF NOT EXISTS files (
                entry_id INTEGER REFERENCES entries ON DELETE CASCADE,
                position INTEGER NOT NULL,
                name TEXT NOT NULL,
                size INTEGER NOT NULL,
                PRIMARY KEY(entry_id, position)
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS content USING fts5(
                body, tags, file_text, tag_keys UNINDEXED, tokenize='unicode61'
             );
             CREATE TABLE IF NOT EXISTS pending_removal (folder TEXT PRIMARY KEY NOT NULL);",
        )?;
        Ok(Self { db, attachments })
    }

    fn open_existing(root: &Path) -> Result<Self> {
        let attachments = std::path::absolute(root)?.join("attachments");
        ensure!(
            attachments.is_dir(),
            "Не найдена папка вложений {}",
            attachments.display()
        );
        let db = Connection::open_with_flags(
            root.join("stash.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.execute_batch("PRAGMA foreign_keys = ON;")?;
        // An empty or unrelated SQLite file must not become a new library.
        db.prepare(
            "SELECT e.id, e.folder, c.body, f.name FROM entries e
             JOIN content c ON e.id=c.rowid JOIN files f ON f.entry_id=e.id LIMIT 0",
        )
        .context("Файл не содержит базу данных Stash")?;
        let store = Self { db, attachments };
        store.retry_removals()?;
        Ok(store)
    }

    pub fn insert(&mut self, draft: &Draft) -> Result<i64> {
        ensure!(
            !draft.body.trim().is_empty() || !draft.files.is_empty(),
            "Пустая запись"
        );

        // A failed file copy or SQLite transaction drops this directory with all staged files.
        let dir = if draft.files.is_empty() {
            None
        } else {
            Some(
                tempfile::Builder::new()
                    .prefix("stash-")
                    .rand_bytes(16)
                    .tempdir_in(&self.attachments)?,
            )
        };
        let mut files = Vec::new();
        let mut file_text = String::new();
        let mut budget = ENTRY_INDEX_LIMIT;
        if let Some(dir) = &dir {
            for (i, input) in draft.files.iter().enumerate() {
                let file = save_file(dir.path(), i, input)?;
                file_text.push_str(&file.name);
                file_text.push('\n');
                if matches!(input, Incoming::File(_)) && budget > 0 {
                    index_file(&file.path, &mut budget, &mut file_text)?;
                }
                files.push(file);
            }
        }

        let folder = dir
            .as_ref()
            .and_then(|d| d.path().file_name())
            .and_then(|s| s.to_str());
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO entries(starred,folder) VALUES (?,?)",
            params![draft.starred, folder],
        )?;
        let id = tx.last_insert_rowid();
        let (tags, keys) = tag_fields(&draft.tags);
        tx.execute(
            "INSERT INTO content(rowid,body,tags,file_text,tag_keys) VALUES (?,?,?,?,?)",
            params![id, draft.body, tags, file_text, keys],
        )?;
        for (i, file) in files.iter().enumerate() {
            tx.execute(
                "INSERT INTO files(entry_id,position,name,size) VALUES (?,?,?,?)",
                params![id, i, file.name, file.size],
            )?;
        }
        tx.commit()?;
        if let Some(dir) = dir {
            let _ = dir.keep();
        }
        Ok(id)
    }

    /// Unqualified words are prefix matches. Each #tag requires an exact, case-insensitive match.
    pub fn search(&self, q: &str, starred_only: bool, limit: usize) -> Result<Vec<Entry>> {
        let mut sql = String::from(
            "SELECT e.id,e.created_at,e.starred,e.folder,c.body,c.tags
             FROM entries e JOIN content c ON c.rowid=e.id WHERE 1",
        );
        let mut args = Vec::<Value>::new();
        let mut words = Vec::new();
        if starred_only {
            sql.push_str(" AND e.starred=1");
        }
        for token in q.split_whitespace() {
            if let Some(tag) = token.strip_prefix('#').filter(|t| !t.is_empty()) {
                sql.push_str(" AND instr(c.tag_keys, ?) > 0");
                args.push(format!("\n{}\n", tag.to_lowercase()).into());
            } else {
                // Do not interpret snippets or user text as FTS5 expressions.
                words.push(format!("\"{}\"*", token.replace('"', "\"\"")));
            }
        }
        if !words.is_empty() {
            sql.push_str(" AND content MATCH ?");
            args.push(words.join(" AND ").into());
        }
        sql.push_str(" ORDER BY e.id DESC LIMIT ?");
        args.push(i64::try_from(limit)?.into());
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut files = self.db.prepare_cached(
            "SELECT position,name,size FROM files WHERE entry_id=? ORDER BY position",
        )?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let mut attachments = Vec::new();
            if let Some(folder) = row.get::<_, Option<String>>(3)? {
                let dir = self.folder_path(&folder)?;
                let mut items = files.query([id])?;
                while let Some(item) = items.next()? {
                    let name: String = item.get(1)?;
                    attachments.push(Attachment {
                        path: copy_path(&dir, item.get(0)?, &name),
                        name,
                        size: item.get(2)?,
                    });
                }
            }
            result.push(Entry {
                id,
                created_at: row.get(1)?,
                starred: row.get(2)?,
                body: row.get(4)?,
                tags: row
                    .get::<_, String>(5)?
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                files: attachments,
            });
        }
        Ok(result)
    }

    /// Navigation counts cover the entire library, independent of search and pagination.
    pub fn catalog(&self) -> Result<Catalog> {
        let (count, starred) = self.db.query_row(
            "SELECT count(*), coalesce(sum(starred),0) FROM entries",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut groups = std::collections::BTreeMap::new();
        let mut statement = self
            .db
            .prepare("SELECT tags FROM content WHERE tags <> ''")?;
        for tags in statement.query_map([], |row| row.get::<_, String>(0))? {
            for tag in tags?.lines() {
                let group = groups
                    .entry(tag.to_lowercase())
                    .or_insert_with(|| (tag.to_owned(), 0));
                group.1 += 1;
            }
        }
        Ok(Catalog {
            count,
            starred,
            tags: groups.into_values().collect(),
        })
    }

    pub fn set_starred(&self, id: i64, value: bool) -> Result<()> {
        let n = self.db.execute(
            "UPDATE entries SET starred=? WHERE id=?",
            params![value, id],
        )?;
        ensure!(n == 1, "Запись не найдена");
        Ok(())
    }

    pub fn set_tags(&self, id: i64, tags: &[String]) -> Result<()> {
        let (tags, keys) = tag_fields(tags);
        let n = self.db.execute(
            "UPDATE content SET tags=?,tag_keys=? WHERE rowid=?",
            params![tags, keys, id],
        )?;
        ensure!(n == 1, "Запись не найдена");
        Ok(())
    }

    pub fn delete(&mut self, id: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        let folder: Option<String> = tx.query_row(
            "DELETE FROM entries WHERE id=? RETURNING folder",
            [id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM content WHERE rowid=?", [id])?;
        if let Some(folder) = &folder {
            tx.execute("INSERT INTO pending_removal(folder) VALUES (?)", [folder])?;
        }
        tx.commit()?;
        self.retry_removals()
    }

    // A viewer may still have an attachment open on Windows. Keep failed deletions queued.
    fn retry_removals(&self) -> Result<()> {
        let mut stmt = self.db.prepare("SELECT folder FROM pending_removal")?;
        let folders = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for folder in folders {
            if let Err(e) = fs::remove_dir_all(self.folder_path(&folder)?) {
                if e.kind() != io::ErrorKind::NotFound {
                    continue;
                }
            }
            self.db
                .execute("DELETE FROM pending_removal WHERE folder=?", [folder])?;
        }
        Ok(())
    }

    fn folder_path(&self, folder: &str) -> Result<PathBuf> {
        let key = folder.strip_prefix("stash-").unwrap_or_default();
        ensure!(
            key.len() == 16 && key.bytes().all(|b| b.is_ascii_alphanumeric()),
            "Некорректный каталог вложений"
        );
        Ok(self.attachments.join(folder))
    }
}

fn tag_fields(tags: &[String]) -> (String, String) {
    let mut seen = HashSet::new();
    let tags = tags
        .iter()
        .flat_map(|s| s.split_whitespace())
        .map(|t| t.trim_start_matches('#'))
        .filter(|t| !t.is_empty() && seen.insert(t.to_lowercase()))
        .collect::<Vec<_>>()
        .join("\n");
    let keys = format!("\n{}\n", tags.to_lowercase());
    (tags, keys)
}

// Original names are display data. An extension may be copied but never a user path.
fn copy_path(dir: &Path, position: usize, name: &str) -> PathBuf {
    let mut path = dir.join(position.to_string());
    if let Some(ext) = Path::new(name).extension().and_then(|s| s.to_str()) {
        if ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            path.set_extension(ext);
        }
    }
    path
}

fn save_file(dir: &Path, position: usize, input: &Incoming) -> Result<Attachment> {
    let name = match input {
        Incoming::File(src) => src
            .file_name()
            .context("Нужно выбрать файл")?
            .to_string_lossy()
            .into_owned(),
        Incoming::Png(_) => format!("Снимок-{}.png", position + 1),
    };
    let path = copy_path(dir, position, &name);
    let mut dest = File::create_new(&path)?;
    let size = match input {
        Incoming::File(src) => {
            ensure!(src.is_file(), "Файл недоступен: {name}");
            io::copy(&mut File::open(src)?, &mut dest)
                .with_context(|| format!("Не удалось скопировать {name}"))?
        }
        Incoming::Png(bytes) => {
            dest.write_all(bytes)?;
            bytes.len() as u64
        }
    };
    Ok(Attachment { name, path, size })
}

fn index_file(path: &Path, budget: &mut usize, text: &mut String) -> Result<()> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(FILE_INDEX_LIMIT.min(*budget) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok(());
    }
    let utf8 = match std::str::from_utf8(&bytes) {
        Ok(s) => s,
        // An index limit can split a multi-byte character.
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()])?,
        Err(_) => return Ok(()),
    };
    *budget -= utf8.len();
    text.push_str(utf8);
    text.push('\n');
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistence_tags_stars_and_search() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let draft = Draft {
            body: "    #include <stdio.h>\nОшибка подключения".into(),
            tags: vec!["#Сеть".into(), "сеть".into(), "C++".into()],
            ..Draft::default()
        };
        let first = store.insert(&draft)?;
        let second = store.insert(&Draft {
            body: "Ошибка диска".into(),
            ..Draft::default()
        })?;
        store.set_starred(first, true)?;
        drop(store);

        let store = Store::open(root.path())?;
        assert_eq!(store.search("", false, 1)?[0].id, second);
        assert_eq!(store.search("оши", false, 10)?.len(), 2);
        let hits = store.search("подкл #сеТь ОШИБКА #c++", true, 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, first);
        assert_eq!(hits[0].body, draft.body);
        assert_eq!(hits[0].tags, ["Сеть", "C++"]);
        assert!(hits[0].starred && hits[0].created_at > 0);
        assert!(store.search("#се", false, 10)?.is_empty());
        assert!(store.search("#include", false, 10)?.is_empty());
        store.set_tags(first, &["Работа".into()])?;
        assert!(store.search("сеть", false, 10)?.is_empty());
        assert_eq!(store.search("раб", false, 10)?[0].id, first);
        store.set_starred(first, false)?;
        assert!(store.search("", true, 10)?.is_empty());
        for q in ["#", "*", "(", "\"", "NEAR", "ошибка OR '5'", "+#-"] {
            store.search(q, false, 10)?;
        }
        Ok(())
    }

    #[test]
    fn mixed_attachments_are_owned_searchable_and_removable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let log = root.path().join("server.log");
        fs::write(&log, "Check Connection timeout")?;
        let png = b"\x89PNG\r\n\x1a\n";
        let draft = Draft {
            files: vec![
                Incoming::Png(png.to_vec()),
                Incoming::File(log.clone()),
                Incoming::File(log.clone()),
            ],
            ..Draft::default()
        };
        let first = store.insert(&draft)?;
        let second = store.insert(&draft)?;
        fs::remove_file(&log)?;
        drop(store);

        let mut store = Store::open(root.path())?;
        store.set_tags(first, &["db".into()])?;
        let hits = store.search("time server.log #db", false, 10)?;
        assert_eq!(hits.len(), 1);
        let files = &hits[0].files;
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].size, png.len() as u64);
        assert_eq!(fs::read(&files[0].path)?, png);
        assert!(files[1].path.is_absolute());
        assert_ne!(files[1].path, files[2].path);
        assert_eq!(files[1].name, "server.log");
        assert_eq!(
            fs::read_to_string(&files[1].path)?,
            "Check Connection timeout"
        );
        store.delete(first)?;
        assert!(files.iter().all(|f| !f.path.exists()));
        let remaining = store.search("connection", false, 10)?;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, second);
        assert!(remaining[0].files.iter().all(|f| f.path.exists()));
        Ok(())
    }

    #[test]
    fn empty_and_partial_drafts_leave_no_data() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let mut draft = Draft {
            body: " \r\n".into(),
            ..Draft::default()
        };
        assert!(store.insert(&draft).is_err());
        draft.files.push(Incoming::Png(vec![1]));
        draft
            .files
            .push(Incoming::File(root.path().join("missing.txt")));
        assert!(store.insert(&draft).is_err());
        assert!(store.search("", false, 10)?.is_empty());
        assert_eq!(fs::read_dir(&store.attachments)?.count(), 0);
        Ok(())
    }

    #[test]
    fn sql_failure_rolls_back_both_index_and_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        store.db.execute_batch(
            "CREATE TEMP TRIGGER fail_file_insert BEFORE INSERT ON files
             BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )?;
        let draft = Draft {
            body: "partial".into(),
            files: vec![Incoming::Png(vec![1])],
            ..Draft::default()
        };
        assert!(store.insert(&draft).is_err());
        assert!(store.search("", false, 10)?.is_empty());
        assert_eq!(fs::read_dir(&store.attachments)?.count(), 0);
        store.db.execute_batch("DROP TRIGGER fail_file_insert")?;
        store.insert(&draft)?;
        assert_eq!(store.search("partial", false, 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn pending_removals_are_limited_to_stash_directories() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path())?;
        assert!(store.folder_path("../other").is_err());
        let folder = "stash-0123456789abcdef";
        let path = store.folder_path(folder)?;
        fs::create_dir(&path)?;
        store
            .db
            .execute("INSERT INTO pending_removal VALUES (?)", [folder])?;
        drop(store);
        Store::open(root.path())?;
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn index_has_a_budget_and_skips_binary_data() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("large.log");
        let mut budget = ENTRY_INDEX_LIMIT;
        let mut text = String::new();
        fs::write(&source, "Начало\0Скрыто")?;
        index_file(&source, &mut budget, &mut text)?;
        assert!(text.is_empty());
        let content = format!("{}Ж конец", "a".repeat(FILE_INDEX_LIMIT - 1));
        fs::write(&source, content)?;
        index_file(&source, &mut budget, &mut text)?;
        assert_eq!(text.len(), FILE_INDEX_LIMIT);
        assert_eq!(budget, ENTRY_INDEX_LIMIT - (FILE_INDEX_LIMIT - 1));
        let mut budget = 3;
        index_file(&source, &mut budget, &mut text)?;
        assert_eq!(budget, 0);
        Ok(())
    }
}
