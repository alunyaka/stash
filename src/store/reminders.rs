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

// Use the original @due in the identity even when several occurrences
// have passed. That also keeps the delivery mark portable across renames.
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

// After a long pause, emit just the latest elapsed occurrence. Before
// today's clock time the last elapsed date may be on a previous day.
fn last_due(task: &Task, anchor: NaiveDateTime, now: NaiveDateTime) -> Option<NaiveDateTime> {
    if task.done || anchor > now {
        return None;
    }
    let Some(repeat) = task.repeat else {
        return Some(anchor);
    };
    let through = if now.time() < anchor.time() {
        now.date().pred_opt()?
    } else {
        now.date()
    };
    Some(
        repeat
            .latest(anchor.date(), through)?
            .and_time(anchor.time()),
    )
}

fn has_last_due(tx: &Transaction<'_>) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM pragma_table_info('task_reminders') WHERE name='last_due'")?
        .exists([])?)
}

// A rename or stopping a series on an already delivered day should not
// re-alert the user. Match unchanged tasks by key and transfer only when
// the edit is unambiguous.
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
        if renamed.next().is_some() {
            return Ok(());
        }
        if old.due == new.due {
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
        } else if previous.contains("@repeat(") && has_last_due(tx)? {
            // The one-off task now uses the visible occurrence as its anchor.
            // Never carry a claim forward to a different or future deadline.
            tx.execute(
                "UPDATE OR IGNORE task_reminders SET due=?1,title_key=?2,occurrence=?3
                 WHERE entry_id=?4 AND due=?5 AND title_key=?6 AND occurrence=?7 AND last_due=?1",
                params![
                    new.due.to_string(),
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
                last_due TEXT,
                PRIMARY KEY (entry_id, due, title_key, occurrence)
             ) WITHOUT ROWID;",
        )?;
        // Old rows implicitly represent the first (one-off) occurrence.
        // Keep only one delivery mark per anchor, regardless of elapsed days.
        if !has_last_due(&tx)? {
            tx.execute_batch("ALTER TABLE task_reminders ADD COLUMN last_due TEXT")?;
        }
        let mut claim = tx.prepare(
            "INSERT INTO task_reminders(entry_id, due, title_key, occurrence, last_due)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT DO UPDATE SET last_due=excluded.last_due
             WHERE COALESCE(last_due, due) < excluded.last_due",
        )?;
        let mut messages = Vec::new();
        for (task, key) in timed(Self::read_tasks(&tx)?) {
            let Some(due) = last_due(&task, key.due, now) else {
                continue;
            };
            if claim.execute(params![
                task.entry_id,
                key.due.to_string(),
                key.title_key,
                key.occurrence,
                due.to_string()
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
    fn unchecked_repeats_notify_once_per_day_and_catch_up_only_the_latest() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let body = concat!(
            "- [ ] Статус по проекту @due(2026-12-28T16:30) @repeat(mo,we,fr) @p1\n",
            "- [x] Остановлена @due(2026-12-28T16:30) @repeat(mo,we,fr)\n",
            "- [ ] Без времени @due(2026-12-28) @repeat(mo,we,fr)"
        );
        store.insert(&Draft {
            body: body.into(),
            ..Default::default()
        })?;
        let first = "2026-12-28T16:30:00".parse::<NaiveDateTime>()?;
        let minute = chrono::TimeDelta::minutes(1);
        assert!(store.take_due_reminders(first - minute)?.is_empty());
        assert_eq!(
            store.take_due_reminders(first)?,
            ["16:30 · Статус по проекту"]
        );
        assert!(store.take_due_reminders(first + minute)?.is_empty());
        drop(store);

        let mut store = Store::open(root.path())?;
        let monday = "2027-01-11T16:30:00".parse::<NaiveDateTime>()?;
        // Until 16:30 on Monday, the last missed instance is Friday's.
        assert_eq!(
            store.take_due_reminders(monday - minute)?,
            ["08.01.2027 16:30 · Статус по проекту"]
        );
        assert_eq!(
            store.take_due_reminders(monday)?,
            ["16:30 · Статус по проекту"]
        );
        assert!(store.take_due_reminders(monday - minute)?.is_empty());
        assert_eq!(store.search("", false, 1)?[0].body, body);
        let count: i64 = store
            .db
            .query_row("SELECT count(*) FROM task_reminders", [], |row| row.get(0))?;
        assert_eq!(count, 1);

        let task = store.tasks()?.remove(0);
        let mut draft = TaskDraft::from(&task);
        draft.title = "Статус".into();
        store.edit_task(&task, &draft)?;
        assert!(store.take_due_reminders(monday + minute)?.is_empty());
        let wed = monday + chrono::TimeDelta::days(2);
        let task = store.tasks()?.remove(0);
        assert_eq!(
            store.set_task_done_on(&task, true, monday.date())?,
            Some(wed.date())
        );
        assert!(store.take_due_reminders(wed - minute)?.is_empty());
        assert_eq!(store.take_due_reminders(wed)?, ["16:30 · Статус"]);
        Ok(())
    }

    #[test]
    fn stopping_on_a_delivered_occurrence_keeps_it_silent() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        store.insert(&Draft {
            body: "- [ ] Статус @due(2026-12-28T16:30) @repeat(mo,we,fr)".into(),
            ..Default::default()
        })?;
        let last = "2026-12-30T16:30:00".parse::<NaiveDateTime>()?;
        assert_eq!(store.take_due_reminders(last)?.len(), 1);
        let task = store.tasks()?.remove(0);
        let mut draft = TaskDraft::from(&task);
        draft.repeat = None;
        draft.due = Some(last.date());
        store.edit_task(&task, &draft)?;
        assert!(store
            .take_due_reminders(last + chrono::TimeDelta::days(7))?
            .is_empty());
        Ok(())
    }

    #[test]
    fn existing_delivery_marks_upgrade_without_replaying_old_reminders() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let id = store.insert(&Draft {
            body: "- [ ] Отчёт @due(2026-04-04T09:30)".into(),
            ..Default::default()
        })?;
        store.db.execute_batch(
            "CREATE TABLE task_reminders (
                entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
                due TEXT NOT NULL, title_key INTEGER NOT NULL, occurrence INTEGER NOT NULL,
                PRIMARY KEY (entry_id, due, title_key, occurrence)
             ) WITHOUT ROWID;",
        )?;
        store.db.execute(
            "INSERT INTO task_reminders VALUES (?, ?, ?, 1)",
            params![id, now().to_string(), title_key("Отчёт")],
        )?;
        assert!(store.take_due_reminders(now())?.is_empty());
        let task = store.tasks()?.remove(0);
        let mut draft = TaskDraft::from(&task);
        draft.repeat = Some(crate::recurrence::Repeat::Weekly(127));
        store.edit_task(&task, &draft)?;
        assert!(store.take_due_reminders(now())?.is_empty());
        let tomorrow = now() + chrono::TimeDelta::days(1);
        assert_eq!(store.take_due_reminders(tomorrow)?, ["09:30 · Отчёт"]);
        assert!(store.take_due_reminders(tomorrow)?.is_empty());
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
