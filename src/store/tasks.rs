//! Markdown is the single source of truth. The date, recurrence, priority and
//! tags travel with their checkbox when a note is rearranged in the text editor.
mod primary;
pub use primary::{assign, builtin, prepare_entry, primary, unassign, ROOT};
pub(super) use primary::{prepared, primary_marker};

use super::{tag_icons, Draft, Store, TagIndex};
use crate::{recurrence::Repeat, tags};
use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use pulldown_cmark::{Event, Options, Parser};
use std::{collections::HashSet, ops::Range};

/// Undated sorting destinations and the optional evening block. A date still
/// lives in @due so older reminders and exported Markdown remain readable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Slot {
    #[default]
    Inbox,
    Anytime,
    Someday,
    Evening,
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub struct Task {
    pub entry_id: i64,
    /// Byte offset of '[' in the original UTF-8 note, not a row number.
    pub marker: usize,
    /// Includes the checkbox but not the list prefix or the line ending.
    pub source: String,
    pub note: String,
    pub title: String,
    pub tags: Vec<String>,
    pub inherited_tags: Vec<String>,
    pub done: bool,
    pub deadline: Option<NaiveDate>,
    pub slot: Slot,
    pub completed: Option<NaiveDate>,
    pub due: Option<NaiveDate>,
    pub time: Option<NaiveTime>,
    pub repeat: Option<Repeat>,
    pub priority: u8,
}

impl Task {
    pub fn metadata_range(&self) -> Option<Range<usize>> {
        metadata_range(&self.source).map(|r| self.marker + r.start..self.marker + r.end)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDraft {
    pub title: String,
    pub tags: Vec<String>,
    pub deadline: Option<NaiveDate>,
    pub slot: Slot,
    pub completed: Option<NaiveDate>,
    pub due: Option<NaiveDate>,
    pub time: Option<NaiveTime>,
    pub repeat: Option<Repeat>,
    pub priority: u8,
}

impl Default for TaskDraft {
    fn default() -> Self {
        Self {
            title: String::new(),
            tags: Vec::new(),
            deadline: None,
            completed: None,
            slot: Slot::Inbox,
            due: None,
            time: None,
            repeat: None,
            priority: 4,
        }
    }
}

impl From<&Task> for TaskDraft {
    fn from(task: &Task) -> Self {
        Self {
            title: task.title.clone(),
            tags: task.tags.clone(),
            deadline: task.deadline,
            completed: task.completed,
            slot: task.slot,
            due: task.due,
            time: task.time,
            repeat: task.repeat,
            priority: task.priority,
        }
    }
}

#[derive(Default)]
struct Suffix {
    deadline: Option<NaiveDate>,
    completed: Option<NaiveDate>,
    slot: Option<Slot>,
    range: Option<Range<usize>>,
    due: Option<NaiveDate>,
    time: Option<NaiveTime>,
    repeat: Option<Repeat>,
    priority: Option<u8>,
}

fn parse_due(value: &str) -> Option<(NaiveDate, Option<NaiveTime>)> {
    let (day, time) = if let Some((day, clock)) = value.split_once('T') {
        let time = NaiveTime::parse_from_str(clock, "%H:%M").ok()?;
        if clock != time.format("%H:%M").to_string() {
            return None;
        }
        (day, Some(time))
    } else {
        (value, None)
    };
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    (date.year() > 0 && day.len() == 10 && day == date.to_string()).then_some((date, time))
}

// Recognize only standalone tokens at the end of one checkbox line. Keep
// malformed dates, code spans, ordinary mentions and Markdown hard breaks.
fn metadata(source: &str) -> Suffix {
    let line = source.trim_end();
    let mut start = line.len();
    let mut result = Suffix::default();
    for word in line.split_whitespace().rev().take(6) {
        if let Some(value) = word.strip_prefix("@due(").and_then(|s| s.strip_suffix(')')) {
            let Some((day, time)) = parse_due(value) else {
                break;
            };
            if result.due.is_some() {
                break;
            }
            result.due = Some(day);
            result.time = time;
        } else if let Some(raw) = word
            .strip_prefix("@deadline(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let Some((date, None)) = parse_due(raw) else {
                break;
            };
            if result.deadline.replace(date).is_some() {
                return Suffix::default();
            }
        } else if let Some(raw) = word
            .strip_prefix("@done(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let Some((date, None)) = parse_due(raw) else {
                break;
            };
            if result.completed.replace(date).is_some() {
                return Suffix::default();
            }
        } else if let Some(raw) = word
            .strip_prefix("@slot(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let slot = match raw {
                "anytime" => Slot::Anytime,
                "someday" => Slot::Someday,
                "evening" => Slot::Evening,
                _ => break,
            };
            if result.slot.replace(slot).is_some() {
                return Suffix::default();
            }
        } else if let Some(raw) = word.strip_prefix("@repeat(") {
            let Some(rule) = raw.strip_suffix(')').and_then(|v| v.parse().ok()) else {
                return Suffix::default();
            };
            if result.repeat.replace(rule).is_some() {
                return Suffix::default();
            }
        } else if let [b'@', b'p', digit @ b'1'..=b'4'] = word.as_bytes() {
            if result.priority.is_some() {
                break;
            }
            result.priority = Some(digit - b'0');
        } else {
            break;
        }
        start = line[..start].trim_end().len() - word.len();
    }
    // A broken rule must stay visible for correction. In particular, never
    // silently downgrade a mismatched recurrence to a one-off reminder.
    if let Some(repeat) = result.repeat {
        if !result.due.is_some_and(|date| repeat.matches(date)) {
            return Suffix::default();
        }
    }
    result.range = (start < line.len()).then(|| {
        let before = &line[..start];
        before.strip_suffix(' ').unwrap_or(before).len()..line.len()
    });
    result
}

