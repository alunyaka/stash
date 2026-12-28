//! History stores only node IDs. The same relocation rules apply to recent
//! items, pinned tabs, line bookmarks and wiki links.
use super::{bindings::nodes, Store, Target};
use anyhow::Result;

impl Store {
    pub fn record_visit(&self, target: Target) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if !tx.query_row("SELECT enabled FROM visit_settings WHERE id=1", [], |row| {
            row.get::<_, bool>(0)
        })? {
            return Ok(());
        }
        target.check(&tx)?;
        let node = target.node(&tx)?;
        tx.execute(
            "INSERT OR REPLACE INTO recent_items(node) VALUES(?)",
            [node],
        )?;
        tx.execute("DELETE FROM recent_items WHERE id<=(SELECT id FROM recent_items ORDER BY id DESC LIMIT 1 OFFSET 40)",[])?;
        tx.commit()?;
        Ok(())
    }
    pub fn recent_items(&self) -> Result<(Vec<Target>, bool)> {
        let tx = self.db.unchecked_transaction()?;
        let active = nodes(&tx)?;
        let enabled = tx.query_row("SELECT enabled FROM visit_settings WHERE id=1", [], |r| {
            r.get(0)
        })?;
        let mut stmt = tx.prepare("SELECT node FROM recent_items ORDER BY id DESC")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((
            ids.iter()
                .filter_map(|id| active.get(id).copied())
                .collect(),
            enabled,
        ))
    }
    pub fn clear_visits(&self, enabled: bool) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM recent_items", [])?;
        tx.execute("UPDATE visit_settings SET enabled=? WHERE id=1", [enabled])?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, ShelfAction};
    #[test]
    fn visits_follow_renames_hide_shelves_and_respect_opt_out() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let note = |body: &str| Draft {
            body: body.into(),
            ..Default::default()
        };
        let id = db.insert(&note("Обзор"))?;
        let t = Target::Note(id);
        db.record_visit(t)?;
        db.record_visit(t)?;
        db.update(id, &note("Обзор 2"))?;
        assert_eq!(db.recent_items()?.0, vec![t]);
        db.change_shelf(&[id], ShelfAction::Archive, 1)?;
        assert!(db.recent_items()?.0.is_empty());
        db.change_shelf(&[id], ShelfAction::Unarchive, 2)?;
        db.clear_visits(false)?;
        db.record_visit(t)?;
        assert_eq!(db.recent_items()?, (vec![], false));
        Ok(())
    }
}
