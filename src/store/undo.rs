//! Single-step undo for tag operations, task edits and pins. Store text only
//! once, in normal revisions. The in-memory token names a closed interval of
//! revisions, the small metadata tables, and links affected by the operation.
mod journal;
use super::*;
use rusqlite::TransactionBehavior;

const META: [(&str, &str); 3] = [
    ("note_pins", "entry_id,scope,rank"),
    ("tag_pins", "path,rank"),
    ("tag_icons", "path,builtin,custom_id"),
];
type Metadata = Vec<Vec<Vec<Value>>>;

fn metadata(db: &Connection) -> Result<Metadata> {
    META.iter()
        .map(|(table, columns)| {
            let mut stmt =
                db.prepare_cached(&format!("SELECT {columns} FROM {table} ORDER BY rowid"))?;
            let n = stmt.column_count();
            let rows = stmt.query_map([], |row| {
                (0..n).map(|i| row.get(i)).collect::<rusqlite::Result<_>>()
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .collect()
}
fn marker(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT COALESCE(max(id),0) FROM versions", [], |r| r.get(0))?)
}
fn generation(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

pub struct Change {
    from: i64,
    through: i64,
    generation: i64,
    before: Metadata,
    after: Metadata,
    removed: journal::RemovedLinks,
}

impl Store {
    pub fn reversible<T>(
        &mut self,
        apply: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(T, Option<Change>)> {
        let start = marker(&self.db)?;
        let version = generation(&self.db)?;
        let before = metadata(&self.db)?;
        journal::begin(&self.db)?;
        let result = apply(self);
        let removed = journal::finish(&self.db);
        let value = result?;
        // The operation has committed. If the optional snapshot fails, still
        // report success so the caller will refresh and won't retry the write.
        let token = (|| -> Result<_> {
            let end = marker(&self.db)?;
            let after = metadata(&self.db)?;
            let removed = removed?;
            Ok(
                (end > start || before != after || removed.files_changed()).then_some(Change {
                    from: start,
                    through: end,
                    generation: version,
                    before,
                    after,
                    removed,
                }),
            )
        })()
        .ok()
        .flatten();
        Ok((value, token))
    }

    pub fn undo_change(&mut self, change: Change) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            generation(&tx)? == change.generation
                && marker(&tx)? == change.through
                && metadata(&tx)? == change.after,
            "Данные уже изменились. Отмена недоступна."
        );
        let mut stmt = tx.prepare(
            "SELECT entry_id,min(id) FROM versions WHERE id>? AND id<=? GROUP BY entry_id",
        )?;
        let rows = stmt
            .query_map((change.from, change.through), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (entry, id) in rows {
            let (body, title, tags, count): (String, String, String, usize) = tx.query_row(
                "SELECT body,title,tags,manual_count FROM versions WHERE id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            let manual = tags
                .lines()
                .take(count)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            TagIndex::new(&body, &manual).apply(&tx, entry, &body)?;
            tx.execute(
                "UPDATE content SET snippet_title=? WHERE rowid=?",
                (title, entry),
            )?;
        }
        change.removed.restore(&tx)?;
        for (i, (table, columns)) in META.iter().enumerate() {
            if change.before[i] == change.after[i] {
                continue;
            }
            tx.execute(&format!("DELETE FROM {table}"), [])?;
            let bind = columns
                .split(',')
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            let mut insert =
                tx.prepare(&format!("INSERT INTO {table}({columns}) VALUES({bind})"))?;
            for row in &change.before[i] {
                insert.execute(params_from_iter(row))?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn undo_snippet_batch_restores_task_links_even_if_ids_were_reused() -> Result<()> {
        use super::links::Target::*;
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let note = |s: &str| Draft {
            body: s.into(),
            ..Default::default()
        };
        let a = db.insert(&note("# Список\n- [ ] Позвонить"))?;
        let b = db.insert(&note("# Ещё\n- [ ] Проверить"))?;
        let src = Note(db.insert(&note("Ссылки\n[[Позвонить]] [[Проверить]]"))?);
        let other = Note(db.insert(&note("Другое"))?);
        let first = Task(a, db.tasks()?[1].marker);
        let last = Task(b, db.tasks()?[0].marker);
        db.set_link(src, first, true)?;
        db.set_link(first, last, true)?;
        db.set_link(last, src, true)?;
        assert_eq!(db.links()?.resolve("Позвонить").unwrap().target, first);
        assert!(db
            .reversible(|db| db.add_tag_to_entries(&[a, i64::MAX], "snippets/python"))
            .is_err());
        assert!(db.links()?.manual(first, last));
        let (_, point) = db.reversible(|db| db.add_tag_to_entries(&[a, b], "snippets/python"))?;
        assert!(db.links()?.unresolved(src));
        db.record_visit(other)?;
        db.undo_change(point.unwrap())?;
        drop(db);
        let db = Store::open(root.path())?;
        let graph = db.links()?;
        assert_eq!(graph.resolve("Позвонить").unwrap().target, first);
        assert_eq!(graph.resolve("Проверить").unwrap().target, last);
        assert!(graph.manual(src, first));
        assert!(graph.manual(first, last));
        assert!(graph.manual(last, src));
        assert!(!graph.unresolved(src));
        assert_eq!(db.recent_items()?.0, vec![other]);
        Ok(())
    }

    #[test]
    fn undo_batch_preserves_inline_tags_and_rejects_later_edits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let note = |s: &str| Draft {
            body: s.into(),
            ..Default::default()
        };
        let a = db.insert(&note("A #one"))?;
        let b = db.insert(&note("B #two"))?;
        let c = db.insert(&note("C"))?;
        let (_, point) = db.reversible(|db| db.add_tag_to_entries(&[a, b, c], "one"))?;
        assert_eq!(db.search("#one", false, 10)?.len(), 3);
        db.undo_change(point.unwrap())?;
        assert_eq!(db.search("#one", false, 10)?.len(), 1);
        assert!(db.search("#two", false, 10)?[0].manual_tags().is_empty());
        let (_, point) = db.reversible(|db| db.set_tags(c, &["one".into()]))?;
        db.update(c, &note("Следующая правка"))?;
        assert!(db.undo_change(point.unwrap()).is_err());
        assert_eq!(db.search("Следующая", false, 10)?.len(), 1);
        Ok(())
    }
}
