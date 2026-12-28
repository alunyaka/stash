//! Only hidden entries have a shelf row. Trashing preserves the previous shelf.
use super::*;
use rusqlite::TransactionBehavior;

pub const TRASH_LIFETIME: i64 = 30 * 24 * 60 * 60;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShelfAction {
    Archive,
    Unarchive,
    Trash,
    Restore,
    Purge,
}

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS shelves (
            entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
            archived INTEGER NOT NULL DEFAULT 0,
            trashed_at INTEGER,
            CHECK(archived=1 OR trashed_at IS NOT NULL)
         );
         CREATE INDEX IF NOT EXISTS shelves_expiry ON shelves(trashed_at);",
    )?;
    Ok(())
}

impl Store {
    pub fn change_shelf(&mut self, ids: &[i64], action: ShelfAction, now: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut seen = HashSet::new();
        for &id in ids {
            if !seen.insert(id) {
                continue;
            }
            let n = match action {
                ShelfAction::Archive => tx.execute(
                    "INSERT OR IGNORE INTO shelves(entry_id,archived) VALUES(?,1)",
                    [id],
                )?,
                ShelfAction::Unarchive => tx.execute(
                    "DELETE FROM shelves WHERE entry_id=? AND archived=1 AND trashed_at IS NULL",
                    [id],
                )?,
                ShelfAction::Trash => tx.execute(
                    "INSERT INTO shelves(entry_id,trashed_at) VALUES(?,?)
                     ON CONFLICT(entry_id) DO UPDATE SET trashed_at=excluded.trashed_at
                     WHERE shelves.trashed_at IS NULL",
                    [id, now],
                )?,
                ShelfAction::Restore => {
                    let active = tx.execute(
                        "DELETE FROM shelves WHERE entry_id=? AND archived=0 AND trashed_at IS NOT NULL",
                        [id],
                    )?;
                    active
                        + tx.execute(
                            "UPDATE shelves SET trashed_at=NULL
                         WHERE entry_id=? AND archived=1 AND trashed_at IS NOT NULL",
                            [id],
                        )?
                }
                ShelfAction::Purge => {
                    purge(&tx, id)?;
                    1
                }
            };
            ensure!(n == 1, "Запись уже перемещена или удалена");
        }
        if action == ShelfAction::Purge {
            tag_icons::reconcile(&tx, None)?;
        }
        tx.commit()?;
        if action == ShelfAction::Purge {
            self.retry_removals()?;
        }
        Ok(())
    }

    pub fn purge_expired(&mut self, now: i64) -> Result<usize> {
        self.purge_expired_except(now, &[])
    }

