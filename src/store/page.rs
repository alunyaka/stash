//! Keep the reader's complete body separate from the bounded list previews.
//! A deep link pages from a stable sort key, without fetching intervening rows.
use super::*;
use rusqlite::OptionalExtension;

pub(super) const PREVIEW_BYTES: usize = 1024;

pub(super) enum Projection {
    Full,
    Preview { first: Option<i64> },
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
pub(super) fn source(query: &str, filter: Filter) -> (&'static str, &'static str) {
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
        if matches!(filter, Filter::Starred | Filter::Snippets) {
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
        let (key, from) = source(query, filter);
        let mut sql = format!("SELECT {key} AS id FROM {from} WHERE 1");
        let mut args = Vec::new();
        append_search(&mut sql, &mut args, query, filter, nested);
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
            let (key, from) = source("", filter);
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
