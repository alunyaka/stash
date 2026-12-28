use super::*;
impl Store {
    pub fn pinned_tabs(&self) -> Result<Vec<i64>> {
        let mut stmt=self.db.prepare_cached("SELECT entry_id FROM pinned_tabs WHERE entry_id NOT IN (SELECT entry_id FROM shelves) ORDER BY rank")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn pin_tab(&self, id: i64, on: bool) -> Result<()> {
        self.db.execute(
            if on {
                "INSERT OR IGNORE INTO pinned_tabs(entry_id) VALUES(?)"
            } else {
                "DELETE FROM pinned_tabs WHERE entry_id=?"
            },
            [id],
        )?;
        Ok(())
    }
}
