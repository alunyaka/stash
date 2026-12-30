//! Re-read just the committed editor entry. List projections deliberately
//! truncate the text of unselected notes, and a changed tag can hide a row.
use super::*;

impl Store {
    pub fn editor_entry(&self, id: i64) -> Result<Entry> {
        let mut entry = self
            .db
            .prepare_cached(
                "SELECT e.created_at,e.starred,c.body,c.tags,e.manual_tag_count,e.syntax,
                    coalesce(c.snippet_title,''),e.folder,
                    EXISTS(SELECT 1 FROM snippet_templates WHERE entry_id=e.id)
             FROM entries e JOIN content c ON c.rowid=e.id WHERE e.id=?",
            )?
            .query_row([id], |row| {
                let tags = row
                    .get::<_, String>(3)?
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                Ok((
                    Entry {
                        id,
                        partial: false,
                        created_at: row.get(0)?,
                        starred: row.get(1)?,
                        body: row.get(2)?,
                        manual_tag_count: row.get::<_, Option<usize>>(4)?.unwrap_or(tags.len()),
                        tags,
                        syntax: row.get(5)?,
                        snippet_title: row.get(6)?,
                        template: row.get(8)?,
                        pinned: false,
                        trashed_at: None,
                        files: Vec::new(),
                    },
                    row.get::<_, Option<String>>(7)?,
                ))
            })?;
        entry.0.files = self.read_files(id, entry.1.as_deref())?;
        Ok(entry.0)
    }
}
