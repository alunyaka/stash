//! Task blocks are references to independent entries. Neither editing a
//! paragraph nor removing a block should move, duplicate or delete a task.
use super::*;
use pulldown_cmark::{Event, Parser, Tag};
use rusqlite::Transaction;
use std::ops::Range;

pub(super) fn init(db: &Connection) -> Result<()> {
    // A page can have no pictures, and forgetting its capture URL does not
    // change its type. Backfill old illustrated articles only on first open.
    let new = !db
        .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='saved_articles'")?
        .exists([])?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS saved_articles (
        entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE
    );",
    )?;
    if new {
        db.execute(
            "INSERT OR IGNORE INTO saved_articles(entry_id)
            SELECT DISTINCT a.entry_id FROM article_images a JOIN content c ON c.rowid=a.entry_id
            WHERE instr(c.body, '](stash-image:' || a.token || ')') > 0",
            [],
        )?;
    }
    Ok(())
}

pub fn marker(id: i64) -> String {
    format!("[Задача](stash-task:{id})")
}

/// Only a whole line of real Markdown is eligible. Never activate a code
/// sample, an escaped link or an external URL with a similar prefix.
pub fn id_at(body: &str, span: Range<usize>, url: &str) -> Option<i64> {
    let id = url.strip_prefix("stash-task:")?.parse::<i64>().ok()?;
    if id <= 0
        || body.get(span.clone())? != marker(id)
        || (span.start > 0 && !body[..span.start].ends_with('\n'))
        || !(span.end == body.len() || body[span.end..].starts_with(['\n', '\r']))
    {
        return None;
    }
    Some(id)
}

pub fn blocks(body: &str) -> Vec<(Range<usize>, i64)> {
    if !body.contains("](stash-task:") {
        return vec![];
    }
    Parser::new(body)
        .into_offset_iter()
        .filter_map(|(event, span)| {
            let Event::Start(Tag::Link { dest_url, .. }) = event else {
                return None;
            };
            id_at(body, span.clone(), &dest_url).map(|id| (span, id))
        })
        .collect()
}

pub fn scheduled(task: &tasks::Task, primary: bool) -> bool {
    primary
        || task.due.is_some()
        || task.deadline.is_some()
        || task.priority < 4
        || task.slot != tasks::Slot::Inbox
}

impl Store {
    pub fn insert_linked_task(&mut self, draft: &Draft, note_id: i64) -> Result<i64> {
        self.save_sync(SaveTo::LinkedTask(note_id), draft, None)
    }