/// Relative to one line, beginning at the '[' of a Markdown checkbox.
pub fn metadata_range(source: &str) -> Option<Range<usize>> {
    metadata(source).range
}

/// Checkbox line byte ranges and checked states in source order. The range
/// starts at the opening bracket and excludes any trailing CR/LF.
pub fn lines(body: &str) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
    let options = Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    Parser::new_ext(body, options)
        .into_offset_iter()
        .filter_map(|(event, span)| {
            let Event::TaskListMarker(done) = event else {
                return None;
            };
            // pulldown-cmark may include spaces before the marker.
            let marker = span.end - 3;
            let end = body[span.end..]
                .find(['\r', '\n'])
                .map_or(body.len(), |n| span.end + n);
            Some((marker..end, done))
        })
}

fn distinct(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter(|s| seen.insert(s.to_lowercase()))
        .collect()
}

/// Untagged checkboxes stay local unless an old standalone item carries
/// explicit scheduling metadata.
pub fn is_note(body: &str) -> bool {
    !body.trim().is_empty() && primary_marker(body, false).is_none()
}

pub(super) fn note_with_labels(body: &str, labels: &str) -> bool {
    !body.trim().is_empty() && primary_marker(body, labels.lines().any(builtin)).is_none()
}

pub(super) fn contains_task(body: &str) -> bool {
    (body.contains("[ ]") || body.contains("[x]") || body.contains("[X]"))
        && lines(body).next().is_some()
}

/// Extract tasks in source order. Keep note-level tags separate from a
/// task's own editable tags; in particular, siblings do not share labels.
pub fn parse(entry_id: i64, body: &str, manual: &[String]) -> Vec<Task> {
    if !body.contains('[') {
        return Vec::new();
    }
    let mut lines = lines(body).peekable();
    if lines.peek().is_none() {
        return Vec::new();
    }
    let mut tasks = Vec::new();
    let mut spans = tags::occurrences(body).peekable();
    let mut common = manual.to_vec();
    let first = body.trim_start().lines().next().unwrap_or_default();
    let mut note: String = first
        .trim_start_matches('#')
        .trim()
        .chars()
        .take(120)
        .collect();
    for (range, done) in lines {
        let marker = range.start;
        if tasks.is_empty() && marker < body.len() - body.trim_start().len() + first.len() {
            note = "Отдельная задача".into();
        }
        let source = &body[range.clone()];
        let suffix = metadata(source);
        let end = marker + suffix.range.map_or(source.len(), |r| r.start);
        let mut own = Vec::new();
        let mut title = String::new();
        let mut cursor = marker + 3;
        while let Some(span) = spans.next_if(|r| r.start < end) {
            if span.start < marker {
                common.push(body[span].to_owned());
                continue;
            }
            let prefix = &body[cursor..span.start - 1];
            title.push_str(prefix);
            cursor = span.end;
            if title.ends_with(' ') && body[cursor..end].starts_with(' ') {
                cursor += 1;
            }
            own.push(
                tags::promoted_task_label(&body[span.clone()])
                    .unwrap_or_else(|| body[span].to_owned()),
            );
        }
        title.push_str(&body[cursor..end]);
        tasks.push(Task {
            entry_id,
            marker,
            source: source.to_owned(),
            note: note.clone(),
            title: title.trim().to_owned(),
            tags: distinct(own.into_iter().filter(|tag| !builtin(tag))),
            inherited_tags: Vec::new(),
            done,
            deadline: suffix.deadline,
            completed: suffix.completed,
            slot: suffix.slot.unwrap_or_default(),
            due: suffix.due,
            time: suffix.time,
            repeat: suffix.repeat,
            priority: suffix.priority.unwrap_or(4),
        });
    }
    common.extend(spans.map(|s| body[s].to_owned()));
    tags::expand_task_paths(&mut common);
    let inherited = distinct(common.into_iter().filter(|tag| !builtin(tag)));
    for task in &mut tasks {
        task.inherited_tags = inherited.clone();
    }
    tasks
}

