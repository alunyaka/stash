//! Persist delivery across restarts without duplicating Markdown in the database.
use super::{
    tasks::{self, Task},
    Store,
};
use anyhow::Result;
use chrono::NaiveDateTime;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::{HashMap, HashSet};

// A fixed FNV-1a fingerprint remains stable even if Rust's DefaultHasher changes.
// This is an identity hint, not a way of protecting the note's contents.
fn title_key(title: &str) -> i64 {
    title.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    }) as i64
}

#[derive(PartialEq, Eq, Hash)]
struct ReminderKey {
    due: NaiveDateTime,
    title_key: i64,
    occurrence: i64,
}

fn timed(tasks: Vec<Task>) -> impl Iterator<Item = (Task, ReminderKey)> {
    let mut counts = HashMap::new();
    tasks.into_iter().filter_map(move |task| {
        let due = task.due?.and_time(task.time?);
        let title_key = title_key(&task.title);
        // Offsets change when preceding text changes. Count only identical
        // siblings, including completed ones so ticking one won't renumber others.
        let occurrence = counts.entry((task.entry_id, due, title_key)).or_insert(0);
        *occurrence += 1;
        Some((
            task,
            ReminderKey {
                due,
                title_key,
                occurrence: *occurrence,
            },
        ))
    })
}

// A rename should not re-alert an overdue task. Match unchanged tasks by key,
// then transfer one unambiguous rename with unchanged time in the edit transaction.
// When several tasks are replaced at once, prefer notifying over silently losing one.
pub(super) fn transfer_claim(tx: &Transaction<'_>, id: i64, body: &str) -> Result<()> {
    if !body.contains("@due(")
        || !tx
            .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='task_reminders'")?
            .exists([])?
    {
        return Ok(());
    }
    let previous: Option<String> = tx
        .query_row(
            "SELECT body FROM content WHERE rowid=?1 AND body<>?2
         AND EXISTS (SELECT 1 FROM task_reminders WHERE entry_id=?1)",
            params![id, body],
            |row| row.get(0),
        )
        .optional()?;
    let Some(previous) = previous else {
        return Ok(());
    };
    let keys = |text: &str| {
        timed(tasks::parse(id, text, &[]))
            .map(|(_, key)| key)
            .collect::<HashSet<_>>()
    };
    let before = keys(&previous);
    let after = keys(body);
    if before.len() != after.len() {
        return Ok(());
    }
    let mut renamed = before.difference(&after).zip(after.difference(&before));
    if let Some((old, new)) = renamed.next() {
        if old.due == new.due && renamed.next().is_none() {
            tx.execute(
                "UPDATE OR IGNORE task_reminders SET title_key=?, occurrence=?
                 WHERE entry_id=? AND due=? AND title_key=? AND occurrence=?",
                params![
                    new.title_key,
                    new.occurrence,
                    id,
                    old.due.to_string(),
                    old.title_key,
                    old.occurrence
                ],
            )?;
        }
    }
    Ok(())
}