    pub fn articles(&self) -> Result<HashSet<i64>> {
        let mut stmt = self.db.prepare_cached("SELECT a.entry_id FROM saved_articles a JOIN entries e ON e.id=a.entry_id WHERE e.syntax IS NULL AND a.entry_id NOT IN (SELECT entry_id FROM shelves)")?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Attach an existing task. Duplicates in a note are a no-op.
    pub fn embed_task(&mut self, parent: i64, task: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        append(&tx, parent, task)?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn append(tx: &Transaction<'_>, parent: i64, task: i64) -> Result<()> {
    ensure!(
        parent != task
            && tx
                .prepare_cached(
                    "SELECT 1 FROM entries e JOIN content c ON c.rowid=e.id
         WHERE e.id=? AND e.syntax IS NULL AND e.id NOT IN (SELECT entry_id FROM shelves)
           AND stash_tasks(c.body) AND NOT stash_note(c.body,c.tags)"
                )?
                .exists([task])?,
        "Можно вставить только самостоятельную активную задачу"
    );
    let (mut body,tags,count):(String,String,Option<usize>) = tx.query_row(
        "SELECT c.body,c.tags,e.manual_tag_count FROM entries e JOIN content c ON c.rowid=e.id
         WHERE e.id=? AND e.syntax IS NULL AND e.id NOT IN (SELECT entry_id FROM shelves) AND stash_note(c.body,c.tags)",
        [parent],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).context("Выбранная заметка недоступна. Выберите другую заметку.")?;
    if blocks(&body).iter().any(|(_, id)| *id == task) {
        return Ok(());
    }
    if !body.ends_with('\n') {
        body.push('\n');
    }
    if !body.ends_with("\n\n") {
        body.push('\n');
    }
    body.push_str(&marker(task));
    ensure!(
        blocks(&body).last().is_some_and(|(_, id)| *id == task),
        "Не удалось вставить задачу. Проверьте, закрыт ли блок кода в конце заметки."
    );
    TagIndex::new(&body, &tasks::manual_tags(&tags, count)?).apply(tx, parent, &body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::links::Target;
    use std::sync::{atomic::AtomicBool, Arc};

    fn note(text: &str) -> Draft {
        Draft {
            body: text.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn only_a_real_block_links_and_unlinking_preserves_the_task() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let a = db.insert(&note("# Встреча\n#работа\n- [ ] пункт"))?;
        let b = db.insert(&note("Обзор #релиз"))?;
        let check = db.insert(&note("- [ ] один пункт"))?;
        let t = db.insert_linked_task(
            &Draft {
                tags: vec!["tasks".into()],
                ..note("Доложить")
            },
            a,
        )?;
        let token = marker(t);
        db.embed_task(a, t)?;
        db.embed_task(b, t)?;
        assert_eq!(blocks(&db.editor_entry(a)?.body).len(), 1);
        assert_eq!(
            blocks(&format!(
                "~~~\n{token}\n~~~\n\n{token} и ещё\n\n\\{token}\n\n`{token}`"
            ))
            .len(),
            0
        );
        let mut index = LibraryIndex::default();
        let (links, mut tasks, mut catalog) = db.refresh_index(&mut index)?;
        index.agenda(&links, &mut tasks, &mut catalog);
        assert_eq!(catalog.count, 3);
        assert!(links.get(Target::Note(check)).is_some());
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].inherited_tags, ["работа", "релиз"]);
        assert_eq!(links.task_parents(t), [a, b]);
        assert_eq!(links.backlinks(Target::Task(t, 2)).len(), 2);
        assert!(db.editor_entry(t)?.tags.iter().all(|t| t == "tasks"));
        let mut edit = tasks::TaskDraft::from(&tasks[0]);
        edit.title = "Закончить".into();
        db.edit_task(&tasks[0], &edit)?;
        db.set_task_done(
            &db.tasks()?
                .into_iter()
                .find(|task| task.entry_id == t)
                .unwrap(),
            true,
        )?;
        let links = db.links()?;
        assert!(links.task_block(t).unwrap().done);
        assert_eq!(links.get(Target::Task(t, 2)).unwrap().title, "Закончить");
        db.change_shelf(&[a], ShelfAction::Archive, 100)?;
        assert_eq!(db.links()?.task_parents(t), [b]);
        db.update(b, &note("Обзор"))?;
        assert!(db.links()?.task_parents(t).is_empty());
        db.change_shelf(&[a], ShelfAction::Unarchive, 101)?;
        assert_eq!(db.links()?.task_parents(t), [a]);
        assert!(db.links()?.task_block(t).unwrap().done);
        Ok(())
    }
    #[test]
    fn notebook_pages_exclude_tasks_before_limiting_and_keep_text_only_articles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let first = db.insert(&note("Первая"))?;
        let article = db
            .plan_article(
                Arc::new(note("# Статья\nТолько текст")),
                CaptureSource {
                    url: "https://example.org".into(),
                    ..Default::default()
                },
                vec![],
            )?
            .stage(&AtomicBool::new(false))?
            .commit(&mut db, None)?;
        for _ in 0..5 {
            db.insert(&Draft {
                tags: vec!["tasks".into()],
                ..note("Задача")
            })?;
        }
        let notes = db.notebook_page("", Filter::All, 2, true, None)?;
        assert_eq!(
            notes.iter().map(|n| n.id).collect::<Vec<_>>(),
            [article, first]
        );
        assert_eq!(
            db.notebook_page("", Filter::Articles, 10, true, None)?
                .len(),
            1
        );
        assert!(db.articles()?.contains(&article));
        Ok(())
    }
}