impl TaskDraft {
    /// Serialize one checkbox, preserving the original title layout and inline tags.
    pub fn line(&self, original: Option<&Task>) -> Result<String> {
        ensure!(
            !self.title.contains(['\r', '\n']),
            "Название задачи должно занимать одну строку"
        );
        ensure!(
            !self.title.trim().is_empty() || original.is_some_and(|t| t.title.is_empty()),
            "Введите название задачи"
        );
        ensure!((1..=4).contains(&self.priority), "Недопустимый приоритет");
        if let Some(old) = original {
            if *self == Self::from(old) {
                return Ok(old.source.clone());
            }
        }
        let labels = distinct(
            self.tags
                .iter()
                .map(|t| t.trim().trim_start_matches('#'))
                .filter(|t| !builtin(t))
                .map(|t| tags::promoted_task_label(t).unwrap_or_else(|| t.to_owned()))
                .filter(|t| !t.is_empty()),
        );
        for tag in &labels {
            ensure!(
                tags::inline(&format!("#{tag}")) == [tag.as_str()],
                "Недопустимый тег #{tag}"
            );
        }
        let mut line = match original {
            Some(old) if self.title == old.title => {
                let end =
                    metadata_range(&old.source).map_or(old.source.trim_end().len(), |s| s.start);
                let text = &old.source[..end];
                if labels == old.tags {
                    text.to_owned()
                } else {
                    tags::rewrite(text, |tag| {
                        Some(
                            labels
                                .iter()
                                .find(|t| t.to_lowercase() == tag.to_lowercase())
                                .cloned()
                                .unwrap_or_default(),
                        )
                    })
                }
            }
            _ => format!(
                "{} {}",
                original.map_or("[ ]", |old| &old.source[..3]),
                self.title.trim()
            ),
        };
        if let std::borrow::Cow::Owned(rewritten) = tags::normalize_task_paths(&line, false) {
            line = rewritten;
        }
        let mut seen: HashSet<_> = tags::inline(&line)
            .iter()
            .map(|s| s.to_lowercase())
            .collect();
        for tag in labels {
            if seen.insert(tag.to_lowercase()) {
                line.push_str(" #");
                line.push_str(&tag);
            }
        }
        ensure!(
            self.due.is_some() || self.time.is_none(),
            "Сначала укажите дату"
        );
        if let Some(date) = self.due {
            ensure!((1..=9999).contains(&date.year()), "Недопустимая дата");
            line.push_str(&format!(" @due({date}"));
            if let Some(time) = self.time {
                ensure!(
                    time.second() == 0 && time.nanosecond() == 0,
                    "Укажите время в часах и минутах"
                );
                line.push_str(&format!("T{}", time.format("%H:%M")));
            }
            line.push(')');
        }
        if let Some(repeat) = self.repeat {
            ensure!(
                self.due.is_some_and(|date| repeat.matches(date)),
                "Выберите дату, которая соответствует повтору"
            );
            line.push_str(&format!(" @repeat({repeat})"));
        }
        if self.priority < 4 {
            line.push_str(&format!(" @p{}", self.priority));
        }
        if let Some(day) = self.deadline {
            ensure!(
                (1..=9999).contains(&day.year()),
                "Недопустимый крайний срок"
            );
            line.push_str(&format!(" @deadline({day})"));
        }
        if self.slot != Slot::Inbox {
            let slot = match self.slot {
                Slot::Anytime => "anytime",
                Slot::Someday => "someday",
                Slot::Evening => "evening",
                Slot::Inbox => unreachable!(),
            };
            line.push_str(&format!(" @slot({slot})"));
        }
        if let Some(day) = self.completed {
            ensure!(
                (1..=9999).contains(&day.year()),
                "Недопустимая дата выполнения"
            );
            line.push_str(&format!(" @done({day})"));
        }
        if let Some(task) = original {
            line.push_str(&task.source[task.source.trim_end().len()..]);
        }
        // A bare checkbox at EOF needs whitespace to remain a task in Markdown.
        if line.len() == 3 {
            line.push(' ');
        }
        Ok(line)
    }
}

