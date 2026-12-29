//! Merge by copying. Publish the new entry and archive its sources together.
//! Keep ranges into the draft instead of retaining a second copy of all texts.
use super::*;
use std::ops::Range;

pub(super) struct Source {
    id: i64,
    body: Range<usize>,
    files: Range<usize>,
    starred: bool,
}

impl Source {
    pub(super) fn archive(&self, store: &Store, draft: &Draft, files: &[Attachment]) -> Result<()> {
        let folder: Option<String> = store
            .db
            .query_row(
                "SELECT e.folder FROM entries e JOIN content c ON c.rowid=e.id
             WHERE e.id=? AND e.starred=? AND e.syntax IS NULL AND c.tags='' AND c.body=?",
                params![self.id, self.starred, &draft.body[self.body.clone()]],
                |r| r.get(0),
            )
            .context(CONFLICT)?;
        ensure!(
            store.read_files(self.id, folder.as_deref())? == files[self.files.clone()],
            CONFLICT
        );
        store
            .db
            .execute(
                "INSERT INTO shelves(entry_id,archived) VALUES(?,1)",
                [self.id],
            )
            .context(CONFLICT)?;
        Ok(())
    }
}

impl Store {
    pub fn plan_merge(&self, ids: &[i64], title: &str, tags: Vec<String>) -> Result<ImportPlan> {
        ensure!(ids.len() > 1, "Выберите хотя бы две записи");
        ensure!(
            !title.contains(['\n', '\r', '\0']),
            "Название должно занимать одну строку"
        );
        let mut draft = Draft {
            tags,
            ..Default::default()
        };
        let mut originals = Vec::new();
        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        if !title.trim().is_empty() {
            draft.body = format!("# {}", title.trim());
        }
        let mut stmt = self.db.prepare(
            "SELECT c.body,e.folder,e.starred FROM entries e JOIN content c ON c.rowid=e.id
             WHERE e.id=? AND e.syntax IS NULL AND c.tags=''
               AND e.id NOT IN (SELECT entry_id FROM shelves)",
        )?;
        for &id in ids {
            ensure!(seen.insert(id), "Запись выбрана дважды");
            let (body, folder, starred): (String, Option<String>, bool) = stmt
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .context(CONFLICT)?;
            if !draft.body.is_empty() && !body.is_empty() {
                draft.body.push_str(if sources.is_empty() {
                    "\n\n"
                } else {
                    "\n\n---\n\n"
                });
            }
            let start = draft.body.len();
            draft.body.push_str(&body);
            draft.starred |= starred;
            let file = originals.len();
            originals.extend(self.read_files(id, folder.as_deref())?);
            sources.push(Source {
                id,
                starred,
                body: start..draft.body.len(),
                files: file..originals.len(),
            });
        }
        ensure!(
            TagIndex::new(&draft.body, &draft.tags).syntax.is_none(),
            "Выберите обычные теги для объединённой заметки"
        );
        draft.files = originals
            .iter()
            .map(|f| Incoming::File(f.path.clone()))
            .collect();
        let mut import = self.plan_import(SaveTo::New, Arc::new(draft))?;
        import.plan.sources = sources;
        import.plan.originals = originals;
        Ok(import)
    }

    pub fn undo_merge(&mut self, sources: &[i64], merged: i64, now: i64) -> Result<()> {
        ensure!(
            sources.len() > 1 && !sources.contains(&merged),
            "Некорректное объединение"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO shelves(entry_id,trashed_at) VALUES (?,?)",
            (merged, now),
        )?;
        for &id in sources {
            ensure!(
                tx.execute(
                    "DELETE FROM shelves WHERE entry_id=? AND archived=1 AND trashed_at IS NULL",
                    [id]
                )? == 1,
                CONFLICT
            );
        }
        tx.commit()?;
        Ok(())
    }
}
