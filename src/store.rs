//! Local SQLite store. External files are imported only on explicit saves.
mod conversion;
pub mod embedded;
pub mod planner;
pub use conversion::EntryKind;
mod tabs;
mod undo;
pub use undo::Change;

mod versions;
pub use versions::Version;
pub mod export;
mod file_library;
mod file_tags;
mod gallery;
pub mod global_search;
pub mod links;
pub use file_library::{file_format, valid_file_name};
pub use links::LibraryIndex;
mod note_syntax;
pub use crate::snippets::SYNTAXES;
mod article_images;
pub(super) mod editor;
pub use article_images::{
    article_image_token, attachment_marker, inline_attachments, valid_article_token,
};
pub mod backup;
mod imports;
mod origins;
pub use origins::{CaptureSource, EntrySources};
mod page;
pub use page::{query_chunks, query_tokens};
mod pins;
mod quick_append;
pub use imports::{ImportPlan, ReadyImport, SaveTo};
mod recognition;
mod relocation;
mod shelves;

pub use gallery::{is_image, GalleryItem};
pub use pins::{can_pin, pin_scope};
pub use recognition::OcrJob;
pub use shelves::{ShelfAction, TRASH_LIFETIME};
mod reminders;
mod tag_icons;
mod tag_index;
mod tag_move;
pub mod tasks;
mod templates;
mod text_preview;
mod triage;
pub use text_preview::{read_text_page, TextPage, TextReader, TextRequest};

pub use tag_icons::{CustomIcon, TagIcon, MAX_CUSTOM_ICONS, MAX_ICON_BYTES};
use tag_index::TagIndex;
pub use tag_move::TagMove;

use anyhow::{ensure, Context, Result};
use rusqlite::{params, params_from_iter, types::Value, Connection};
use std::{
    collections::{HashMap, HashSet},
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
    pub snippet_title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub starred: bool,
    pub files: Vec<Incoming>,
    /// Opaque local attachment IDs, keyed by position in this draft only.
    /// A missing marker leaves the attachment available below the text.
    pub inline: Vec<(usize, String)>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub width_pct: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    partial: bool,
    /// Optional, searchable display text. Never part of the clipboard source.
    pub snippet_title: String,
    pub id: i64,
    /// Derived from the snippet tag. Also cached in entries for task queries.
    pub syntax: Option<String>,
    /// Per-snippet opt-in. Regular notes and trashed entries are always literal.
    pub template: bool,
    /// Pinned in this particular result set, independent of stars and other scopes.
    pub pinned: bool,
    pub body: String,
    pub created_at: i64,
    pub trashed_at: Option<i64>,
    pub tags: Vec<String>,
    pub starred: bool,
    pub files: Vec<Attachment>,
    manual_tag_count: usize,
}

impl Entry {
    /// Only the tags from the separate input should be fed back into Draft::tags.
    pub fn manual_tags(&self) -> &[String] {
        &self.tags[..self.manual_tag_count.min(self.tags.len())]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Notes,
    Snippets,
    Articles,
    Starred,
    Untagged,
    Archive,
    Trash,
}

impl Filter {
    pub fn hidden(self) -> bool {
        matches!(self, Self::Archive | Self::Trash)
    }
}

#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub struct Catalog {
    pub count: usize,
    pub notes: usize,
    pub snippets: usize,
    pub images: usize,
    pub files: usize,
    pub starred: usize,
    pub untagged: usize,
    pub archived: usize,
    pub trashed: usize,
    pub next_purge: Option<i64>,
    /// Complete paths in preorder, including implicit ancestors. Counts are
    /// distinct entries in the whole subtree, independent of the current query.
    pub tags: Vec<(String, usize)>,
    /// Active paths, most recently pinned first. Keep tags in preorder for tree lookups.
    pub pinned_tags: Vec<String>,
    /// Lowercase full paths, including implicit parent tags. SVGs are loaded separately.
    pub icons: HashMap<String, TagIcon>,
}

impl Catalog {
    fn finish(mut self, db: &Connection) -> Result<Self> {
        let (archived, trashed, oldest): (usize, usize, Option<i64>) = db.query_row(
            "SELECT count(*)-count(trashed_at),count(trashed_at),min(trashed_at) FROM shelves",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        self.archived = archived;
        self.trashed = trashed;
        self.next_purge = oldest.map(|t| t.saturating_add(TRASH_LIFETIME));
        self.icons = tag_icons::assignments(db)?;
        self.pinned_tags = pins::active_tags(db, &self)?;
        Ok(self)
    }
}

pub struct Store {
    db: Connection,
    attachments: PathBuf,
}

// A saved checklist with a heading or explanatory text is still a note.
// Classify existing entries at query time so older libraries, edits, restores
// and tag changes all use the same rules, before applying LIMIT or pin order.
fn register_sections(db: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    global_search::register_sources(db)?;
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    let error = |e| rusqlite::Error::UserFunctionError(Box::new(e));
    db.create_scalar_function("stash_note", 2, flags, move |ctx| {
        Ok(tasks::note_with_labels(
            ctx.get_raw(0).as_str().map_err(error)?,
            ctx.get_raw(1).as_str().map_err(error)?,
        ))
    })?;
    db.create_scalar_function("stash_tasks", 1, flags, move |ctx| {
        Ok(tasks::contains_task(
            ctx.get_raw(0).as_str().map_err(error)?,
        ))
    })?;
    db.create_scalar_function("stash_untagged", 1, flags, move |ctx| {
        Ok(ctx
            .get_raw(0)
            .as_str()
            .map_err(error)?
            .lines()
            .all(crate::tags::builtin))
    })?;
    Ok(())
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
        let mut db = Connection::open(path)?;
        Self::create_schema(&mut db)?;
        Ok(Self { db, attachments })
    }

