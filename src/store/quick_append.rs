//! A quick capture appends to the latest committed note. Never write back a
//! snapshot taken when the user opened the picker or first selected the note.
use super::*;
use rusqlite::{Transaction, TransactionBehavior};
use tempfile::{TempDir, TempPath};

fn notes(fields: &str, query: &str) -> (String, Vec<Value>) {
    let mut sql = format!(
        "SELECT {fields} FROM entries e JOIN content c ON c.rowid=e.id
         LEFT JOIN shelves s ON s.entry_id=e.id WHERE 1"
    );
    let mut args = Vec::new();
    append_search(&mut sql, &mut args, query, Filter::Notes, true);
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
        let (mut sql, mut args) = notes("e.id,substr(c.body,1,200),e.created_at", query);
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
                "Без названия"
            } else {
                first
            };
            Ok((row.get(0)?, title.to_owned(), row.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn append_quick(&mut self, id: i64, addition: &Draft) -> Result<()> {
        ensure!(
            !addition.body.trim().is_empty() || !addition.files.is_empty(),
            "Пустая запись"
        );
        let (mut sql, mut args) = notes("c.body,c.tags,e.manual_tag_count,e.folder", "");
        sql.push_str(" AND e.id=?");
        args.push(id.into());
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (mut body, labels, count, folder): (String, String, Option<usize>, Option<String>) = tx
            .query_row(&sql, params_from_iter(args), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .context("Эта заметка больше недоступна. Выберите другую или создайте новую.")?;
        if !addition.body.is_empty() {
            if !body.is_empty() && !body.ends_with('\n') {
                body.push('\n');
            }
            body.push_str(&addition.body);
        }
        let count = count.unwrap_or_else(|| labels.lines().count());
        let mut manual: Vec<_> = labels.lines().take(count).map(str::to_owned).collect();
        ensure!(manual.len() == count, "Повреждены данные тегов");
        manual.extend(addition.tags.iter().cloned());
        let index = TagIndex::new(&body, &manual);
        ensure!(index.syntax.is_none(), "Сниппет нужно сохранить отдельно");
        index.apply(&tx, id, &body)?;
        if addition.starred {
            tx.execute("UPDATE entries SET starred=1 WHERE id=?", [id])?;
        }
        let mut added = AddedFiles::default();
        if !addition.files.is_empty() {
            added = self.append_files(&tx, id, folder.as_deref(), &addition.files)?;
        }
        tx.commit()?;
        added.keep();
        Ok(())
    }

    // Keep existing slots, image sizes and OCR results. Only copy the new
    // inputs, even when the original note holds a very large attachment.
    fn append_files(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        folder: Option<&str>,
        inputs: &[Incoming],
    ) -> Result<AddedFiles> {
        ensure!(
            relocation::real_dir(&self.attachments)?,
            "Некорректная папка вложений"
        );
        let staging = tempfile::Builder::new()
            .prefix("stash-")
            .rand_bytes(16)
            .tempdir_in(&self.attachments)?;
        let target = match folder {
            Some(key) => {
                let path = self.folder_path(key)?;
                ensure!(relocation::real_dir(&path)?, "Некорректная папка вложений");
                Some(path)
            }
            None => {
                let key = staging
                    .path()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("Не удалось создать папку вложений")?;
                tx.execute("UPDATE entries SET folder=? WHERE id=?", params![key, id])?;
                None
            }
        };
        let first: usize = tx.query_row(
            "SELECT coalesce(max(position)+1,0) FROM files WHERE entry_id=?",
            [id],
            |r| r.get(0),
        )?;
        let used: usize = tx.query_row(
            "SELECT length(CAST(file_text AS BLOB)) FROM content WHERE rowid=?",
            [id],
            |r| r.get(0),
        )?;
        let mut budget = ENTRY_INDEX_LIMIT.saturating_sub(used);
        let mut text = String::new();
        let mut added = AddedFiles::default();
        for (offset, input) in inputs.iter().enumerate() {
            let position = first + offset;
            let file = save_file(staging.path(), position, input, None)?;
            text.push_str(&file.name);
            text.push('\n');
            if budget > 0 && matches!(input, Incoming::File(_)) {
                index_file(&file.path, &mut budget, &mut text)?;
            }
            tx.execute(
                "INSERT INTO files(entry_id,position,name,size) VALUES(?,?,?,?)",
                params![id, position, file.name, file.size],
            )?;
            if let Some(dir) = &target {
                let path = copy_path(dir, position, &file.name);
                TempPath::try_from_path(file.path)?.persist_noclobber(&path)?;
                added.files.push(TempPath::try_from_path(path)?);
            }
        }
        if target.is_none() {
            added.directory = Some(staging);
        }
        tx.execute(
            "UPDATE content SET file_text=file_text||char(10)||? WHERE rowid=?",
            params![text, id],
        )?;
        Ok(added)
    }
}

// Roll back new files alongside the SQLite rows on copy or commit failure.
#[derive(Default)]
struct AddedFiles {
    directory: Option<TempDir>,
    files: Vec<TempPath>,
}

impl AddedFiles {
    fn keep(mut self) {
        if let Some(dir) = self.directory {
            let _ = dir.keep();
        }
        for path in &mut self.files {
            path.disable_cleanup(true);
        }
    }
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
    fn picker_and_append_accept_only_active_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let id = store.insert(&note("# Дневник\nСписок #проект/июнь\n- [ ] Перезвонить"))?;
        let task = store.insert(&note("- [ ] Купить хлеб"))?;
        let snippet = store.insert(&note("print(1) #snippets/python"))?;
        let archived = store.insert(&note("Старый проект"))?;
        store.change_shelf(&[archived], ShelfAction::Archive, 1)?;
        let trashed = store.insert(&note("Удалённый проект"))?;
        store.change_shelf(&[trashed], ShelfAction::Trash, 2)?;
        assert_eq!(store.quick_targets("", None, 10)?.len(), 1);
        let targets = store.quick_targets("спис #проект", None, 10)?;
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].0, id);
        assert_eq!(targets[0].1, "Дневник");
        for blocked in [task, snippet, archived, trashed, 123456] {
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
