//! Merge by copying. Publish the new entry and archive its sources together.
//! Keep ranges into the draft instead of retaining a second copy of all texts.
use super::*;
use std::ops::Range;

pub(super) struct Source {
    id: i64,
    body: Range<usize>,
    // Stored only if a repeated image token required rewriting the copy.
    original_body: Option<String>,
    files: Range<usize>,
    starred: bool,
}

impl Source {
    pub(super) fn copy_tags(
        &self,
        tx: &Transaction<'_>,
        labels: &mut Vec<(usize, String)>,
    ) -> Result<()> {
        for (pos, tags) in file_tags::for_entry(tx, self.id)? {
            labels.push((self.files.start + pos, tags));
        }
        Ok(())
    }

    pub(super) fn archive(&self, store: &Store, draft: &Draft, files: &[Attachment]) -> Result<()> {
        let original = self
            .original_body
            .as_deref()
            .unwrap_or(&draft.body[self.body.clone()]);
        let folder: Option<String> = store
            .db
            .query_row(
                "SELECT e.folder FROM entries e JOIN content c ON c.rowid=e.id
             WHERE e.id=? AND e.starred=? AND e.syntax IS NULL AND stash_untagged(c.tags) AND c.body=?",
                params![self.id, self.starred, original],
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

// Independently imported pages may reuse the same token. Keep the original
// articles unchanged and rekey only the conflicting links in their copies.
fn merge_images(
    images: &mut Vec<(usize, String)>,
    seen: &mut HashSet<String>,
    offset: usize,
    incoming: Vec<(usize, String)>,
    body: &str,
) -> Result<Option<String>> {
    let mut renamed = HashMap::new();
    for (pos, mut token) in incoming {
        if !seen.insert(token.clone()) {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes)
                .ok()
                .context("Не удалось создать имя иллюстрации")?;
            let fresh = format!("{:032x}", u128::from_le_bytes(bytes));
            ensure!(
                seen.insert(fresh.clone()),
                "Повторяющийся идентификатор иллюстрации"
            );
            renamed.insert(token, fresh.clone());
            token = fresh;
        }
        images.push((offset + pos, token));
    }
    if renamed.is_empty() {
        return Ok(None);
    }
    let mut copy = body.to_owned();
    for (range, token) in article_images::markers(body) {
        if let Some(next) = renamed.get(token) {
            // Both tokens are exactly 32 ASCII bytes, so offsets stay valid.
            copy.replace_range(range.end - token.len()..range.end, next);
        }
    }
    Ok(Some(copy))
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
        let mut images = Vec::new();
        let mut tokens = HashSet::new();
        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        if !title.trim().is_empty() {
            draft.body = format!("# {}", title.trim());
        }
        let mut stmt = self.db.prepare(
            "SELECT c.body,e.folder,e.starred FROM entries e JOIN content c ON c.rowid=e.id
             WHERE e.id=? AND e.syntax IS NULL AND stash_untagged(c.tags)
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
            draft.starred |= starred;
            let file = originals.len();
            originals.extend(self.read_files(id, folder.as_deref())?);
            let rewritten = if originals.len() > file {
                merge_images(
                    &mut images,
                    &mut tokens,
                    file,
                    self.article_images(id)?,
                    &body,
                )?
            } else {
                None
            };
            draft.body.push_str(rewritten.as_deref().unwrap_or(&body));
            sources.push(Source {
                id,
                starred,
                body: start..draft.body.len(),
                original_body: rewritten.map(|_| body),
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
        import.plan.images = images;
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