    /// A draft can hold a direct reference to a file in the store until it is saved.
    pub fn purge_expired_except(&mut self, now: i64, in_use: &[&Path]) -> Result<usize> {
        let held: HashSet<_> = in_use
            .iter()
            .filter_map(|path| path.parent()?.strip_prefix(&self.attachments).ok())
            .filter_map(Path::to_str)
            .collect();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidates = tx
            .prepare(
                "SELECT s.entry_id,e.folder FROM shelves s JOIN entries e ON s.entry_id=e.id
                 WHERE s.trashed_at<=?",
            )?
            .query_map([now.saturating_sub(TRASH_LIFETIME)], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<(i64, Option<String>)>>>()?;
        let ids: Vec<_> = candidates
            .into_iter()
            .filter(|(_, folder)| !folder.as_deref().is_some_and(|name| held.contains(name)))
            .map(|(id, _)| id)
            .collect();
        for &id in &ids {
            purge(&tx, id)?;
        }
        if !ids.is_empty() {
            tag_icons::reconcile(&tx, None)?;
        }
        tx.commit()?;
        self.retry_removals()?;
        Ok(ids.len())
    }
}

fn purge(tx: &rusqlite::Transaction<'_>, id: i64) -> Result<()> {
    let folder: Option<String> = tx
        .query_row(
            "DELETE FROM entries WHERE id=? AND id IN
         (SELECT entry_id FROM shelves WHERE trashed_at IS NOT NULL) RETURNING folder",
            [id],
            |r| r.get(0),
        )
        .context("Безвозвратно удалить можно только запись из корзины")?;
    tx.execute("DELETE FROM content WHERE rowid=?", [id])?;
    if let Some(folder) = folder {
        tx.execute("INSERT INTO pending_removal(folder) VALUES(?)", [folder])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ShelfAction::*;

    #[test]
    fn archive_is_separate_and_restoration_preserves_origin() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let id = store.insert(&Draft {
            body: "- [ ] Проверить отчёт #дела/офис".into(),
            starred: true,
            ..Default::default()
        })?;
        assert_eq!(store.tasks()?.len(), 1);
        store.change_shelf(&[id], Archive, 5)?;
        assert!(store.tasks()?.is_empty());
        assert!(store.search("отч", false, 5)?.is_empty());
        assert!(store.search("", true, 5)?.is_empty());
        let c = store.catalog()?;
        assert_eq!((c.count, c.starred, c.archived, c.trashed), (0, 0, 1, 0));
        assert!(c.tags.is_empty());
        let hits = store.search_filtered("отч #дела", Filter::Archive, 1, true)?;
        assert_eq!(hits[0].id, id);
        store.change_shelf(&[id], Trash, 10)?;
        assert!(store
            .search_filtered("", Filter::Archive, 5, true)?
            .is_empty());
        assert_eq!(
            store.search_filtered("отч", Filter::Trash, 5, true)?[0].trashed_at,
            Some(10)
        );
        store.change_shelf(&[id], Restore, 15)?;
        assert_eq!(store.catalog()?.archived, 1);
        assert!(store.search("", false, 1)?.is_empty());
        store.change_shelf(&[id], Unarchive, 20)?;
        assert_eq!(store.tasks()?.len(), 1);
        assert!(store.search("отч", true, 1)?[0].starred);
        Ok(())
    }

    #[test]
    fn renaming_an_active_tag_does_not_rewrite_archived_or_trashed_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let draft = Draft {
            body: "Отчёт #офис".into(),
            ..Default::default()
        };
        let a = store.insert(&draft)?;
        let b = store.insert(&draft)?;
        let c = store.insert(&draft)?;
        store.change_shelf(&[a], ShelfAction::Archive, 1)?;
        store.change_shelf(&[b], ShelfAction::Trash, 2)?;
        let plan = store.catalog()?.tag_rename("офис", "работа")?;
        assert_eq!(store.apply_tag_change(&plan)?, 1);
        assert_eq!(store.search("#работа", false, 1)?[0].id, c);
        for (filter, id) in [(Filter::Archive, a), (Filter::Trash, b)] {
            let hits = store.search_filtered("#офис", filter, 1, true)?;
            assert_eq!(hits[0].id, id);
            assert_eq!(hits[0].body, draft.body);
        }
        Ok(())
    }

    #[test]
    fn trash_expires_once_after_thirty_days_and_keeps_restored_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let draft = Draft {
            files: vec![Incoming::Png(vec![1, 2, 3])],
            ..Default::default()
        };
        let a = store.insert(&draft)?;
        let b = store.insert(&draft)?;
        let hits = store.search("", false, 2)?;
        let path = |id| {
            hits.iter().find(|e| e.id == id).unwrap().files[0]
                .path
                .as_path()
        };
        assert!(store.change_shelf(&[a], Purge, 1).is_err());
        assert!(store.change_shelf(&[a, -1], Trash, 2).is_err());
        assert_eq!(store.catalog()?.count, 2);
        store.change_shelf(&[a, b, a], Trash, 10)?;
        drop(store);
        let mut store = Store::open(dir.path())?;
        assert_eq!(store.catalog()?.next_purge, Some(10 + TRASH_LIFETIME));
        assert!(store.change_shelf(&[a], Trash, 20).is_err());
        store.change_shelf(&[b], Restore, 50)?;
        assert_eq!(store.purge_expired(9 + TRASH_LIFETIME)?, 0);
        assert!(path(a).exists());
        assert_eq!(
            store.purge_expired_except(10 + TRASH_LIFETIME, &[path(a)])?,
            0
        );
        assert!(path(a).exists());
        assert_eq!(store.purge_expired(10 + TRASH_LIFETIME)?, 1);
        assert!(!path(a).exists());
        assert!(path(b).exists());
        assert_eq!(store.catalog()?.next_purge, None);
        assert_eq!(store.search("", false, 2)?[0].id, b);
        Ok(())
    }
}
