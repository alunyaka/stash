//! Reuse stable attachment nodes so bookmarks follow the saved bytes on
//! rename, reordering and relocation, and disappear on replacement.
use super::{Store, Target};
use crate::store::copy_path;
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{Transaction, TransactionBehavior};
use std::{collections::BTreeSet, path::Path};

impl Store {
    pub fn file_bookmarks(&self, target: Target) -> Result<BTreeSet<usize>> {
        let Target::File(id, slot) = target else {
            bail!("Выберите файл")
        };
        let mut stmt = self.db.prepare_cached(
            "SELECT b.line FROM file_bookmarks b JOIN wiki_nodes n ON b.node=n.id
             WHERE n.entry_id=? AND n.kind='file' AND n.slot=? ORDER BY b.line",
        )?;
        let rows = stmt.query_map((id, slot), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_file_bookmark(
        &self,
        target: Target,
        path: &Path,
        line: usize,
        enabled: bool,
    ) -> Result<()> {
        let Target::File(id, slot) = target else {
            bail!("Выберите файл")
        };
        ensure!(line > 0, "Номера строк начинаются с единицы");
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (folder, name): (String, String) = tx
            .query_row(
                "SELECT e.folder,f.name FROM entries e JOIN files f ON f.entry_id=e.id
             LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE e.id=? AND f.position=? AND s.trashed_at IS NULL",
                (id, slot),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("Вложение недоступно")?;
        ensure!(
            copy_path(&self.folder_path(&folder)?, slot, &name) == path,
            "Вложение изменилось"
        );
        let statement = if enabled {
            "INSERT INTO file_bookmarks(node,line) VALUES(?,?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM file_bookmarks WHERE node=? AND line=?"
        };
        tx.execute(statement, (target.node(&tx)?, line))?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming};

    #[test]
    fn marks_follow_only_the_original_attachment() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        let first = temp.path().join("a.log");
        let second = temp.path().join("b.log");
        std::fs::write(&first, "a")?;
        std::fs::write(&second, "b\nb\nb")?;
        let draft = |files| Draft {
            files,
            ..Default::default()
        };
        let id = db.insert(&draft(vec![
            Incoming::File(first),
            Incoming::File(second.clone()),
        ]))?;
        let file = |slot| Target::File(id, slot);
        let files = db.file_library("", false, None, 10)?;
        let path = &files[1].file.path;
        assert!(db.set_file_bookmark(file(0), path, 1, true).is_err());
        assert!(db.set_file_bookmark(file(1), path, 0, true).is_err());
        db.set_file_bookmark(file(1), path, 2, true)?;
        db.set_file_bookmark(file(1), path, 1, true)?;
        db.set_file_bookmark(file(1), path, 1, false)?;
        db.rename_file(id, 1, path, "next.log")?;
        drop(db);
        let mut db = Store::open(temp.path())?;
        assert_eq!(db.file_bookmarks(file(1))?, BTreeSet::from([2]));
        db.update(
            id,
            &draft(
                files
                    .into_iter()
                    .rev()
                    .map(|i| Incoming::File(i.file.path))
                    .collect(),
            ),
        )?;
        assert_eq!(db.file_bookmarks(file(0))?, BTreeSet::from([2]));
        assert!(db.file_bookmarks(file(1))?.is_empty());
        db.update(id, &draft(vec![Incoming::File(second)]))?;
        assert!(db.file_bookmarks(file(0))?.is_empty());
        Ok(())
    }
}
