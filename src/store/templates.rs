//! Keep the opt-in independent of the indexed snippet text and revision history.
//! Only entry ids are persisted. Filling a template never writes to the store.
use super::*;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS snippet_templates (
            entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

impl Store {
    pub fn template_enabled(&self, id: i64) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM snippet_templates t
                JOIN entries e ON e.id=t.entry_id LEFT JOIN shelves s ON s.entry_id=e.id
                WHERE e.id=? AND e.syntax IS NOT NULL AND s.trashed_at IS NULL)",
            [id],
            |r| r.get(0),
        )?)
    }

    pub fn set_template(&self, id: i64, enabled: bool) -> Result<()> {
        if enabled {
            let count = self.db.execute(
                "INSERT OR REPLACE INTO snippet_templates(entry_id)
                 SELECT e.id FROM entries e LEFT JOIN shelves s ON s.entry_id=e.id
                 WHERE e.id=? AND e.syntax IS NOT NULL AND s.trashed_at IS NULL",
                [id],
            )?;
            ensure!(count == 1, "Сниппет больше недоступен");
        } else {
            self.db
                .execute("DELETE FROM snippet_templates WHERE entry_id=?", [id])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_opt_in_follows_only_the_original_snippet() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut draft = Draft {
            body: "{{date}}".into(),
            ..Default::default()
        };
        let note = db.insert(&draft)?;
        assert!(db.set_template(note, true).is_err());
        draft.tags.push("snippets/sql".into());
        let id = db.insert(&draft)?;
        let other = db.insert(&draft)?;
        assert!(!db.template_enabled(id)?);
        db.set_template(id, true)?;
        drop(db);
        let mut db = Store::open(dir.path())?;
        assert!(!db.template_enabled(other)?);
        let page = db.list_page("", Filter::Snippets, 10, true, None)?;
        assert_eq!(page.iter().find(|r| r.template).unwrap().id, id);
        db.set_tags(id, &[])?;
        assert!(!db.template_enabled(id)?);
        db.set_tags(id, &["snippets/text".into()])?;
        assert!(db.template_enabled(id)?);
        db.change_shelf(&[id], ShelfAction::Trash, 100)?;
        assert!(!db.template_enabled(id)?);
        assert!(db.set_template(id, true).is_err());
        db.change_shelf(&[id], ShelfAction::Restore, 101)?;
        assert!(db.template_enabled(id)?);
        db.set_template(id, false)?;
        assert!(!db.template_enabled(id)?);
        db.set_template(id, true)?;
        db.delete(id)?;
        assert_eq!(
            db.db
                .query_row("SELECT count(*) FROM snippet_templates", [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }
}
