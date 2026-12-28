//! Keep the reader's complete body separate from the bounded list previews.
//! A deep link pages from a stable sort key, without fetching intervening rows.
use super::*;
use rusqlite::OptionalExtension;

pub(super) const PREVIEW_BYTES: usize = 1024;

pub(super) enum Projection {
    Full,
    Preview { first: Option<i64> },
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
        let mut sql = String::from(
            "SELECT c.rowid AS id FROM content c JOIN entries e ON e.id=c.rowid
            LEFT JOIN shelves s ON s.entry_id=e.id WHERE 1",
        );
        let mut args = Vec::new();
        append_search(&mut sql, &mut args, query, filter, nested);
        let scope = pin_scope(query).unwrap_or_default().to_lowercase();
        let rank = self.page_rank(query, filter, id)?;
        let mut result = Vec::new();
        if rank.is_none() {
            let mut plain = sql.clone();
            let mut values = args.clone();
            plain.push_str(" AND c.rowid>?");
            values.push(id.into());
            if can_pin(query, filter) {
                plain
                    .push_str(" AND c.rowid NOT IN (SELECT entry_id FROM note_pins WHERE scope=?)");
                values.push(scope.clone().into());
            }
            plain.push_str(" ORDER BY c.rowid ASC LIMIT ?");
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