    // Each independent library (including every test fixture) needs just one
    // durable commit. SQLite ignores changes to foreign_keys inside a transaction.
    fn create_schema(db: &mut Connection) -> Result<()> {
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                starred INTEGER NOT NULL,
                folder TEXT UNIQUE,
                manual_tag_count INTEGER,
                syntax TEXT
             );
             CREATE TABLE IF NOT EXISTS files (
                entry_id INTEGER REFERENCES entries ON DELETE CASCADE,
                position INTEGER NOT NULL,
                name TEXT NOT NULL,
                size INTEGER NOT NULL,
                PRIMARY KEY(entry_id, position)
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS content USING fts5(
                body, tags, file_text, tag_keys UNINDEXED, snippet_title, tokenize='unicode61'
             );
             CREATE TABLE IF NOT EXISTS pending_removal (folder TEXT PRIMARY KEY NOT NULL);",
        )?;
        links::init(&tx)?;
        versions::init(&tx)?;
        global_search::init(&tx)?;
        register_sections(&tx)?;
        page::init(&tx)?;
        shelves::init(&tx)?;
        templates::init(&tx)?;
        origins::init(&tx)?;
        article_images::init(&tx)?;
        embedded::init(&tx)?;
        planner::init(&tx)?;
        recognition::init(&tx)?;
        gallery::init(&tx)?;
        file_library::init(&tx)?;
        tag_icons::init(&tx)?;
        pins::init(&tx)?;
        tx.pragma_update(None, "user_version", note_syntax::VERSION)?;
        tx.commit()?;
        Ok(())
    }

    fn open_existing(root: &Path) -> Result<Self> {
        let attachments = std::path::absolute(root)?.join("attachments");
        ensure!(
            attachments.is_dir(),
            "Не найдена папка вложений {}",
            attachments.display()
        );
        let mut db = Connection::open_with_flags(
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
        note_syntax::upgrade(&db)?;
        note_syntax::upgrade_titles(&mut db)?;
        links::init(&db)?;
        versions::init(&db)?;
        global_search::init(&db)?;
        tag_index::upgrade(&mut db).context("Не удалось обновить индекс тегов")?;
        register_sections(&db)?;
        page::init(&db)?;
        shelves::init(&db)?;
        templates::init(&db)?;
        origins::init(&db)?;
        article_images::init(&db)?;
        embedded::init(&db)?;
        planner::init(&db)?;
        recognition::init(&db)?;
        gallery::init(&db)?;
        file_library::init(&db)?;
        let tx = db.transaction()?;
        tag_icons::init(&tx)?;
        tx.commit()?;
        pins::init(&db)?;
        note_syntax::migrate(&mut db)?;
        let store = Self { db, attachments };
        store.retry_removals()?;
        Ok(store)
    }

    pub fn insert(&mut self, draft: &Draft) -> Result<i64> {
        self.save_sync(SaveTo::New, draft, None)
    }

    /// Existing attachments are identified by their paths in Entry::files.
    pub fn update(&mut self, id: i64, draft: &Draft) -> Result<()> {
        self.save_sync(SaveTo::Edit(id), draft, None).map(|_| ())
    }

    fn read_files(&self, id: i64, folder: Option<&str>) -> Result<Vec<Attachment>> {
        let Some(folder) = folder else {
            return Ok(Vec::new());
        };
        let dir = self.folder_path(folder)?;
        let mut files = self.db.prepare_cached(
            "SELECT f.position,f.name,f.size,l.width_pct FROM files f
             LEFT JOIN image_layout l USING(entry_id,position)
             WHERE f.entry_id=? ORDER BY f.position",
        )?;
        let mut items = files.query([id])?;
        let mut attachments = Vec::new();
        while let Some(item) = items.next()? {
            let name: String = item.get(1)?;
            attachments.push(Attachment {
                path: copy_path(&dir, item.get(0)?, &name),
                name,
                size: item.get(2)?,
                width_pct: item.get(3)?,
            });
        }
        Ok(attachments)
    }

    /// Unqualified words are prefix matches. Each #tag requires an exact, case-insensitive match.
    pub fn search(&self, q: &str, starred_only: bool, limit: usize) -> Result<Vec<Entry>> {
        self.search_tags(q, starred_only, limit, false)
    }

    /// Optionally include descendants of each #tag. Use literal separators so
    /// #work finds work/logs but never workshop or project/work.
    pub fn search_tags(
        &self,
        q: &str,
        starred_only: bool,
        limit: usize,
        include_nested: bool,
    ) -> Result<Vec<Entry>> {
        let filter = if starred_only {
            Filter::Starred
        } else {
            Filter::All
        };
        self.search_filtered(q, filter, limit, include_nested)
    }

    /// Apply the scope before pagination. The indexed labels combine manual
    /// and inline tags, including all nested paths.
    pub fn search_filtered(
        &self,
        q: &str,
        filter: Filter,
        limit: usize,
        include_nested: bool,
    ) -> Result<Vec<Entry>> {
        let mut result = Vec::new();
        self.visit_filtered(q, filter, limit, include_nested, |entry| result.push(entry))?;
        Ok(result)
    }

    /// Tag overviews need all matches but only keep a short summary of each.
    /// Let the caller discard each body before loading the next one.
    pub fn visit_filtered(
        &self,
        q: &str,
        filter: Filter,
        limit: usize,
        include_nested: bool,
        visit: impl FnMut(Entry),
    ) -> Result<()> {
        self.visit_page(
            q,
            filter,
            limit,
            include_nested,
            page::Projection::Full,
            visit,
        )
    }

    fn visit_page(
        &self,
        q: &str,
        filter: Filter,
        limit: usize,
        include_nested: bool,
        projection: page::Projection,
        mut visit: impl FnMut(Entry),
    ) -> Result<()> {
        // The list and the quick finder run on every keystroke. A partial
        // filter must not reopen an unfiltered list or keep stale results.
        let Ok((plain, sources)) = global_search::split_sources(q) else {
            return Ok(());
        };
        let q = plain.as_ref();
        let (previews, first) = match projection {
            page::Projection::Full => (false, None),
            page::Projection::Preview { first } | page::Projection::Notebook { first } => {
                (true, first)
            }
        };
        let rank = if let Some(id) = first {
            self.page_rank(q, filter, id)?
        } else {
            None
        };
        // Byte slices bound the sort buffer even for huge one-line snippets.
        // Using BLOB preserves embedded NULs, unlike SQLite text substr().
        let body = if previews {
            // SQLite substr on an empty BLOB can return NULL (file-only entries).
            format!(
                "coalesce(substr(CAST(c.body AS BLOB),1,{}),x'')",
                page::PREVIEW_BYTES + 1
            )
        } else {
            "c.body".to_owned()
        };
        // FTS can walk rowids backwards and stop at the page limit. Sorting
        // by the equivalent joined key makes SQLite classify every note first.
        let (key, from) = page::source(q, filter, !sources.is_empty());
        let mut sql = format!(
            "WITH matches AS NOT MATERIALIZED (
             SELECT {key} AS id,e.created_at,e.starred,e.folder,{body},c.tags,e.manual_tag_count,
                    s.trashed_at,e.syntax,coalesce(c.snippet_title,'') AS snippet_title,
                    CASE WHEN e.syntax IS NOT NULL AND s.trashed_at IS NULL
                      THEN EXISTS(SELECT 1 FROM snippet_templates t WHERE t.entry_id=e.id)
                      ELSE 0 END AS template
             FROM {from} WHERE 1",
        );
        let mut args = Vec::new();
        sources.append_sql(&mut sql, &mut args);
        append_search(&mut sql, &mut args, q, filter, include_nested);
        if matches!(projection, page::Projection::Notebook { .. }) {
            page::notebook_filter(&mut sql, filter);
        }
        let scope = pin_scope(q).unwrap_or_default().to_lowercase();
        let unpinned = first.is_some() && rank.is_none();
        if let Some(start) = first.filter(|_| unpinned) {
            sql.push_str(&format!(" AND {key}<=?"));
            args.push(start.into());
            if can_pin(q, filter) {
                sql.push_str(" AND c.rowid NOT IN (SELECT entry_id FROM note_pins WHERE scope=?)");
                args.push(scope.clone().into());
            }
        }
        sql.push(')');
        let limit = i64::try_from(limit)?;
        if can_pin(q, filter) && !unpinned {
            // Read pins via their scope index and unpinned notes in rowid order.
            // Bound the latter before merging so a small page never requires
            // sorting the entire library, including potentially large bodies.
            sql.push_str(
                ", pins AS (SELECT entry_id, rank FROM note_pins WHERE scope=?)
                 SELECT m.*, p.rank AS pin_rank FROM pins p JOIN matches m ON m.id=p.entry_id",
            );
            args.push(scope.into());
            if let Some(rank) = rank {
                sql.push_str(" WHERE p.rank<=?");
                args.push(rank.into());
            }
            sql.push_str(
                " UNION ALL
                 SELECT recent.*, NULL FROM (
                     SELECT * FROM matches WHERE id NOT IN (SELECT entry_id FROM pins)
                     ORDER BY id DESC LIMIT ?
                 ) AS recent
                 ORDER BY pin_rank DESC, id DESC LIMIT ?",
            );

            args.push(limit.into());
        } else {
            sql.push_str(" SELECT *, NULL FROM matches ORDER BY ");
            if filter == Filter::Trash {
                sql.push_str("trashed_at DESC, ");
            }
            sql.push_str("id DESC LIMIT ?");
        }
        args.push(limit.into());
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let folder: Option<String> = row.get(3)?;
            let tags: Vec<_> = row
                .get::<_, String>(5)?
                .lines()
                .map(str::to_owned)
                .collect();
            let (body, partial) = if previews {
                let bytes = row.get_ref(4)?.as_blob()?;
                if bytes.len() > page::PREVIEW_BYTES {
                    let prefix = &bytes[..page::PREVIEW_BYTES];
                    let text = match std::str::from_utf8(prefix) {
                        Ok(text) => text,
                        Err(err) if err.error_len().is_none() => {
                            std::str::from_utf8(&prefix[..err.valid_up_to()])?
                        }
                        Err(err) => return Err(err.into()),
                    };
                    (text.to_owned(), true)
                } else {
                    (std::str::from_utf8(bytes)?.to_owned(), false)
                }
            } else {
                (row.get(4)?, false)
            };
            visit(Entry {
                partial,
                id,
                created_at: row.get(1)?,
                trashed_at: row.get(7)?,
                syntax: row.get(8)?,
                snippet_title: row.get(9)?,
                template: row.get(10)?,
                pinned: row.get::<_, Option<i64>>(11)?.is_some(),
                starred: row.get(2)?,
                body,
                manual_tag_count: row.get::<_, Option<usize>>(6)?.unwrap_or(tags.len()),
                tags,
                files: self.read_files(id, folder.as_deref())?,
            });
        }
        Ok(())
    }

    /// Navigation counts cover the entire library, independent of search and pagination.
    pub fn catalog(&self) -> Result<Catalog> {
        let (count, starred): (usize, usize) = self.db.query_row(
            "SELECT count(*), coalesce(sum(starred),0) FROM entries WHERE id NOT IN (SELECT entry_id FROM shelves)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let (notes, snippets) = self.db.query_row(
            "SELECT count(*) FILTER (WHERE e.syntax IS NULL AND stash_note(c.body,c.tags)),
                    count(e.syntax) FROM entries e JOIN content c ON c.rowid=e.id
             WHERE e.id NOT IN (SELECT entry_id FROM shelves)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let tagged = tag_index::scan_tags(&self.db, true)?;
        Catalog {
            images: gallery::count(&self.db)?,
            files: self.db.query_row(
                "SELECT count(*) FROM files WHERE entry_id NOT IN (SELECT entry_id FROM shelves)",
                [],
                |r| r.get(0),
            )?,
            count,
            notes,
            snippets,
            starred,
            untagged: count.saturating_sub(tagged.entries),
            tags: tagged.paths,
            ..Default::default()
        }
        .finish(&self.db)
    }

    pub fn set_starred(&self, id: i64, value: bool) -> Result<()> {
        let n = self.db.execute(
            "UPDATE entries SET starred=? WHERE id=?",
            params![value, id],
        )?;
        ensure!(n == 1, "Запись не найдена");
        Ok(())
    }

    /// Change explicitly assigned tags, retaining ordinary inline tags.
    pub fn set_tags(&self, id: i64, tags: &[String]) -> Result<()> {
        self.replace_tags(id, tags, false)
    }

    /// The editor includes the implicit #tasks chip of old standalone tasks.
    /// Removing it is an explicit request to convert the task back to prose.
    pub fn set_editor_tags(&self, id: i64, tags: &[String]) -> Result<()> {
        self.replace_tags(id, tags, true)
    }

    fn replace_tags(&self, id: i64, tags: &[String], editor: bool) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let (body, labels, count): (String, String, Option<usize>) = tx
            .query_row(
                "SELECT c.body,c.tags,e.manual_tag_count
                 FROM content c JOIN entries e ON e.id=c.rowid WHERE c.rowid=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .context("Не удалось найти запись")?;
        let explicit = labels
            .lines()
            .take(count.unwrap_or(usize::MAX))
            .any(tasks::builtin);
        TagIndex::retag(&tx, id, &body, &labels, tags, editor || explicit)?;
        tag_icons::reconcile(&tx, None)?;
        tx.commit()?;
        Ok(())
    }

    /// Assign one sidebar tag without turning existing inline tags into
    /// manual ones. A repeated drop, including onto an inline tag, is a no-op.
    pub fn add_tag(&mut self, id: i64, path: &str) -> Result<bool> {
        Ok(self.add_tag_to_entries(&[id], path)? != 0)
    }

    /// Assign the same tag to the whole selection in one transaction. Return
    /// the number of distinct notes changed. A missing note cancels the drop.
    pub fn add_tag_to_entries(&mut self, ids: &[i64], path: &str) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Resolve the sidebar spelling and implicit parents once for the batch.
        let catalog = Catalog {
            tags: tag_index::scan_tags(&tx, true)?.paths,
            ..Default::default()
        };
        let target = if crate::tags::builtin(path) {
            path.trim_start_matches('#')
        } else {
            let position = catalog.tag_position(path).ok().context("Тег не найден")?;
            &catalog.tags[position].0
        };
        let key = target.to_lowercase();
        let mut seen = HashSet::with_capacity(ids.len());
        let mut changed = 0;
        let mut note = tx.prepare(
            "SELECT c.body, c.tags, e.manual_tag_count
             FROM entries e JOIN content c ON c.rowid=e.id WHERE e.id=?
             AND e.id NOT IN (SELECT entry_id FROM shelves)",
        )?;
        for &id in ids {
            if !seen.insert(id) {
                continue;
            }
            let (body, labels, manual_count): (String, String, Option<usize>) = note
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .context("Запись не найдена")?;
            if labels.lines().any(|tag| tag.to_lowercase() == key)
                && (!tasks::builtin(target) || tasks::primary_marker(&body, true).is_some())
            {
                continue;
            }
            let count = manual_count.unwrap_or_else(|| labels.lines().count());
            let mut manual: Vec<_> = labels.lines().take(count).map(str::to_owned).collect();
            ensure!(manual.len() == count, "Повреждены данные тегов");
            if crate::snippets::is_snippet(target) {
                crate::snippets::assign(&mut manual, target);
            } else if tasks::builtin(target) {
                tasks::assign(&mut manual);
            } else {
                manual.push(target.to_owned());
            }
            if tasks::builtin(target) || crate::snippets::is_snippet(target) {
                TagIndex::retag(&tx, id, &body, &labels, &manual, false)?;
            } else {
                TagIndex::new(&body, &manual).apply(&tx, id, &body)?;
            }
            changed += 1;
        }
        drop(note);
        if changed != 0 && (tasks::builtin(target) || crate::snippets::is_snippet(target)) {
            tag_icons::reconcile(&tx, None)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn delete(&mut self, id: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        let folder: Option<String> = tx.query_row(
            "DELETE FROM entries WHERE id=? RETURNING folder",
            [id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM content WHERE rowid=?", [id])?;
        tag_icons::reconcile(&tx, None)?;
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

fn append_search(
    sql: &mut String,
    args: &mut Vec<Value>,
    q: &str,
    filter: Filter,
    include_nested: bool,
) {
    append_search_in(sql, args, q, filter, include_nested, false)
}

fn append_search_in(
    sql: &mut String,
    args: &mut Vec<Value>,
    q: &str,
    filter: Filter,
    include_nested: bool,
    files: bool,
) {
    let mut words = Vec::new();
    if !filter.hidden() {
        sql.push_str(" AND s.entry_id IS NULL");
    }
    match filter {
        Filter::Archive => sql.push_str(" AND s.archived=1 AND s.trashed_at IS NULL"),
        Filter::Trash => sql.push_str(" AND s.trashed_at IS NOT NULL"),
        Filter::All => {}
        Filter::Notes => sql.push_str(" AND e.syntax IS NULL AND stash_note(c.body,c.tags)"),
        Filter::Snippets => sql.push_str(" AND e.syntax IS NOT NULL"),
        Filter::Articles => sql.push_str(" AND e.syntax IS NULL AND e.id IN (SELECT entry_id FROM saved_articles) AND stash_note(c.body,c.tags)"),
        Filter::Starred => sql.push_str(" AND e.starred=1"),
        Filter::Untagged => sql.push_str(" AND stash_untagged(c.tags)"),
    }
    for token in q.split_whitespace() {
        if let Some(tag) = token.strip_prefix('#').filter(|t| !t.is_empty()) {
            let tag = tag.to_lowercase();
            args.push(format!("\n{tag}\n").into());
            sql.push_str(" AND (instr(c.tag_keys, ?) > 0");
            if include_nested || tag == crate::snippets::ROOT {
                sql.push_str(" OR instr(c.tag_keys, ?) > 0");
                args.push(format!("\n{tag}/").into());
            }
            if files {
                sql.push_str(" OR instr(ft.tag_keys, ?) > 0");
                args.push(format!("\n{tag}\n").into());
                if include_nested {
                    sql.push_str(" OR instr(ft.tag_keys, ?) > 0");
                    args.push(format!("\n{tag}/").into());
                }
            }
            if tag == tasks::ROOT {
                // Include legacy standalone tasks and Markdown checklists.
                // Literal examples in snippets and code fences are excluded.
                sql.push_str(" OR (e.syntax IS NULL AND stash_tasks(c.body))");
            }
            sql.push(')');
        } else {
            // Do not interpret snippets or user text as FTS5 expressions.
            words.push(format!("\"{}\"*", token.replace('"', "\"\"")));
        }
    }
    if !words.is_empty() {
        sql.push_str(" AND content MATCH ?");
        args.push(words.join(" AND ").into());
    }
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

fn save_file(
    dir: &Path,
    position: usize,
    input: &Incoming,
    original: Option<&Attachment>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Attachment> {
    let name = match (original, input) {
        (Some(old), _) => old.name.clone(),
        (None, Incoming::File(src)) => src
            .file_name()
            .context("Нужно выбрать файл")?
            .to_string_lossy()
            .into_owned(),
        (None, Incoming::Png(_)) => format!("Снимок-{}.png", position + 1),
    };
    let path = copy_path(dir, position, &name);
    let mut dest = File::create_new(&path)?;
    let size = match input {
        Incoming::File(src) => {
            ensure!(src.is_file(), "Файл недоступен: {name}");
            let mut source = File::open(src)?;
            let mut written = 0;
            loop {
                ensure!(
                    !cancel.load(std::sync::atomic::Ordering::Relaxed),
                    "Сохранение отменено"
                );
                let n = io::copy(
                    &mut Read::by_ref(&mut source).take(4 * 1024 * 1024),
                    &mut dest,
                )
                .with_context(|| format!("Не удалось скопировать {name}"))?;
                if n == 0 {
                    break;
                }
                written += n;
            }
            written
        }
        Incoming::Png(bytes) => {
            dest.write_all(bytes)?;
            bytes.len() as u64
        }
    };
    if let Some(old) = original {
        ensure!(size == old.size, "Изменился размер вложения «{name}»");
    }
    dest.sync_all()?;
    Ok(Attachment {
        name,
        path,
        size,
        width_pct: original.and_then(|f| f.width_pct),
    })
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
    fn creating_schema_is_atomic_and_keeps_foreign_keys_enabled() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        // Force a conflict in the last group of indexes, after the FTS tables
        // and the initial settings rows have already been created.
        db.execute_batch("CREATE TABLE pins_by_scope(dummy INTEGER)")?;
        assert!(Store::create_schema(&mut db).is_err());
        assert!(db.is_autocommit());
        assert_eq!(
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        db.execute_batch("DROP TABLE pins_by_scope")?;
        Store::create_schema(&mut db)?;
        assert!(db.is_autocommit());
        assert!(db.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?);
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))?,
            note_syntax::VERSION
        );
        Ok(())
    }

    #[test]
    fn untagged_counts_notes_once_and_filters_before_limit() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        assert_eq!(store.catalog()?.untagged, 0);
        let first = store.insert(&Draft {
            body: "Ошибка `#код`".into(),
            starred: true,
            ..Draft::default()
        })?;
        let second = store.insert(&Draft {
            body: "Заметка".into(),
            ..Draft::default()
        })?;
        store.insert(&Draft {
            body: "Ошибка #Работа/Сеть #Проект".into(),
            starred: true,
            ..Draft::default()
        })?;
        let newest = store.insert(&Draft {
            body: "Ошибка".into(),
            tags: vec!["ручной".into()],
            ..Draft::default()
        })?;
        let c = store.catalog()?;
        assert_eq!((c.count, c.starred, c.untagged), (4, 2, 2));
        assert_eq!(
            store.search_filtered("", Filter::All, 1, true)?[0].id,
            newest
        );
        assert_eq!(
            store.search_filtered("", Filter::Starred, 10, true)?.len(),
            2
        );
        let untagged = |query, limit| store.search_filtered(query, Filter::Untagged, limit, true);
        assert_eq!(untagged("", 1)?[0].id, second);
        assert_eq!(untagged("оши", 1)?[0].id, first);
        assert!(untagged("#работа", 10)?.is_empty());
        assert!(untagged("", 0)?.is_empty());
        Ok(())
    }

    #[test]
    fn file_only_notes_without_tags_stay_searchable_by_name_and_content() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let log = root.path().join("Server.log");
        fs::write(&log, "timeout #insidefile")?;
        let mut draft = Draft {
            files: vec![Incoming::File(log)],
            ..Draft::default()
        };
        let untagged = store.insert(&draft)?;
        draft.tags.push("работа/логи".into());
        store.insert(&draft)?;
        assert_eq!(store.catalog()?.untagged, 1);
        let hits = store.search_filtered("serv time", Filter::Untagged, 5, false)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, untagged);
        assert!(hits[0].body.is_empty());
        assert_eq!(hits[0].files[0].name, "Server.log");
        Ok(())
    }

    #[test]
    fn untagged_tracks_manual_and_inline_changes_as_well_as_deletion() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let check = |store: &Store, expected| -> Result<()> {
            assert_eq!(store.catalog()?.untagged, expected);
            assert_eq!(
                store.search_filtered("", Filter::Untagged, 5, true)?.len(),
                expected
            );
            Ok(())
        };
        let mut draft = Draft {
            body: "План".into(),
            ..Draft::default()
        };
        let id = store.insert(&draft)?;
        check(&store, 1)?;
        store.set_tags(id, &["проект".into()])?;
        check(&store, 0)?;
        store.set_tags(id, &[])?;
        check(&store, 1)?;
        draft.body.push_str(" #работа");
        store.update(id, &draft)?;
        check(&store, 0)?;
        let plan = store.catalog()?.tag_delete("работа")?;
        store.apply_tag_change(&plan)?;
        check(&store, 1)?;
        store.delete(id)?;
        check(&store, 0)
    }

    #[test]
    fn tag_tree_groups_siblings_and_counts_each_entry_once_per_branch() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        for body in [
            "#Работа/Сеть/Тест #работа/сеть/Логи #РАБОТА",
            "#РАБОТА/СЕТЬ/логи #Работа/Код",
            "#работа-вчера #Запас",
        ] {
            store.insert(&Draft {
                body: body.into(),
                ..Draft::default()
            })?;
        }
        let tree = store.catalog()?;
        assert_eq!(
            tree.tags,
            [
                ("Запас".to_owned(), 1),
                ("Работа".to_owned(), 2),
                ("Работа/Код".to_owned(), 1),
                ("Работа/Сеть".to_owned(), 2),
                ("Работа/Сеть/Логи".to_owned(), 2),
                ("Работа/Сеть/Тест".to_owned(), 1),
                ("работа-вчера".to_owned(), 1),
            ]
        );
        assert!(!tree.has_children(usize::MAX));
        assert!(tree.is_parent("РАБОТА/сеть"));
        assert!(!tree.is_parent("работ"));
        for (i, (path, count)) in tree.tags.iter().enumerate() {
            assert_eq!(tree.has_children(i), matches!(i, 1 | 3));
            assert_eq!(tree.is_parent(path), tree.has_children(i));
            assert_eq!(
                store
                    .search_tags(&format!("#{path}"), false, 20, true)?
                    .len(),
                *count
            );
        }
        Ok(())
    }

    #[test]
    fn nested_search_requires_each_tag_at_a_segment_boundary() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let expected = store.insert(&Draft {
            body: "Timeout #work/api/http".into(),
            tags: vec!["Logs/Server".into()],
            starred: true,
            ..Draft::default()
        })?;
        for body in [
            "Timeout #work/api #logs",
            "Timeout #work/apix #logs",
            "Timeout #workshop/api #logs",
            "Timeout #other/work/api #logs",
            "Timeout #work/api #logs-extra",
        ] {
            store.insert(&Draft {
                body: body.into(),
                ..Draft::default()
            })?;
        }
        let q = "time #WORK/api #logs";
        assert_eq!(store.search(q, false, 20)?.len(), 1);
        assert_eq!(store.search_tags(q, false, 20, false)?.len(), 1);
        assert_eq!(store.search_tags(q, false, 20, true)?.len(), 2);
        assert_eq!(store.search_tags(q, true, 1, true)?[0].id, expected);
        assert!(store.search("#work", false, 20)?.is_empty());
        Ok(())
    }

    #[test]
    fn pathological_depth_keeps_the_full_tag_without_unbounded_expansion() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let tag = format!("{}tail", "x/".repeat(5000));
        let id = store.insert(&Draft {
            body: format!("#{tag}"),
            ..Draft::default()
        })?;
        let tree = store.catalog()?;
        assert_eq!(tree.tags.len(), crate::tags::MAX_DEPTH);
        assert_eq!(tree.tags.last().unwrap().0, tag);
        assert_eq!(store.search(&format!("#{tag}"), false, 1)?[0].id, id);
        Ok(())
    }

    #[test]
    fn add_tag_preserves_inline_sources_and_uses_full_sidebar_paths() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        store.insert(&Draft {
            body: "#Проект/Логи #Дом/Логи".into(),
            ..Draft::default()
        })?;
        let body = "Сверить #дом/логи и `#Проект/Логи`";
        let id = store.insert(&Draft {
            body: body.into(),
            tags: vec!["Первая".into()],
            ..Draft::default()
        })?;
        assert!(!store.add_tag(id, "Дом/ЛОГИ")?);
        assert!(!store.add_tag(id, "первая")?);
        assert!(store.add_tag(id, "проект/логи")?);
        assert!(!store.add_tag(id, "ПРОЕКТ/ЛОГИ")?);
        // A child does not prevent adding its implicit parent explicitly.
        assert!(store.add_tag(id, "проект")?);
        let note = store
            .search("#первая #проект/логи #проект #дом/логи", false, 1)?
            .remove(0);
        assert_eq!(note.manual_tags(), ["Первая", "Проект/Логи", "Проект"]);
        assert_eq!(note.tags, ["Первая", "Проект/Логи", "Проект", "дом/логи"]);
        assert_eq!(note.body, body);
        store.set_tags(id, &[])?;
        assert_eq!(store.search("", false, 1)?[0].tags, ["дом/логи"]);
        Ok(())
    }

    #[test]
    fn batch_tag_counts_distinct_changes_and_keeps_inline_tags_inline() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let inline = store.insert(&Draft {
            body: "Сводка #Проект/Логи".into(),
            ..Draft::default()
        })?;
        let manual = store.insert(&Draft {
            tags: vec!["проект/логи".into()],
            body: "Готово".into(),
            ..Draft::default()
        })?;
        let mixed = store.insert(&Draft {
            tags: vec!["важное".into()],
            body: "Ошибка #сервер".into(),
            ..Draft::default()
        })?;
        let fresh = store.insert(&Draft {
            body: "Новая запись".into(),
            ..Draft::default()
        })?;
        let outside = store.insert(&Draft {
            body: "Вне выделения".into(),
            ..Draft::default()
        })?;

        let ids = [inline, mixed, manual, fresh, mixed];
        assert_eq!(store.add_tag_to_entries(&ids, "ПРОЕКТ/ЛОГИ")?, 2);
        assert_eq!(store.add_tag_to_entries(&ids, "проект/логи")?, 0);
        assert_eq!(store.add_tag_to_entries(&[], "Проект/Логи")?, 0);
        let rows = store.search("#проект/логи", false, 10)?;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].manual_tags(), ["Проект/Логи"]);
        assert_eq!(rows[1].manual_tags(), ["важное", "Проект/Логи"]);
        assert_eq!(rows[1].tags, ["важное", "Проект/Логи", "сервер"]);
        assert_eq!(rows[1].body, "Ошибка #сервер");
        assert_eq!(rows[2].manual_tags(), ["проект/логи"]);
        assert!(rows[3].manual_tags().is_empty());
        assert_eq!(store.catalog()?.untagged, 1);
        assert_eq!(
            store.search_filtered("", Filter::Untagged, 1, false)?[0].id,
            outside
        );
        Ok(())
    }

    #[test]
    fn batch_tag_rolls_back_earlier_notes_when_one_disappears() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let source = store.insert(&Draft {
            body: "#Работа/Логи".into(),
            ..Draft::default()
        })?;
        let first = store.insert(&Draft {
            body: "Ответ #задача".into(),
            ..Draft::default()
        })?;
        let missing = store.insert(&Draft {
            body: "Лишнее".into(),
            ..Draft::default()
        })?;
        store.delete(missing)?;
        let before = store.catalog()?.tags;
        assert!(store
            .add_tag_to_entries(&[first, missing, source], "работа")
            .is_err());
        assert!(store.search("#работа", false, 5)?.is_empty());
        assert!(store.search("Ответ", false, 1)?[0].manual_tags().is_empty());
        assert_eq!(store.catalog()?.tags, before);
        // The same implicit parent can still be assigned after rolling back.
        assert_eq!(store.add_tag_to_entries(&[first, source], "работа")?, 2);
        assert_eq!(store.search("#работа", false, 5)?.len(), 2);
        Ok(())
    }

    #[test]
    fn batch_tag_moves_file_only_note_out_of_untagged_without_reimporting() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        store.insert(&Draft {
            body: "#Работа/Сеть".into(),
            ..Draft::default()
        })?;
        let log = root.path().join("server.log");
        fs::write(&log, "timeout")?;
        let id = store.insert(&Draft {
            files: vec![Incoming::File(log.clone())],
            starred: true,
            ..Draft::default()
        })?;
        fs::remove_file(log)?;
        let before = store
            .search_filtered("", Filter::Untagged, 1, false)?
            .remove(0);
        let other = store.insert(&Draft {
            body: "Проверить сеть".into(),
            ..Draft::default()
        })?;
        assert_eq!(store.add_tag_to_entries(&[id, other], "Работа/Сеть")?, 2);
        drop(store);

        let store = Store::open(root.path())?;
        assert_eq!(store.catalog()?.untagged, 0);
        assert_eq!(store.search("#работа/сеть", false, 3)?.len(), 3);
        let row = store
            .search("timeout server #работа/сеть", true, 1)?
            .remove(0);
        assert_eq!((row.id, row.created_at), (id, before.created_at));
        assert!(row.body.is_empty() && row.starred);
        assert_eq!(row.manual_tags(), ["Работа/Сеть"]);
        assert_eq!(row.files[0].path, before.files[0].path);
        assert_eq!(fs::read_to_string(&row.files[0].path)?, "timeout");
        Ok(())
    }

    #[test]
    fn add_tag_rejects_disappeared_rows_or_targets_without_changing_notes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let seed = store.insert(&Draft {
            body: "#Цель".into(),
            ..Draft::default()
        })?;
        let id = store.insert(&Draft {
            body: "Текст".into(),
            ..Draft::default()
        })?;
        store.delete(seed)?;
        assert!(store.add_tag(id, "Цель").is_err());
        assert!(store.catalog()?.tags.is_empty());
        store.insert(&Draft {
            body: "#Цель".into(),
            ..Draft::default()
        })?;
        assert!(store.add_tag(seed, "Цель").is_err());
        assert_eq!(store.search("#цель", false, 10)?.len(), 1);
        assert_eq!(
            store.search_filtered("", Filter::Untagged, 1, false)?[0].id,
            id
        );
        Ok(())
    }

    #[test]
    fn editing_tags_and_text_preserves_each_source_independently() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let draft = Draft {
            body: "Сводка #Дежурство, #логи #ЛОГИ".into(),
            tags: vec!["дежурство".into(), "#явный".into()],
            ..Draft::default()
        };
        let id = store.insert(&draft)?;
        let row = store.search("#дежурство #Логи", false, 1)?.remove(0);
        assert_eq!(row.body, draft.body);
        assert_eq!(row.tags, ["дежурство", "явный", "логи"]);
        assert_eq!(row.manual_tags(), ["дежурство", "явный"]);
        assert!(store.catalog()?.tags.iter().all(|(_, n)| *n == 1));

        store.set_tags(id, &["Логи".into()])?;
        let row = store.search("#дежурство #логи", false, 1)?.remove(0);
        assert_eq!(row.tags, ["Логи", "Дежурство"]);
        assert_eq!(row.manual_tags(), ["Логи"]);
        store.update(
            id,
            &Draft {
                body: "Новая сводка #База/Данные".into(),
                tags: row.manual_tags().to_owned(),
                ..Draft::default()
            },
        )?;
        assert!(store.search("#дежурство", false, 1)?.is_empty());
        assert_eq!(store.search("#база/данные #логи", false, 1)?[0].id, id);
        store.set_tags(id, &[])?;
        assert_eq!(
            store.catalog()?.tags,
            [("База".to_owned(), 1), ("База/Данные".to_owned(), 1)]
        );
        Ok(())
    }

    #[test]
    fn upgrades_legacy_tags_atomically_without_changing_notes_or_file_index() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut store = Store::open(tmp.path())?;
        let log = tmp.path().join("test.log");
        fs::write(&log, "timeout #insidefile")?;
        let id = store.insert(&Draft {
            tags: vec!["Работа".into()],
            files: vec![Incoming::File(log)],
            ..Draft::default()
        })?;
        let old = store.search("timeout", false, 1)?.remove(0);
        // Reproduce a 0.1.3 database with an unindexed hashtag in its body.
        let body = "Ошибка #сеть #работа";
        store
            .db
            .execute("UPDATE content SET body=? WHERE rowid=?", params![body, id])?;
        store.db.execute_batch(
            "ALTER TABLE entries DROP COLUMN manual_tag_count;
             CREATE TRIGGER failed_upgrade BEFORE UPDATE ON entries
             BEGIN SELECT RAISE(ABORT, 'simulated error'); END;",
        )?;
        drop(store);
        assert!(Store::open(tmp.path()).is_err());
        let db = Connection::open(tmp.path().join("stash.sqlite3"))?;
        assert!(db.prepare("SELECT manual_tag_count FROM entries").is_err());
        db.execute_batch("DROP TRIGGER failed_upgrade")?;
        drop(db);

        for _ in 0..2 {
            let store = Store::open(tmp.path())?;
            let entry = store.search("timeout #сеть #работа", false, 1)?.remove(0);
            assert_eq!(entry.manual_tags(), ["Работа"]);
            assert_eq!(entry.tags, ["Работа", "сеть"]);
            assert_eq!(entry.body, body);
            assert_eq!((entry.id, entry.created_at), (id, old.created_at));
            assert_eq!(entry.files[0].path, old.files[0].path);
            assert!(store.search("#insidefile", false, 1)?.is_empty());
        }
        Ok(())
    }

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
    fn editing_text_reuses_files_and_preserves_identity() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let log = root.path().join("Сервер.log");
        fs::write(&log, "timeout")?;
        let id = store.insert(&Draft {
            body: "Старый".into(),
            tags: vec!["работа".into()],
            files: vec![Incoming::File(log)],
            ..Draft::default()
        })?;
        store
            .db
            .execute("UPDATE entries SET created_at=123 WHERE id=?", [id])?;
        let path = store.search("", false, 1)?[0].files[0].path.clone();
        let draft = Draft {
            snippet_title: String::new(),
            body: "Новый".into(),
            tags: vec!["#логи".into()],
            starred: true,
            files: vec![Incoming::File(path.clone())],
            inline: Vec::new(),
        };
        store.update(id, &draft)?;
        drop(store);

        let store = Store::open(root.path())?;
        let row = store.search("новый #логи timeout", true, 1)?.remove(0);
        assert_eq!((row.id, row.created_at), (id, 123));
        assert_eq!(row.files[0].path, path);
        assert_eq!(row.files[0].name, "Сервер.log");
        assert!(store.search("старый", false, 1)?.is_empty());
        assert!(store.search("#работа", false, 1)?.is_empty());
        assert_eq!(store.catalog()?.count, 1);
        Ok(())
    }

    #[test]
    fn replacing_files_retains_original_names_and_rebuilds_the_index() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let id = store.insert(&Draft {
            body: "Текст".into(),
            ..Draft::default()
        })?;
        let log = root.path().join("server.log");
        fs::write(&log, "obsolete")?;
        let mut draft = Draft {
            files: vec![Incoming::File(log.clone()), Incoming::Png(vec![1, 2, 3])],
            ..Draft::default()
        };
        store.update(id, &draft)?;
        let old = store.search("obsolete", false, 1)?.remove(0);
        let new_log = root.path().join("errors.log");
        fs::write(&new_log, "timeout")?;
        draft.files = vec![
            Incoming::File(old.files[1].path.clone()),
            Incoming::File(new_log),
        ];
        store.update(id, &draft)?;
        let entry = store.search("errors timeout", false, 1)?.remove(0);
        assert_eq!(entry.files[0].name, "Снимок-2.png");
        assert_eq!(fs::read(&entry.files[0].path)?, [1, 2, 3]);
        assert!(old.files.iter().all(|f| !f.path.exists()));
        assert_eq!(fs::read_to_string(log)?, "obsolete");
        assert!(store.search("obsolete", false, 1)?.is_empty());
        assert!(store.search("server", false, 1)?.is_empty());

        draft.files.clear();
        assert!(store.update(id, &draft).is_err());
        assert!(entry.files.iter().all(|f| f.path.is_file()));
        draft.body = "Снова текст".into();
        store.update(id, &draft)?;
        assert!(store.search("timeout", false, 1)?.is_empty());
        assert!(store.search("снова", false, 1)?[0].files.is_empty());
        assert!(entry.files.iter().all(|f| !f.path.exists()));
        Ok(())
    }

    #[test]
    fn failed_edits_keep_the_previous_entry_and_all_its_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let id = store.insert(&Draft {
            body: "Исходный".into(),
            files: vec![Incoming::Png(vec![42])],
            ..Draft::default()
        })?;
        let original = store.search("", false, 1)?[0].files[0].path.clone();
        let mut draft = Draft {
            body: "Изменение".into(),
            starred: true,
            files: vec![
                Incoming::File(original.clone()),
                Incoming::File(root.path().join("missing")),
            ],
            ..Draft::default()
        };
        assert!(store.update(id, &draft).is_err());
        draft.files[1] = Incoming::Png(vec![1, 2, 3]);
        assert!(store.update(id + 1, &draft).is_err());
        store.db.execute_batch(
            "CREATE TEMP TRIGGER fail_edit BEFORE INSERT ON files
             BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )?;
        assert!(store.update(id, &draft).is_err());
        drop(store);
        let store = Store::open(root.path())?;
        let row = store.search("исходный", false, 1)?.remove(0);
        assert_eq!(row.id, id);
        assert!(!row.starred);
        assert_eq!(row.files.len(), 1);
        assert_eq!(row.files[0].path, original);
        assert_eq!(fs::read(&original)?, [42]);
        assert!(store.search("изменение", false, 1)?.is_empty());
        assert_eq!(fs::read_dir(&store.attachments)?.count(), 1);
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
