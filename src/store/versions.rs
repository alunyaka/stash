//! Text revisions live in the same transaction as the edit. Never copy or
//! resurrect attachment paths, the archive state, pins or reminder claims.
use super::Store;
use anyhow::Result;
use rusqlite::{params, Connection};

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS editor_drafts (
           slot INTEGER PRIMARY KEY,
           entry_id INTEGER REFERENCES entries ON DELETE CASCADE,
           body TEXT NOT NULL,title TEXT NOT NULL,tags TEXT NOT NULL,starred INTEGER NOT NULL
       );
       CREATE TABLE IF NOT EXISTS versions (
        id INTEGER PRIMARY KEY,
        entry_id INTEGER NOT NULL REFERENCES entries ON DELETE CASCADE,
        saved INTEGER NOT NULL DEFAULT (unixepoch()),
        body TEXT NOT NULL, title TEXT NOT NULL, tags TEXT NOT NULL, manual_count INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS versions_entry ON versions(entry_id,id);",
    )?;
    Ok(())
}

pub(super) fn remember(
    db: &Connection,
    entry: i64,
    body: &str,
    title: Option<&str>,
    tags: &str,
    manual: usize,
) -> Result<()> {
    let count = db
        .prepare_cached(
            "INSERT INTO versions(entry_id, body, title, tags, manual_count)
         SELECT e.id, c.body, coalesce(c.snippet_title,''), c.tags, coalesce(e.manual_tag_count,0)
         FROM entries e JOIN content c ON e.id=c.rowid WHERE e.id=?1 AND
         (c.body<>?2 OR (?3 IS NOT NULL AND coalesce(c.snippet_title,'')<>?3) OR
          c.tags<>?4 OR e.manual_tag_count<>?5)",
        )?
        .execute(params![entry, body, title, tags, manual])?;
    if count > 0 {
        db.prepare_cached(
            "DELETE FROM versions WHERE entry_id=?1 AND id <=
            (SELECT id FROM versions WHERE entry_id=?1 ORDER BY id DESC LIMIT 1 OFFSET 50)",
        )?
        .execute([entry])?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Version {
    pub body: String,
    pub title: String,
    pub tags: String,
}

impl Store {
    pub fn versions(&self, entry: i64) -> Result<Vec<(i64, i64)>> {
        let mut stmt = self
            .db
            .prepare("SELECT id,saved FROM versions WHERE entry_id=? ORDER BY id DESC")?;
        let rows = stmt.query_map([entry], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn version(&self, entry: i64, id: i64) -> Result<Version> {
        Ok(self.db.query_row(
            "SELECT body,title,tags,manual_count FROM versions WHERE entry_id=? AND id=?",
            (entry, id),
            |r| {
                let tags = r
                    .get::<_, String>(2)?
                    .lines()
                    .take(r.get(3)?)
                    .collect::<Vec<_>>()
                    .join(" ");
                Ok(Version {
                    body: r.get(0)?,
                    title: r.get(1)?,
                    tags,
                })
            },
        )?)
    }
}

impl Store {
    pub fn checkpoint(&self, slot: i64, draft: &super::Draft, tags: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO editor_drafts(slot,entry_id,body,title,tags,starred)
            VALUES(?1,NULLIF(?1,0),?2,?3,?4,?5) ON CONFLICT(slot) DO UPDATE SET
            body=excluded.body,title=excluded.title,tags=excluded.tags,starred=excluded.starred",
            params![slot, draft.body, draft.snippet_title, tags, draft.starred],
        )?;
        Ok(())
    }

    pub fn checkpoint_text(&self, slot: i64) -> Result<Option<(Version, bool)>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .db
            .query_row(
                "SELECT body,title,tags,starred FROM editor_drafts WHERE slot=?",
                [slot],
                |r| {
                    Ok((
                        Version {
                            body: r.get(0)?,
                            title: r.get(1)?,
                            tags: r.get(2)?,
                        },
                        r.get(3)?,
                    ))
                },
            )
            .optional()?)
    }

    pub fn forget_checkpoint(&self, slot: i64) -> Result<()> {
        self.db
            .execute("DELETE FROM editor_drafts WHERE slot=?", [slot])?;
        Ok(())
    }

    pub fn interrupted_edit(&self) -> Result<Option<i64>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .db
            .query_row(
                "SELECT entry_id FROM editor_drafts WHERE entry_id IS NOT NULL AND
            entry_id NOT IN (SELECT entry_id FROM shelves) LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, ShelfAction};
    #[test]
    fn version_retention_and_delete() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let mut draft = Draft {
            body: "Старая #авто".into(),
            tags: vec!["ручной".into()],
            ..Default::default()
        };
        let id = db.insert(&draft)?;
        db.update(id, &draft)?;
        assert!(db.versions(id)?.is_empty());
        draft.body = "Следующая".into();
        db.update(id, &draft)?;
        let first = db.version(id, db.versions(id)?[0].0)?;
        assert_eq!(first.tags, "ручной");
        assert_eq!(first.body, "Старая #авто");
        for i in 0..52 {
            draft.body = format!("правка {i}");
            db.update(id, &draft)?;
        }
        let versions = db.versions(id)?;
        assert_eq!(versions.len(), 50);
        assert_eq!(db.version(id, versions[0].0)?.body, "правка 50");
        db.change_shelf(&[id], ShelfAction::Trash, 2)?;
        assert_eq!(db.versions(id)?.len(), 50);
        db.change_shelf(&[id], ShelfAction::Purge, 3)?;
        assert!(db.versions(id)?.is_empty());
        Ok(())
    }
}
