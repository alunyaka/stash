//! Keep the reader's complete body separate from the bounded list previews.
//! A deep link pages from a stable sort key, without fetching intervening rows.
use super::*;
use rusqlite::OptionalExtension;

pub(super) const PREVIEW_BYTES: usize = 1024;

pub(super) enum Projection {
    Full,
    Preview { first: Option<i64> },
    Notebook { first: Option<i64> },
}

/// Keep quoted source values intact when detecting, completing or moving
/// #tags. Retain the original spacing so only a moved tag is rewritten.
pub fn query_chunks(raw: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    global_search::source_ranges(raw)
        .chain(std::iter::once(raw.len()..raw.len()))
        .flat_map(move |span| {
            let before = &raw[start..span.start];
            start = span.end;
            before
                .split_inclusive(char::is_whitespace)
                .chain((!span.is_empty()).then(|| &raw[span]))
        })
}

pub fn query_tokens(raw: &str) -> impl Iterator<Item = &str> {
    query_chunks(raw)
        .map(str::trim_end)
        .filter(|s| !s.is_empty())
}

pub(super) fn init(db: &Connection) -> Result<()> {
    // Only store keys for the normally small subset of matching entries.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS starred_entries ON entries(id) WHERE starred=1;
         CREATE INDEX IF NOT EXISTS snippet_entries ON entries(id) WHERE syntax IS NOT NULL;",
    )?;
    Ok(())
}

// SQLite sometimes picks a full FTS scan over the sparse indexes even for
// empty shelves. CROSS JOIN keeps those keys first. Let MATCH choose its
// own driving index when the user has entered a full-text search.
pub(super) fn source(
    query: &str,
    filter: Filter,
    has_sources: bool,
) -> (&'static str, &'static str) {
    let tags_only = query
        .split_whitespace()
        .all(|w| w.starts_with('#') && w.len() > 1);
    if tags_only {
        if filter.hidden() {
            return (
                "s.entry_id",
                "shelves s CROSS JOIN entries e ON e.id=s.entry_id
                CROSS JOIN content c ON c.rowid=s.entry_id",
            );
        }
        // The metadata subquery supplies sorted entry IDs. Sorting again by
        // c.rowid would force SQLite to read every matching body before LIMIT.
        if has_sources || matches!(filter, Filter::Starred | Filter::Snippets) {
            return (
                "e.id",
                "entries e CROSS JOIN content c ON c.rowid=e.id
                LEFT JOIN shelves s ON s.entry_id=e.id",
            );
        }
    }
    (
        "c.rowid",
        "entries e JOIN content c ON c.rowid=e.id LEFT JOIN shelves s ON s.entry_id=e.id",
    )
}

/// Filter before sorting and LIMIT. Keep standalone attachments accessible
/// from their parent command even if the body is empty.
pub(super) fn notebook_filter(sql: &mut String, filter: Filter) {
    if !filter.hidden() {
        sql.push_str(" AND (e.syntax IS NOT NULL OR c.body='' OR stash_note(c.body,c.tags))");
    }
}

impl Entry {
    pub fn preview_body(&self) -> &str {
        &self.body[..self.body.floor_char_boundary(PREVIEW_BYTES)]
    }

    pub fn compact_body(&mut self) {
        if self.body.len() > PREVIEW_BYTES {
            let end = self.body.floor_char_boundary(PREVIEW_BYTES);
            self.body.truncate(end);
            self.body.shrink_to_fit();
            self.partial = true;
        }
    }

    pub fn has_full_body(&self) -> bool {
        !self.partial
    }
}

impl Store {
    pub fn load_body(&self, row: &mut Entry) -> Result<()> {
        if row.partial {
            row.body = self
                .db
                .prepare_cached("SELECT body FROM content WHERE rowid=?")?
                .query_row([row.id], |r| r.get(0))?;
            row.partial = false;
        }
        Ok(())
    }