impl Store {
    /// The task list is independent of the current note filter and page size.
    pub fn tasks(&self) -> Result<Vec<Task>> {
        Self::read_tasks(&self.db)
    }

    pub(super) fn read_tasks(db: &rusqlite::Connection) -> Result<Vec<Task>> {
        let mut stmt = db.prepare(
            "SELECT e.id,c.body,c.tags,e.manual_tag_count FROM content c
             JOIN entries e ON e.id=c.rowid
             WHERE e.syntax IS NULL AND e.id NOT IN (SELECT entry_id FROM shelves)
             AND (instr(c.body, '[ ]')>0 OR instr(c.body, '[x]')>0 OR instr(c.body, '[X]')>0)
             ORDER BY c.rowid DESC",
        )?;
        let mut rows = stmt.query([])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let labels = row.get_ref(2)?.as_str()?;
            let manual = manual_tags(labels, row.get(3)?)?;
            result.extend(parse(row.get(0)?, row.get_ref(1)?.as_str()?, &manual));
        }
        Ok(result)
    }

    pub fn create_task(&mut self, draft: &TaskDraft) -> Result<i64> {
        let body = format!("- {}", draft.line(None)?);
        ensure!(
            crate::snippets::language(&body, &[]).is_none(),
            "Для задачи выберите обычный тег вместо #snippets"
        );
        self.insert(&Draft {
            body,
            tags: vec![ROOT.into()],
            ..Draft::default()
        })
    }

    pub fn set_task_done(&mut self, task: &Task, done: bool) -> Result<()> {
        self.set_task_done_on(task, done, chrono::Local::now().date_naive())?;
        Ok(())
    }

    /// Keep a recurring item open and move just its ISO date to the next
    /// occurrence. Early completion skips the selected instance, and late
    /// completion skips missed days without creating copies of the task.
    pub fn set_task_done_on(
        &mut self,
        task: &Task,
        done: bool,
        today: NaiveDate,
    ) -> Result<Option<NaiveDate>> {
        let mut next = None;
        self.patch_task(task, None, |current, primary| {
            let mut line = current.source.clone();
            if current.done == done {
                return Ok(line);
            }
            if let (true, Some(rule), Some(day)) = (done, current.repeat, current.due) {
                let date = rule
                    .after(day.max(today))
                    .context("Не удалось определить следующую дату повтора")?;
                // The validated metadata is a suffix. Ignore literal @due
                // examples in the title and preserve spacing and token order.
                let start = line.rfind("@due(").context("Не найден срок задачи")? + "@due(".len();
                line.replace_range(start..start + 10, &date.to_string());
                // Keep the same gap between the next planned date and its
                // deadline. An absolute deadline from last week is obsolete.
                if let Some(deadline) = current.deadline {
                    let next_deadline = deadline
                        .checked_add_signed(date - day)
                        .filter(|d| d.year() <= 9999)
                        .context("Не удалось перенести крайний срок")?;
                    let start = line.rfind("@deadline(").context("Не найден крайний срок")?
                        + "@deadline(".len();
                    line.replace_range(start..start + 10, &next_deadline.to_string());
                }
                next = Some(date);
            } else {
                // The journal is for tasks only. Leave plain Markdown
                // checkboxes byte-identical apart from the tick.
                if primary || current.completed.is_some() {
                    line = TaskDraft {
                        completed: done.then_some(today),
                        ..current.into()
                    }
                    .line(Some(current))?;
                }
                line.replace_range(1..2, if done { "x" } else { " " });
            }
            Ok(line)
        })?;
        Ok(next)
    }

    pub fn edit_task(&mut self, task: &Task, draft: &TaskDraft) -> Result<()> {
        self.patch_task(task, None, |current, _| draft.line(Some(current)))
    }

    /// Descriptions own everything following the first newline. Write only
    /// the Markdown, without staging or renaming any existing attachments.
    pub fn edit_task_description(
        &mut self,
        task: &Task,
        previous: &str,
        value: &str,
    ) -> Result<()> {
        self.patch_task(task, Some((previous, value)), |current, _| {
            Ok(current.source.clone())
        })
    }

    fn patch_task(
        &mut self,
        task: &Task,
        description: Option<(&str, &str)>,
        edit: impl FnOnce(&Task, bool) -> Result<String>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (mut body, labels, count): (String, String, Option<usize>) = tx.query_row(
            "SELECT c.body,c.tags,e.manual_tag_count FROM content c JOIN entries e ON e.id=c.rowid WHERE e.id=? AND e.syntax IS NULL",
            [task.entry_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        ).context("Запись не найдена")?;
        let mut manual = manual_tags(&labels, count)?;
        let current = parse(task.entry_id, &body, &manual)
            .into_iter()
            .find(|t| t.marker == task.marker && t.source == task.source)
            .context("Задача была изменена или удалена. Откройте её заново.")?;
        let primary = primary_marker(&body, labels.lines().any(builtin)) == Some(current.marker);
        let line = edit(&current, primary)?;
        if let Some((previous, value)) = description {
            let first = body.split_once('\n');
            ensure!(
                primary && first.map_or("", |(_, s)| s) == previous,
                "Описание уже изменилось. Откройте задачу заново."
            );
            if first.is_none() && !value.is_empty() {
                body.push('\n');
            }
            body.truncate(body.find('\n').map_or(body.len(), |n| n + 1));
            body.push_str(value);
            if !manual.iter().any(|s| builtin(s)) {
                assign(&mut manual);
            }
        }
        if line != current.source || description.is_some() {
            // The task dialog edits user labels. A typed system hashtag
            // belongs to the card, even if a title rewrite removes its span.
            let typed = labels.lines().any(builtin)
                && !manual.iter().any(|s| builtin(s))
                && primary_marker(&body, true) == Some(current.marker);
            body.replace_range(current.marker..current.marker + current.source.len(), &line);
            // Removing the last scheduling token from an old single-line
            // capture must not demote that task to a local checkbox.
            if (typed
                || primary
                    && !labels.lines().any(builtin)
                    && primary_marker(&body, false).is_none())
                && !tags::inline(&body).iter().any(|s| builtin(s))
            {
                assign(&mut manual);
            }
            let index = TagIndex::new(&body, &manual);
            ensure!(
                index.syntax.is_none(),
                "Для задачи выберите обычный тег вместо #snippets"
            );
            index.apply(&tx, current.entry_id, &body)?;
            if labels != index.labels {
                tag_icons::reconcile(&tx, None)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn manual_tags(labels: &str, count: Option<usize>) -> Result<Vec<String>> {
    let n = count.unwrap_or_else(|| labels.lines().count());
    let manual: Vec<_> = labels.lines().take(n).map(str::to_owned).collect();
    ensure!(manual.len() == n, "Повреждены данные тегов");
    Ok(manual)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Incoming;
    use std::fs;

    #[test]
    fn planner_metadata_and_description_survive_journal_and_local_checklist_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let day = NaiveDate::from_ymd_opt(2026, 1, 14).unwrap();
        let draft = TaskDraft {
            title: "Статус".into(),
            due: Some(day),
            time: NaiveTime::from_hms_opt(19, 0, 0),
            deadline: day.succ_opt(),
            slot: Slot::Evening,
            priority: 2,
            ..Default::default()
        };
        let id = store.create_task(&draft)?;
        let task = store.tasks()?.remove(0);
        assert_eq!(TaskDraft::from(&task), draft);
        store.edit_task_description(&task, "", "Подготовка\n- [ ] Обновить")?;
        assert!(store
            .edit_task_description(&task, "", "Старая версия")
            .is_err());
        let item = store.tasks()?.remove(1);
        store.set_task_done_on(&item, true, day)?;
        assert!(store.editor_entry(id)?.body.ends_with("- [x] Обновить"));
        store.set_task_done_on(&task, true, day)?;
        let task = store.tasks()?.remove(0);
        assert_eq!(task.completed, Some(day));
        store.set_task_done_on(&task, false, day)?;
        assert_eq!(TaskDraft::from(&store.tasks()?[0]), draft);
        Ok(())
    }

    #[test]
    fn only_real_markers_are_indexed_and_task_tags_do_not_leak() {
        let body = concat!(
            "# Проверки\r\n\r\n",
            "Пример [ ] #общий\r\n\r\n",
            "- [ ] **Сверить** #дом/План и \x60#код\x60 @due(2028-02-29T09:05) @p1  \r\n",
            "  - [X] Готово #Работа #работа @p2 @due(2027-01-04)\r\n",
            "\r\n~~~md\r\n- [ ] Образец #образец @p1\r\n~~~\r\n",
            "\r\n> 1. [x] Согласовано #личное\r\n\r\n",
            "    - [x] Код\r\n\r\n#общий #финал"
        );
        let tasks = parse(42, body, &["мои".into(), "Общий".into()]);
        assert_eq!(tasks.len(), 3);
        let first = &tasks[0];
        assert!(!first.done);
        assert_eq!(first.title, "**Сверить** и \x60#код\x60");
        assert_eq!(first.priority, 1);
        assert_eq!(first.due, NaiveDate::from_ymd_opt(2028, 2, 29));
        assert_eq!(first.time, NaiveTime::from_hms_opt(9, 5, 0));
        assert_eq!(
            &body[first.metadata_range().unwrap()],
            " @due(2028-02-29T09:05) @p1"
        );
        assert_eq!(first.tags, ["дом/План"]);
        assert_eq!(tasks[1].tags, ["Работа"]);
        assert_eq!(tasks[1].due, NaiveDate::from_ymd_opt(2027, 1, 4));
        assert_eq!(tasks[1].time, None);
        assert_eq!(tasks[1].priority, 2);
        assert_eq!(tasks[2].tags, ["личное"]);
        assert!(tasks[1].done && tasks[2].done);
        for task in tasks {
            assert_eq!(task.note, "Проверки");
            assert_eq!(task.inherited_tags, ["мои", "Общий", "финал"]);
            assert_eq!(
                &body[task.marker..task.marker + task.source.len()],
                task.source
            );
        }
    }

    #[test]
    fn incomplete_dates_and_ordinary_tokens_remain_literal() {
        for text in [
            "mention@p1",
            "@p0",
            "@p11",
            "example @p1 in text",
            "\x60@p2\x60",
            "@due(2027-02-29)",
            "@due(2027-04-04T24:00)",
            "@due(2027-01-01T10:13:59)",
            "@due(2027-02-04T1:05)",
            "@due(2027-2-4)",
            "foo@due(2027-09-10)",
            "@repeat(mo,we,fr)",
            "@due(2026-12-28T16:30) @repeat(mo,xx)",
            "@repeat(invalid) @due(2026-12-28T16:30)",
            "@due(2026-12-28T16:30) @repeat(tu) @p1",
            "@due(2026-12-28T16:30) @repeat(mo) @repeat(we)",
        ] {
            let tasks = parse(1, &format!("- [ ] {text}"), &[]);
            assert_eq!(tasks[0].title, text);
            assert!(tasks[0].metadata_range().is_none());
        }
    }

    #[test]
    fn no_op_preserves_format_and_removing_a_suffix_preserves_an_empty_task() -> Result<()> {
        let body = "- [X] Текст #тег @p4  @due(2026-02-01)  \n- [ ] @p2";
        let tasks = parse(1, body, &[]);
        for task in &tasks {
            assert_eq!(TaskDraft::from(task).line(Some(task))?, task.source);
        }
        let line = TaskDraft::default().line(Some(&tasks[1]))?;
        assert_eq!(parse(1, &format!("- {line}"), &[]).len(), 1);
        Ok(())
    }

    #[test]
    fn toggle_and_edit_patch_only_the_current_line_and_leave_attachments_intact() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let file = root.path().join("trace.log");
        fs::write(&file, "timeout")?;
        let body = "# Проект\r\n\r\n- [ ] Сверить #дом отчёт  \r\n- [ ] Сверить #дом отчёт  \r\n";
        let id = store.insert(&Draft {
            inline: Vec::new(),
            snippet_title: String::new(),
            body: body.into(),
            tags: vec!["ручной".into()],
            starred: true,
            files: vec![Incoming::File(file.clone())],
        })?;
        let old = store.search("timeout", true, 1)?.remove(0);
        fs::remove_file(file)?;
        let task = store.tasks()?.remove(1);
        store.set_task_done(&task, true)?;
        assert!(store.set_task_done(&task, true).is_err());
        let task = store.tasks()?.remove(1);
        assert!(task.done);
        let mut draft = TaskDraft::from(&task);
        draft.due = NaiveDate::from_ymd_opt(2028, 2, 29);
        draft.time = NaiveTime::from_hms_opt(0, 0, 0);
        draft.priority = 1;
        store.edit_task(&task, &draft)?;
        let entry = store.search("timeout #дом", true, 1)?.remove(0);
        assert_eq!(entry.body, "# Проект\r\n\r\n- [ ] Сверить #дом отчёт  \r\n- [x] Сверить #дом отчёт @due(2028-02-29T00:00) @p1  \r\n");
        assert_eq!(entry.files[0].path, old.files[0].path);
        assert_eq!(entry.created_at, old.created_at);
        assert_eq!(entry.manual_tags(), ["ручной"]);
        drop(store);
        let mut store = Store::open(root.path())?;
        let task = store.tasks()?.remove(1);
        assert_eq!(TaskDraft::from(&task), draft);
        draft.title = "Подготовить отчёт".into();
        draft.tags = vec!["работа/отчёт".into()];
        draft.time = None;
        draft.due = None;
        draft.priority = 4;
        store.edit_task(&task, &draft)?;
        let task = store.tasks()?.remove(1);
        assert_eq!(TaskDraft::from(&task), draft);
        store.set_task_done(&task, false)?;
        let entry = store
            .search("timeout Подготовить #дом #работа/отчёт", true, 1)?
            .remove(0);
        assert_eq!(entry.id, id);
        assert_eq!(entry.body, "# Проект\r\n\r\n- [ ] Сверить #дом отчёт  \r\n- [ ] Подготовить отчёт #работа/отчёт  \r\n");
        assert_eq!(fs::read_to_string(&entry.files[0].path)?, "timeout");
        Ok(())
    }

    #[test]
    fn standalone_tasks_validate_time_and_are_not_limited_to_the_first_page() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let mut draft = TaskDraft {
            title: "Созвон".into(),
            time: NaiveTime::from_hms_opt(9, 5, 0),
            ..Default::default()
        };
        assert!(store.create_task(&draft).is_err());
        draft.due = NaiveDate::from_ymd_opt(2026, 1, 1);
        draft.priority = 3;
        draft.tags = vec!["Команда".into()];
        let id = store.create_task(&draft)?;
        for _ in 0..102 {
            store.insert(&Draft {
                body: "Справка".into(),
                ..Default::default()
            })?;
        }
        let task = store.tasks()?.remove(0);
        assert_eq!(task.entry_id, id);
        assert_eq!(task.note, "Отдельная задача");
        assert_eq!(
            task.source,
            "[ ] Созвон #Команда @due(2026-01-01T09:05) @p3"
        );
        assert_eq!(TaskDraft::from(&task), draft);
        for bad in [
            TaskDraft::default(),
            TaskDraft {
                priority: 0,
                ..draft.clone()
            },
            TaskDraft {
                title: "Задача\n- [ ] Другая".into(),
                ..draft.clone()
            },
            TaskDraft {
                time: NaiveTime::from_hms_opt(9, 5, 30),
                ..draft.clone()
            },
            TaskDraft {
                tags: vec!["#не тег".into()],
                ..draft.clone()
            },
        ] {
            assert!(store.edit_task(&task, &bad).is_err());
        }
        assert_eq!(TaskDraft::from(&store.tasks()?[0]), draft);
        store.delete(id)?;
        assert!(store.set_task_done(&task, true).is_err());
        assert!(store.tasks()?.is_empty());
        Ok(())
    }

    #[test]
    fn recurring_completion_moves_only_the_due_date_and_skips_missed_days() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let body = concat!(
            "# Релиз\r\n\r\n",
            "- [ ] План #работа\r\n",
            "  - [ ] Статус по проекту #команда \x60@due(2026-12-28)\x60 @p1  ",
            "@repeat(mo,we,fr) @due(2026-12-28T16:30)  \r\n",
            "- [x] Согласовано"
        );
        store.insert(&Draft {
            body: body.into(),
            ..Default::default()
        })?;
        let task = store.tasks()?.remove(1);
        assert_eq!(task.repeat, Some(Repeat::Weekly(0b10101)));
        assert_eq!(task.tags, ["команда"]);
        assert_eq!(task.priority, 1);
        assert_eq!(
            &body[task.metadata_range().unwrap()],
            " @p1  @repeat(mo,we,fr) @due(2026-12-28T16:30)"
        );
        // Checked early on Sunday, so the next occurrence is Wednesday.
        let early = "2026-12-27".parse()?;
        assert_eq!(
            store.set_task_done_on(&task, true, early)?,
            Some("2026-12-30".parse()?)
        );
        assert!(store.set_task_done_on(&task, true, early).is_err());
        let next = store.tasks()?.remove(1);
        assert!(!next.done);
        let late = "2027-01-08".parse()?;
        assert_eq!(
            store.set_task_done_on(&next, true, late)?,
            Some("2027-01-11".parse()?)
        );
        let entry = store.search("#команда", false, 1)?.remove(0);
        assert_eq!(entry.body, body.replace("2026-12-28T", "2027-01-11T"));
        assert_eq!(store.tasks()?.len(), 3);
        Ok(())
    }

    #[test]
    fn create_edit_and_stop_an_untimed_monthly_repeat() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        let mut draft = TaskDraft {
            title: "Отчёт".into(),
            repeat: Some(Repeat::Monthly(31)),
            priority: 2,
            ..Default::default()
        };
        assert!(store.create_task(&draft).is_err());
        draft.due = Some("2028-01-30".parse()?);
        assert!(store.create_task(&draft).is_err());
        let jan = "2028-01-31".parse()?;
        draft.due = Some(jan);
        store.create_task(&draft)?;
        let task = store.tasks()?.remove(0);
        assert_eq!(
            task.source,
            "[ ] Отчёт @due(2028-01-31) @repeat(monthly:31) @p2"
        );
        assert_eq!(TaskDraft::from(&task), draft);
        let feb = "2028-02-29".parse()?;
        assert_eq!(store.set_task_done_on(&task, true, jan)?, Some(feb));
        let task = store.tasks()?.remove(0);
        assert_eq!(
            store.set_task_done_on(&task, true, feb)?,
            Some("2028-03-31".parse()?)
        );
        let task = store.tasks()?.remove(0);
        draft = TaskDraft::from(&task);
        draft.repeat = None;
        store.edit_task(&task, &draft)?;
        let task = store.tasks()?.remove(0);
        assert_eq!(task.source, "[ ] Отчёт @due(2028-03-31) @p2");
        store.set_task_done(&task, true)?;
        assert!(store.tasks()?[0].done);
        Ok(())
    }

    #[test]
    fn merging_preserves_a_tag_once_per_task_and_once_in_the_parent_note() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path())?;
        store.insert(&Draft {
            body: "#новый #старый\n\n- [ ] А #старый @p1\n- [ ] Б #старый #новый @p2\n- [x] В #новый #старый\n".into(),
            ..Default::default()
        })?;
        let plan = store.catalog()?.tag_rename("старый", "новый")?;
        assert!(plan.is_merge());
        store.apply_tag_change(&plan)?;
        let entry = store.search("#новый", false, 1)?.remove(0);
        assert_eq!(
            entry.body,
            "#новый\n\n- [ ] А #новый @p1\n- [ ] Б #новый @p2\n- [x] В #новый\n"
        );
        assert_eq!(entry.tags, ["новый"]);
        for task in store.tasks()? {
            assert_eq!(task.tags, ["новый"]);
        }
        Ok(())
    }
}