impl Store {
    /// Claim every overdue timed task in one transaction. Timestamps represent
    /// local wall time, just like the @due tokens in the note.
    pub fn take_due_reminders(&mut self, now: NaiveDateTime) -> Result<Vec<String>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS task_reminders (
                entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
                due TEXT NOT NULL,
                title_key INTEGER NOT NULL,
                occurrence INTEGER NOT NULL,
                PRIMARY KEY (entry_id, due, title_key, occurrence)
             ) WITHOUT ROWID;",
        )?;
        let mut claim = tx.prepare(
            "INSERT INTO task_reminders(entry_id, due, title_key, occurrence)
             VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )?;
        let mut messages = Vec::new();
        for (task, key) in timed(Self::read_tasks(&tx)?) {
            let due = key.due;
            if task.done
                || due > now
                || claim.execute(params![
                    task.entry_id,
                    due.to_string(),
                    key.title_key,
                    key.occurrence
                ])? == 0
            {
                continue;
            }
            let format = if due.date() == now.date() {
                "%H:%M"
            } else {
                "%d.%m.%Y %H:%M"
            };
            let title = if task.title.is_empty() {
                "Задача"
            } else {
                &task.title
            };
            messages.push((due, format!("{} · {title}", due.format(format))));
        }
        drop(claim);
        tx.commit()?;
        messages.sort_by_key(|(due, _)| *due);
        Ok(messages.into_iter().map(|(_, text)| text).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{tasks::TaskDraft, Draft};
    use chrono::{NaiveDate, NaiveTime};

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 4, 4)
            .unwrap()
            .and_hms_opt(9, 30, 0)
            .unwrap()
    }

    #[test]
    fn only_due_open_timed_tasks_are_claimed_once_across_restarts() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let id = store.insert(&Draft {
            body: concat!(
                "- [x] Закрыта @due(2026-04-04T08:00)\n",
                "- [ ] Без времени @due(2026-04-04)\n",
                "- [ ] Без даты\n",
                "- [ ] Сегодня #работа @due(2026-04-04T09:30) @p2\n",
                "- [ ] Вчера @due(2026-04-03T08:56)\n",
                "- [ ] Позже @due(2026-04-04T09:31)\n",
            )
            .into(),
            ..Default::default()
        })?;
        assert_eq!(
            store.take_due_reminders(now())?,
            ["03.04.2026 08:56 · Вчера", "09:30 · Сегодня"]
        );
        assert!(store.take_due_reminders(now())?.is_empty());
        drop(store);
        let mut store = Store::open(root.path())?;
        assert_eq!(
            store.take_due_reminders(now() + chrono::Duration::minutes(2))?,
            ["09:31 · Позже"]
        );
        store.delete(id)?;
        let count: i64 = store
            .db
            .query_row("SELECT count(*) FROM task_reminders", [], |row| row.get(0))?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[test]
    fn identical_tasks_are_distinct_and_reminders_survive_line_shifts() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let meeting = "- [ ] Встреча @due(2026-04-04T09:25)";
        let mut note = Draft {
            body: format!("{meeting}\n{meeting}\n- [ ] Отчёт @due(2026-04-04T09:25)"),
            ..Default::default()
        };
        let id = store.insert(&note)?;
        store.insert(&Draft {
            body: meeting.into(),
            ..Default::default()
        })?;
        let messages = store.take_due_reminders(now())?;
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages.iter().filter(|m| m.ends_with("Встреча")).count(),
            3
        );
        note.body = format!(
            "# Работа\n\n- [ ] Уточнить сроки\n{}",
            note.body.replacen("[ ]", "[x]", 1)
        );
        store.update(id, &note)?;
        assert!(store.take_due_reminders(now())?.is_empty());
        let task = store
            .tasks()?
            .into_iter()
            .find(|t| t.entry_id == id && t.title == "Встреча" && !t.done)
            .unwrap();
        let mut draft = TaskDraft::from(&task);
        draft.priority = 1;
        draft.tags.push("дела".into());
        store.edit_task(&task, &draft)?;
        assert!(store.take_due_reminders(now())?.is_empty());
        let task = store
            .tasks()?
            .into_iter()
            .find(|t| t.priority == 1)
            .unwrap();
        draft.time = NaiveTime::from_hms_opt(9, 28, 0);
        store.edit_task(&task, &draft)?;
        assert_eq!(store.take_due_reminders(now())?, ["09:28 · Встреча"]);
        assert!(store.take_due_reminders(now())?.is_empty());
        Ok(())
    }

    #[test]
    fn renaming_and_relocating_preserve_delivered_reminders() -> Result<()> {
        let root = tempfile::tempdir()?;
        let location = crate::location::Location::new(&root.path().join("Профиль"))?;
        let mut store = Store::open_profile(&location)?;
        let mut note = Draft {
            body: "# Работа\n\n- [ ] Сверить #отчёт @due(2026-04-04T09:30)\n- [ ] Отправить @due(2026-04-04T09:30)".into(),
            tags: vec!["команда".into()],
            ..Default::default()
        };
        let id = store.insert(&note)?;
        assert_eq!(store.take_due_reminders(now())?.len(), 2);

        note.body = note.body.replace("Сверить", "Сверить цифры");
        store.update(id, &note)?;
        assert!(store.take_due_reminders(now())?.is_empty());
        let task = store.tasks()?.remove(1);
        let mut draft = TaskDraft::from(&task);
        draft.title = "Отправить в чат".into();
        store.edit_task(&task, &draft)?;
        assert!(store.take_due_reminders(now())?.is_empty());

        let plan = store.catalog()?.tag_move("отчёт", "команда")?;
        store.apply_tag_change(&plan)?;
        let target = root.path().join("Новое хранилище");
        std::fs::create_dir(&target)?;
        store.move_to(&location, &target)?;
        drop(store);
        let mut reopened = Store::open_profile(&location)?;
        let tasks = reopened.tasks()?;
        assert_eq!(tasks[0].tags, ["команда/отчёт"]);
        assert_eq!(tasks[0].title, "Сверить цифры");
        assert_eq!(tasks[1].title, "Отправить в чат");
        assert!(reopened.take_due_reminders(now())?.is_empty());
        Ok(())
    }

    #[test]
    fn failed_batch_can_be_retried_in_full() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        assert!(store.take_due_reminders(now())?.is_empty());
        store.insert(&Draft {
            body: "- [ ] Сверить @due(2026-04-04T09:30)\n".repeat(2),
            ..Default::default()
        })?;
        store.db.execute_batch(
            "CREATE TRIGGER fail_second BEFORE INSERT ON task_reminders
             WHEN NEW.occurrence = 2 BEGIN SELECT RAISE(ABORT, 'test'); END;",
        )?;
        assert!(store.take_due_reminders(now()).is_err());
        store.db.execute_batch("DROP TRIGGER fail_second")?;
        assert_eq!(store.take_due_reminders(now())?.len(), 2);
        Ok(())
    }
}