    /// Tag suggestions for an existing search. Count each subtree once per
    /// matching entry without loading its body or enumerating attachments.
    pub fn matching_tags(&self, query: &str) -> Result<Vec<(String, usize)>> {
        let Ok((plain, sources)) = global_search::split_sources(query) else {
            return Ok(Vec::new());
        };
        let (key, from) = source(&plain, Filter::All, !sources.is_empty());
        let mut sql = format!("SELECT {key},c.tags FROM {from} WHERE c.tags<>''");
        let mut args = Vec::new();
        sources.append_sql(&mut sql, &mut args);
        append_search(&mut sql, &mut args, &plain, Filter::All, true);
        let mut stmt = self.db.prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut tree = tag_index::Branch::default();
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            for tag in row.get_ref(1)?.as_str()?.lines() {
                tree.add(id, tag);
            }
        }
        file_tags::matching(&self.db, query, i64::MAX, |_, _, id, labels| {
            for tag in labels.lines() {
                tree.add(id, tag);
            }
        })?;
        let mut tags = Vec::new();
        tree.flatten(&mut tags);
        Ok(tags)
    }

    pub fn notebook_page(
        &self,
        query: &str,
        filter: Filter,
        limit: usize,
        nested: bool,
        first: Option<i64>,
    ) -> Result<Vec<Entry>> {
        let mut rows = Vec::new();
        self.visit_page(
            query,
            filter,
            limit,
            nested,
            Projection::Notebook { first },
            |entry| rows.push(entry),
        )?;
        Ok(rows)
    }

    pub fn list_page(
        &self,
        query: &str,
        filter: Filter,
        limit: usize,
        nested: bool,
        first: Option<i64>,
    ) -> Result<Vec<Entry>> {
        let mut rows = vec![];
        self.visit_page(
            query,
            filter,
            limit,
            nested,
            Projection::Preview { first },
            |r| rows.push(r),
        )?;
        Ok(rows)
    }

    pub(super) fn page_rank(&self, query: &str, filter: Filter, id: i64) -> Result<Option<i64>> {
        if !can_pin(query, filter) {
            return Ok(None);
        }
        Ok(self
            .db
            .prepare_cached("SELECT rank FROM note_pins WHERE entry_id=? AND scope=?")?
            .query_row(
                (id, pin_scope(query).unwrap_or_default().to_lowercase()),
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The rows ahead of a deep link, walking the two sort keys backwards.
    /// No text or attachment data is returned, and no global OFFSET is needed.
    pub fn preceding(
        &self,
        query: &str,
        filter: Filter,
        nested: bool,
        id: i64,
        limit: usize,
    ) -> Result<Vec<i64>> {
        self.previous_ids(query, filter, nested, id, limit, false)
    }

    pub fn previous_notes(
        &self,
        query: &str,
        filter: Filter,
        nested: bool,
        id: i64,
        limit: usize,
    ) -> Result<Vec<i64>> {
        self.previous_ids(query, filter, nested, id, limit, true)
    }

    fn previous_ids(
        &self,
        query: &str,
        filter: Filter,
        nested: bool,
        id: i64,
        limit: usize,
        notes_only: bool,
    ) -> Result<Vec<i64>> {
        let Ok((plain, sources)) = global_search::split_sources(query) else {
            return Ok(Vec::new());
        };
        let query = plain.as_ref();
        let (key, from) = source(query, filter, !sources.is_empty());
        let mut sql = format!("SELECT {key} AS id FROM {from} WHERE 1");
        let mut args = Vec::new();
        sources.append_sql(&mut sql, &mut args);
        append_search(&mut sql, &mut args, query, filter, nested);
        if notes_only {
            notebook_filter(&mut sql, filter);
        }
        let scope = pin_scope(query).unwrap_or_default().to_lowercase();
        let rank = self.page_rank(query, filter, id)?;
        let mut result = Vec::new();
        if rank.is_none() {
            let mut plain = sql.clone();
            let mut values = args.clone();
            plain.push_str(&format!(" AND {key}>?"));
            values.push(id.into());
            if can_pin(query, filter) {
                plain
                    .push_str(" AND c.rowid NOT IN (SELECT entry_id FROM note_pins WHERE scope=?)");
                values.push(scope.clone().into());
            }
            plain.push_str(&format!(" ORDER BY {key} ASC LIMIT ?"));
            values.push(i64::try_from(limit)?.into());
            let mut stmt = self.db.prepare(&plain)?;
            result = stmt
                .query_map(params_from_iter(values), |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        if can_pin(query, filter) && result.len() < limit {
            let pinned = format!(
                "WITH matches AS NOT MATERIALIZED ({sql}) SELECT p.entry_id
                FROM note_pins p JOIN matches m ON m.id=p.entry_id
                WHERE p.scope=? AND (? IS NULL OR p.rank>?) ORDER BY p.rank LIMIT ?"
            );
            args.extend([
                scope.into(),
                rank.into(),
                rank.into(),
                i64::try_from(limit - result.len())?.into(),
            ]);
            let mut stmt = self.db.prepare(&pinned)?;
            for row in stmt.query_map(params_from_iter(args), |r| r.get(0))? {
                result.push(row?);
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_by_source_does_not_read_every_matching_note_body() -> Result<()> {
        use rusqlite::functions::FunctionFlags;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let root = tempfile::tempdir()?;
        let db = Store::open(root.path())?;
        db.db.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<100)
             INSERT INTO entries(id,starred) SELECT i,0 FROM n;
             INSERT INTO content(rowid,body,tags,file_text,tag_keys,snippet_title)
             SELECT id,'plan','','','','' FROM entries;
             INSERT INTO capture_sources SELECT id,'Блокнот','','' FROM entries;",
        )?;
        let reads = Arc::new(AtomicUsize::new(0));
        let count = reads.clone();
        db.db.create_scalar_function(
            "stash_note",
            2,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            move |_| {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            },
        )?;
        let rows = db.list_page("app:блокнот", Filter::Notes, 4, true, None)?;
        assert_eq!(rows.len(), 4);
        assert!(reads.load(Ordering::Relaxed) < 10);
        Ok(())
    }

    #[test]
    fn source_conditions_apply_before_pins_and_limits_in_both_directions() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let note = Draft {
            body: "План поездки #работа/отчёты".into(),
            ..Draft::default()
        };
        let source = CaptureSource {
            app: "Google Chrome".into(),
            title: "Доклад #секрет в июне".into(),
            url: "https://docs.example.org/article".into(),
        };
        let old = db.insert_captured(&note, &source)?;
        let middle = db.insert_captured(&note, &source)?;
        db.insert(&note)?;
        let new = db.insert_captured(&note, &source)?;
        let wrong = db.insert_captured(
            &note,
            &CaptureSource {
                url: "https://notexample.org/docs.example.org".into(),
                ..source
            },
        )?;
        db.set_note_pin(old, Some("работа"), true)?;
        db.set_note_pin(wrong, Some("работа"), true)?;
        let q = r#"пое #работа site:example.org APP:"google chrome" source:"доклад #секрет в""#;
        assert_eq!(pin_scope(q), Some("работа"));
        let rows = db.list_page(q, Filter::Notes, 2, true, None)?;
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [old, new]);
        assert!(rows[0].pinned && !rows[1].pinned);
        assert_eq!(db.preceding(q, Filter::Notes, true, middle, 5)?, [new, old]);
        let next = db.list_page(q, Filter::Notes, 2, true, Some(middle))?;
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].id, middle);
        assert!(db.search(q, false, 10)?.is_empty()); // exact tag
        assert!(db.search("site:example.org chrome", false, 1)?.is_empty());
        assert!(db.search("секрет", false, 1)?.is_empty());
        assert!(db.search("app:", false, 1)?.is_empty());
        db.change_shelf(&[old], ShelfAction::Archive, 1)?;
        db.change_shelf(&[middle], ShelfAction::Trash, 2)?;
        drop(db);
        let db = Store::open(root.path())?;
        for (filter, expected) in [
            (Filter::All, new),
            (Filter::Archive, old),
            (Filter::Trash, middle),
        ] {
            let rows = db.search_filtered(q, filter, 20, true)?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, expected);
        }
        db.forget_sources(new)?;
        assert!(db.search_filtered(q, Filter::All, 20, true)?.is_empty());
        Ok(())
    }

    #[test]
    fn source_paths_find_an_entry_once_even_after_original_files_disappear() -> Result<()> {
        use std::sync::{atomic::AtomicBool, Arc};
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let original = root.path().join("Личные данные");
        fs::create_dir(&original)?;
        let files = ["a.txt", "b.txt"].map(|name| {
            let path = original.join(name);
            fs::write(&path, "x").unwrap();
            Incoming::File(path)
        });
        let plan = db.plan_import(
            SaveTo::New,
            Arc::new(Draft {
                files: files.into(),
                ..Draft::default()
            }),
        )?;
        let id = plan
            .record_paths(true)
            .stage(&AtomicBool::new(false))?
            .commit(&mut db, None)?;
        fs::remove_dir_all(original)?;
        let q = r#"source:"личные ДАННЫЕ""#;
        for query in ["has:source", q] {
            let rows = db.list_page(query, Filter::All, 10, true, None)?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, id);
        }
        assert!(db.search("личные", false, 1)?.is_empty());
        assert!(db.search("source:a.txt source:b.txt", false, 1)?.is_empty());
        db.forget_file_source(id, 0)?;
        assert!(db.search("source:a.txt", false, 1)?.is_empty());
        assert_eq!(db.search(q, false, 1)?.len(), 1);
        db.forget_all_sources()?;
        assert!(db.search("has:source", false, 1)?.is_empty());
        Ok(())
    }

    #[test]
    fn empty_sparse_sections_do_not_scan_ordinary_notes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        db.db.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10000)
            INSERT INTO entries(id,starred) SELECT i,0 FROM n;
            INSERT INTO content(rowid,body,tags,file_text,tag_keys,snippet_title)
            SELECT id,'plan','','','','' FROM entries;",
        )?;
        for filter in [
            Filter::Starred,
            Filter::Snippets,
            Filter::Archive,
            Filter::Trash,
        ] {
            let (key, from) = source("", filter, false);
            let mut sql = format!("SELECT {key}, c.body FROM {from} WHERE 1");
            append_search(&mut sql, &mut Vec::new(), "", filter, true);
            let mut stmt = db
                .db
                .prepare(&format!("{sql} ORDER BY {key} DESC LIMIT 101"))?;
            assert!(!stmt.exists([])?);
            assert!(
                stmt.get_status(rusqlite::StatementStatus::VmStep) < 100,
                "{filter:?}"
            );
        }
        db.set_starred(2, true)?;
        db.set_starred(3, true)?;
        db.set_note_pin(2, None, true)?;
        db.change_shelf(&[1], ShelfAction::Archive, 1)?;
        db.change_shelf(&[4], ShelfAction::Trash, 2)?;
        for q in ["", "plan"] {
            for (filter, expected) in [
                (Filter::Starred, vec![2, 3]),
                (Filter::Archive, vec![1]),
                (Filter::Trash, vec![4]),
            ] {
                let rows = db.list_page(q, filter, 10, true, None)?;
                assert!(rows.iter().map(|r| r.id).eq(expected));
            }
        }
        Ok(())
    }
}
