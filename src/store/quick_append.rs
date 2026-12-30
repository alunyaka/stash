//! A quick capture appends to the latest committed note. Never write back a
//! snapshot taken when the user opened the picker or first selected the note.
use super::*;
use rusqlite::Transaction;

fn notes(fields: &str, query: &str) -> (String, Vec<Value>) {
    let mut sql = format!(
        "SELECT {fields} FROM entries e JOIN content c ON c.rowid=e.id
         LEFT JOIN shelves s ON s.entry_id=e.id WHERE 1"
    );
    let mut args = Vec::new();
    // A quick capture can also extend a task description. Exclude bare
    // attachments and snippets, which must remain literal.
    sql.push_str(" AND e.syntax IS NULL AND (stash_note(c.body,c.tags) OR stash_tasks(c.body))");
    append_search(&mut sql, &mut args, query, Filter::All, true);
    (sql, args)
}

impl Store {
    /// Only a bounded excerpt is needed to identify a destination. Do not
    /// deserialize note bodies or attachment lists while typing in the picker.
    pub fn quick_targets(
        &self,
        query: &str,
        id: Option<i64>,
        limit: usize,
    ) -> Result<Vec<(i64, String, i64)>> {
        self.destinations(query, id, limit, false)
    }

    pub fn task_destinations(
        &self,
        query: &str,
        id: Option<i64>,
        limit: usize,
    ) -> Result<Vec<(i64, String, i64)>> {
        self.destinations(query, id, limit, true)
    }

