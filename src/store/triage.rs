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
            let body: String = tx
                .query_row(
                    "SELECT body FROM content WHERE rowid=? AND tags=''
                AND rowid NOT IN (SELECT entry_id FROM shelves)",
                    [id],
                    |r| r.get(0),
                )
                .context("Запись больше не в разделе «Без тегов»")?;
            let index = TagIndex::new(&body, tags);
            if index.syntax.is_some() {
                ensure!(!body.trim().is_empty(), "У записи нет текста для сниппета");
            }
            index.apply(&tx, id, &body)?;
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
                "SELECT 1 FROM content WHERE rowid=? AND body=? AND tags=''
            AND rowid NOT IN (SELECT entry_id FROM shelves)"
            )?
            .exists(params![id, original])?,
            "Исходная запись изменилась"
        );
        let index = TagIndex::new(task, tags);
        ensure!(
            index.syntax.is_none() && !tasks::parse(id, task, tags).is_empty(),
            "Введите название задачи без тега snippets"
        );
        index.apply(&tx, id, task)?;
        tx.commit()?;
        Ok(())
    }
}
