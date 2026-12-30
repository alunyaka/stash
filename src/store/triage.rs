use super::*;

impl Store {
    /// Apply to the entire selection or leave every entry alone if the queue changed.
    pub fn tag_untagged(&mut self, ids: &[i64], tags: &[String]) -> Result<()> {
        ensure!(
            !ids.is_empty() && !tags.is_empty(),
            "Выберите записи и теги"
        );
        ensure!(
            tags.iter()
                .all(|tag| tag.split('/').count() <= crate::tags::MAX_DEPTH
                    && !tag.contains(char::is_whitespace)
                    && !tag.starts_with('#')
                    && tag.split('/').all(|s| !s.is_empty())),
            "Проверьте путь тега"
        );
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for &id in ids {
            let (body, labels, count): (String, String, Option<usize>) = tx
                .query_row(
                    "SELECT c.body,c.tags,e.manual_tag_count FROM content c JOIN entries e ON e.id=c.rowid
                     WHERE e.id=? AND stash_untagged(c.tags)
                     AND e.id NOT IN (SELECT entry_id FROM shelves)",
                    [id],
                    |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
                )
                .context("Запись больше не в разделе «Без тегов»")?;
            let mut manual = tasks::manual_tags(&labels, count)?;
            for tag in tags {
                if tasks::builtin(tag) {
                    tasks::assign(&mut manual);
                } else if crate::snippets::is_snippet(tag) {
                    crate::snippets::assign(&mut manual, tag);
                } else {
                    manual.push(tag.clone());
                }
            }
            if tags
                .iter()
                .any(|s| tasks::builtin(s) || crate::snippets::is_snippet(s))
            {
                TagIndex::retag(&tx, id, &body, &labels, &manual, false)?;
            } else {
                TagIndex::new(&body, &manual).apply(&tx, id, &body)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn convert_untagged_task(
        &mut self,
        id: i64,
        original: &str,
        task: &str,
        tags: &[String],
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            tx.prepare(
                "SELECT 1 FROM content WHERE rowid=? AND body=? AND stash_untagged(tags)
            AND rowid NOT IN (SELECT entry_id FROM shelves)"
            )?
            .exists(params![id, original])?,
            "Исходная запись изменилась"
        );
        let mut manual = tags.to_vec();
        ensure!(
            !manual.iter().any(|s| crate::snippets::is_snippet(s)),
            "Для задачи выберите обычный тег"
        );
        tasks::assign(&mut manual);
        let index = TagIndex::new(task, &manual);
        ensure!(
            index.syntax.is_none() && !tasks::parse(id, task, tags).is_empty(),
            "Введите название задачи без тега snippets"
        );
        index.apply(&tx, id, task)?;
        tx.commit()?;
        Ok(())
    }
}