    fn destinations(
        &self,
        query: &str,
        id: Option<i64>,
        limit: usize,
        only_notes: bool,
    ) -> Result<Vec<(i64, String, i64)>> {
        let (mut sql, mut args) = notes("e.id,substr(c.body,1,200),e.created_at", query);
        if only_notes {
            sql.push_str(" AND stash_note(c.body,c.tags)");
        }
        if let Some(id) = id {
            sql.push_str(" AND e.id=?");
            args.push(id.into());
        }
        sql.push_str(" ORDER BY c.rowid DESC LIMIT ?");
        args.push(i64::try_from(limit)?.into());
        let mut statement = self.db.prepare_cached(&sql)?;
        let rows = statement.query_map(params_from_iter(args), |row| {
            let text: String = row.get(1)?;
            let first = text
                .trim()
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches('#')
                .trim();
            let title = if first.is_empty() {
                "Без названия".to_owned()
            } else if tasks::contains_task(first) {
                tasks::parse(0, first, &[])
                    .into_iter()
                    .next()
                    .map(|task| task.title)
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| first.to_owned())
            } else {
                first.to_owned()
            };
            Ok((row.get(0)?, title, row.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn append_quick(&mut self, id: i64, addition: &Draft) -> Result<()> {
        self.save_sync(SaveTo::Append(id), addition, None)
            .map(|_| ())
    }
}

pub(super) fn append_text(tx: &Transaction<'_>, id: i64, addition: &Draft) -> Result<()> {
    let (mut sql, mut args) = notes("c.body,c.tags,e.manual_tag_count", "");
    sql.push_str(" AND e.id=?");
    args.push(id.into());
    let (mut body, labels, count): (String, String, Option<usize>) = tx
        .query_row(&sql, params_from_iter(args), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .context("Эта заметка больше недоступна. Выберите другую или создайте новую.")?;
    ensure!(
        crate::snippets::language(&addition.body, &addition.tags).is_none(),
        "Сниппет нужно сохранить отдельно"
    );
    let mut manual = tasks::manual_tags(&labels, count)?;
    // Legacy quick tasks infer their type from the only line. Persist the
    // implicit label before adding a second line, even from another window.
    if tasks::primary_marker(&body, labels.lines().any(tasks::builtin)).is_some()
        && !manual.iter().any(|s| tasks::builtin(s))
    {
        tasks::assign(&mut manual);
    }
    if !addition.body.is_empty() {
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str(&tasks::prepared(&addition.body, &addition.tags));
    }
    // An appended checkbox is a child, not a type change for its parent.
    manual.extend(addition.tags.iter().filter(|t| !tasks::builtin(t)).cloned());
    let index = TagIndex::new(&body, &manual);
    ensure!(index.syntax.is_none(), "Сниппет нужно сохранить отдельно");
    index.apply(tx, id, &body)?;
    if addition.starred {
        tx.execute("UPDATE entries SET starred=1 WHERE id=?", [id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(body: &str) -> Draft {
        Draft {
            body: body.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn picker_and_append_accept_only_active_notes_and_tasks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let id = store.insert(&note("# Дневник\nСписок #проект/июнь\n- [ ] Перезвонить"))?;
        let task = store.insert(&Draft {
            tags: vec!["tasks".into()],
            ..note("- [ ] Купить хлеб")
        })?;
        let snippet = store.insert(&note("print(1) #snippets/python"))?;
        let archived = store.insert(&note("Старый проект"))?;
        store.change_shelf(&[archived], ShelfAction::Archive, 1)?;
        let trashed = store.insert(&note("Удалённый проект"))?;
        store.change_shelf(&[trashed], ShelfAction::Trash, 2)?;
        assert_eq!(store.quick_targets("", None, 10)?.len(), 2);
        assert_eq!(store.quick_targets("", Some(task), 1)?[0].1, "Купить хлеб");
        let targets = store.quick_targets("спис #проект", None, 10)?;
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].0, id);
        assert_eq!(targets[0].1, "Дневник");
        for blocked in [snippet, archived, trashed, 123456] {
            assert!(store.append_quick(blocked, &note("Новый текст")).is_err());
        }
        assert!(store.append_quick(id, &note("#snippets")).is_err());
        let mut other = Store::open(dir.path())?;
        other.update(id, &note("Изменено после выбора\n"))?;
        store.append_quick(id, &note("  Приложение\n"))?;
        assert_eq!(
            store.quick_targets("", Some(id), 1)?[0].1,
            "Изменено после выбора"
        );
        assert_eq!(
            store.search("приложение", false, 1)?[0].body,
            "Изменено после выбора\n  Приложение\n"
        );
        other.change_shelf(&[id], ShelfAction::Archive, 3)?;
        assert!(store.append_quick(id, &note("Отказ")).is_err());
        Ok(())
    }

    #[test]
    fn append_to_old_single_checkbox_keeps_one_task_and_ignores_literal_tags() -> Result<()> {
        use crate::store::links::Target;
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let first = "- [x] Купить хлеб @due(2028-02-01T10:15) @p2";
        let id = store.insert(&note(first))?;
        let src = Target::Note(store.insert(&note("Источник"))?);
        let task = Target::Task(id, 2);
        store.set_link(src, task, true)?;
        let file = dir.path().join("#tasks.log");
        fs::write(&file, "#tasks #snippets/python\n- [ ] Текст файла")?;
        let extra = "Комментарий `#tasks`\n~~~python\n#tasks #snippets\n- [ ] пример\n~~~";
        store.append_quick(
            id,
            &Draft {
                files: vec![Incoming::File(file.clone())],
                ..note(extra)
            },
        )?;
        store.append_quick(id, &note("Ещё"))?;
        let saved = store.editor_entry(id)?;
        assert_eq!(saved.body, format!("{first}\n{extra}\nЕщё"));
        assert_eq!(saved.tags, ["tasks"]);
        assert_eq!(saved.files.len(), 1);
        let rows = store.tasks()?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].done);
        assert_eq!(rows[0].priority, 2);
        assert!(rows[0].time.is_some());
        assert!(store.links()?.manual(src, task));
        assert!(store.links()?.get(Target::Note(id)).is_none());
        assert_eq!(store.quick_targets("", Some(id), 1)?[0].1, "Купить хлеб");

        let plain = store.insert(&note("Справочник"))?;
        store.append_quick(
            plain,
            &Draft {
                files: vec![Incoming::File(file)],
                ..note(extra)
            },
        )?;
        assert!(store.editor_entry(plain)?.tags.is_empty());
        assert_eq!(store.search("#tasks", false, 10)?.len(), 1);
        assert!(store.links()?.get(Target::Note(plain)).is_some());
        Ok(())
    }

    #[test]
    fn append_preserves_existing_files_ocr_and_tags_and_indexes_new_content() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let id = store.insert(&Draft {
            tags: vec!["Работа".into()],
            starred: true,
            ..note("План #июнь")
        })?;
        store.set_note_pin(id, None, true)?;
        let photo = Draft {
            files: vec![Incoming::Png(vec![1, 2, 3])],
            ..Default::default()
        };
        store.append_quick(id, &photo)?;
        let first = store.next_image()?.unwrap();
        store.save_ocr(&first, Ok("СнимокДоски".into()))?;
        store.rename_file(id, 0, &first.path, "Доска.png")?;
        store.set_image_width(id, 0, &first.path, Some(60))?;
        let log = dir.path().join("выгрузка.log");
        fs::write(&log, "логтеста")?;
        let addition = Draft {
            tags: vec!["работа".into(), "Проект".into()],
            files: vec![Incoming::File(log), Incoming::Png(vec![4, 5, 6])],
            ..note("Результат #июнь #готово")
        };
        store.append_quick(id, &addition)?;
        drop(store);
        let store = Store::open(dir.path())?;
        let entries = store.search("СнимокДоски логтеста #проект #готово", true, 10)?;
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.id, id);
        assert!(entry.starred);
        assert!(store.search("", false, 1)?[0].pinned);
        assert_eq!(entry.body, "План #июнь\nРезультат #июнь #готово");
        assert_eq!(entry.manual_tags(), ["Работа", "Проект"]);
        assert_eq!(entry.tags, ["Работа", "Проект", "июнь", "готово"]);
        assert_eq!(entry.files.len(), 3);
        assert_eq!(entry.files[0].name, "Доска.png");
        assert_eq!(entry.files[0].path, first.path);
        assert_eq!(entry.files[0].width_pct, Some(60));
        assert_eq!(fs::read(&first.path)?, [1, 2, 3]);
        assert_eq!(fs::read(&entry.files[2].path)?, [4, 5, 6]);
        assert_eq!(store.ocr_results(id)?[&0].as_deref(), Ok("СнимокДоски"));
        assert_eq!(store.next_image()?.unwrap().position, 2);
        Ok(())
    }

    #[test]
    fn failed_append_rolls_back_text_metadata_and_new_files_without_overwriting() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let id = store.insert(&Draft {
            files: vec![Incoming::Png(vec![0])],
            ..note("Оригинал")
        })?;
        let path = store.next_image()?.unwrap().path;
        let parent = path.parent().unwrap();
        let mut addition = Draft {
            files: vec![
                Incoming::Png(vec![1]),
                Incoming::File(dir.path().join("missing")),
            ],
            starred: true,
            ..note("Изменение #тест")
        };
        assert!(store.append_quick(id, &addition).is_err());
        assert_eq!(fs::read_dir(parent)?.count(), 1);
        let conflict = parent.join("1.png");
        fs::write(&conflict, [7])?;
        addition.files.pop();
        assert!(store.append_quick(id, &addition).is_err());
        assert_eq!(fs::read(&conflict)?, [7]);
        let entry = store.search("", false, 1)?.remove(0);
        assert_eq!(entry.files.len(), 1);
        assert_eq!(entry.body, "Оригинал");
        assert!(!entry.starred && entry.tags.is_empty());
        assert_eq!(fs::read(&path)?, [0]);
        Ok(())
    }
}
