//! A virtual file shelf. Names are display metadata, never storage paths.
use super::*;
use rusqlite::{Transaction, TransactionBehavior};
use std::collections::BTreeMap;

pub(super) fn init(db: &Connection) -> Result<()> {
    file_tags::init(db)?;
    // The primary key is ASC/ASC. Browsing reverses entry order while keeping
    // each entry's attachment positions ascending, in both paging directions.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS files_display_order ON files(entry_id DESC,position ASC)",
    )?;
    Ok(())
}

const FILE_SELECT: &str = "SELECT f.entry_id,f.position,e.folder,f.name,f.size,e.created_at,
                    coalesce(nullif(c.snippet_title,''),substr(c.body,1,160)),l.width_pct,
                    nullif(c.snippet_title,'') IS NOT NULL,coalesce(ft.tags,'')
             FROM files f JOIN entries e ON e.id=f.entry_id JOIN content c ON c.rowid=e.id
             LEFT JOIN shelves s ON s.entry_id=e.id
             LEFT JOIN file_tags ft ON ft.entry_id=f.entry_id AND ft.position=f.position
             LEFT JOIN image_layout l ON l.entry_id=f.entry_id AND l.position=f.position
             WHERE 1";

fn extension(name: &str) -> &str {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
}

pub fn file_format(name: &str) -> String {
    extension(name).to_uppercase()
}

pub(super) fn formats(db: &Connection, archive: bool) -> Result<Vec<(String, usize)>> {
    let mut counts = BTreeMap::new();
    let mut stmt = db.prepare(
        "SELECT f.name FROM files f LEFT JOIN shelves s ON s.entry_id=f.entry_id
         WHERE s.trashed_at IS NULL AND coalesce(s.archived,0)=?",
    )?;
    let mut rows = stmt.query([archive])?;
    while let Some(row) = rows.next()? {
        let format = file_format(row.get_ref(0)?.as_str()?);
        *counts.entry(format).or_default() += 1;
    }
    Ok(counts.into_iter().collect())
}

impl Store {
    pub fn file_formats(&self, archive: bool) -> Result<Vec<(String, usize)>> {
        formats(&self.db, archive)
    }

    pub fn file_library(
        &self,
        query: &str,
        archive: bool,
        format: Option<&str>,
        limit: usize,
    ) -> Result<Vec<GalleryItem>> {
        self.file_library_scoped(query, archive, format, limit, true)
    }

    pub fn file_library_scoped(
        &self,
        query: &str,
        archive: bool,
        format: Option<&str>,
        limit: usize,
        nested: bool,
    ) -> Result<Vec<GalleryItem>> {
        // FTS covers all attachments on the same entry. Match words individually
        // here so searching a filename does not return all its siblings.
        let mut sql = String::from(FILE_SELECT);
        let (tags, words): (Vec<_>, Vec<_>) = query
            .split_whitespace()
            .partition(|word| word.starts_with('#') && word.len() > 1);
        let words: Vec<_> = words.iter().map(|w| w.to_lowercase()).collect();
        let filter = if archive {
            Filter::Archive
        } else {
            Filter::All
        };
        let mut args = Vec::new();
        append_search_in(&mut sql, &mut args, &tags.join(" "), filter, nested, true);
        sql.push_str(" ORDER BY f.entry_id DESC, f.position");
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut items = Vec::new();
        self.collect_files(&mut rows, &words, format, limit, &mut items)?;
        Ok(items)
    }

    /// The active shelf starting at a linked attachment, in display order.
    pub fn files_from(&self, key: (i64, usize), limit: usize) -> Result<Vec<GalleryItem>> {
        self.file_page(key, limit, false)
    }

    /// Items immediately before a key, closest first, excluding the key.
    pub fn files_before(&self, key: (i64, usize), limit: usize) -> Result<Vec<GalleryItem>> {
        self.file_page(key, limit, true)
    }

    fn file_page(
        &self,
        (id, pos): (i64, usize),
        limit: usize,
        before: bool,
    ) -> Result<Vec<GalleryItem>> {
        // Separate seeks let SQLite use both key columns when the target is
        // deep inside a single note. No OFFSET or scan of intervening notes.
        let (ranges, order) = if before {
            (
                ["f.entry_id=?1 AND f.position<?2", "f.entry_id>?1"],
                "f.entry_id, f.position DESC",
            )
        } else {
            (
                ["f.entry_id=?1 AND f.position>=?2", "f.entry_id<?1"],
                "f.entry_id DESC, f.position",
            )
        };
        let mut items = Vec::new();
        for range in ranges {
            let remaining = limit - items.len();
            if remaining == 0 {
                break;
            }
            let mut stmt = self.db.prepare_cached(&format!(
                "{FILE_SELECT} AND s.entry_id IS NULL AND {range} ORDER BY {order} LIMIT ?3"
            ))?;
            let mut rows = stmt.query(params![id, pos, remaining])?;
            self.collect_files(&mut rows, &[], None, limit, &mut items)?;
        }
        Ok(items)
    }

    fn collect_files(
        &self,
        rows: &mut rusqlite::Rows<'_>,
        words: &[String],
        format: Option<&str>,
        limit: usize,
        items: &mut Vec<GalleryItem>,
    ) -> Result<()> {
        let format = format.map(str::to_uppercase);
        while items.len() < limit {
            let Some(row) = rows.next()? else { break };
            let name: String = row.get(3)?;
            if format
                .as_ref()
                .is_some_and(|ext| file_format(&name) != *ext)
            {
                continue;
            }
            let title: String = row.get(6)?;
            let title = if row.get::<_, bool>(8)? {
                title.trim()
            } else {
                title
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches('#')
                    .trim()
            };
            if !words.is_empty() {
                let filename = name.to_lowercase();
                let parent = title.to_lowercase();
                if !words
                    .iter()
                    .all(|w| filename.contains(w) || parent.contains(w))
                {
                    continue;
                }
            }
            let position = row.get(1)?;
            let folder: String = row.get(2)?;
            items.push(GalleryItem {
                entry_id: row.get(0)?,
                position,
                created_at: row.get(5)?,
                title: title.to_owned(),
                tags: row
                    .get_ref(9)?
                    .as_str()?
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                file: Attachment {
                    path: copy_path(&self.folder_path(&folder)?, position, &name),
                    name,
                    size: row.get(4)?,
                    width_pct: row.get(7)?,
                },
            });
        }
        Ok(())
    }

    /// The original filename is never used to locate the imported bytes. Keeping
    /// the extension exact preserves the stable slot path across edits and moves.
    pub fn rename_file(
        &mut self,
        id: i64,
        position: usize,
        path: &Path,
        new_name: &str,
    ) -> Result<()> {
        valid_file_name(new_name)?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (folder, old): (String, String) = tx
            .query_row(
                "SELECT e.folder,f.name FROM entries e JOIN files f ON f.entry_id=e.id
             LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE e.id=? AND f.position=? AND s.trashed_at IS NULL",
                params![id, position],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("Вложение недоступно")?;
        let dir = self.folder_path(&folder)?;
        ensure!(
            copy_path(&dir, position, &old) == path,
            "Вложение изменилось"
        );
        ensure!(
            extension(&old) == extension(new_name),
            "Сохраните исходное расширение файла"
        );
        if old == new_name {
            return Ok(());
        }
        tx.execute(
            "UPDATE files SET name=? WHERE entry_id=? AND position=?",
            params![new_name, id, position],
        )?;
        self.rebuild_attachment_index(&tx, id, &folder)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn rebuild_attachment_index(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        folder: &str,
    ) -> Result<()> {
        ensure!(
            relocation::real_dir(&self.attachments)?
                && relocation::real_dir(&self.folder_path(folder)?)?,
            "Некорректная папка вложений"
        );
        // Filenames and text alternate in a single FTS field. String replacement
        // would also rewrite references in logs, sibling names or OCR.
        let mut text = String::new();
        let mut budget = ENTRY_INDEX_LIMIT;
        for file in self.read_files(id, Some(folder))? {
            ensure!(
                relocation::regular_file(&file.path)? && file.path.metadata()?.len() == file.size,
                "Вложение «{}» недоступно или изменилось",
                file.name
            );
            text.push_str(&file.name);
            text.push('\n');
            if budget > 0 {
                index_file(&file.path, &mut budget, &mut text)?;
            }
        }
        // Match the OCR append order and UTF-8 byte budget of save_ocr.
        {
            let mut stmt = tx.prepare(
                "SELECT text FROM image_text WHERE entry_id=? AND failure IS NULL AND text<>'' ORDER BY rowid",
            )?;
            let mut rows = stmt.query([id])?;
            while text.len() + 1 < ENTRY_INDEX_LIMIT {
                let Some(row) = rows.next()? else { break };
                let ocr = row.get_ref(0)?.as_str()?;
                let end =
                    ocr.floor_char_boundary((ENTRY_INDEX_LIMIT - text.len() - 1).min(ocr.len()));
                if end > 0 {
                    text.push('\n');
                    text.push_str(&ocr[..end]);
                }
            }
        }
        let n = tx.execute(
            "UPDATE content SET file_text=? WHERE rowid=?",
            params![text, id],
        )?;
        ensure!(n == 1, "Запись не найдена");
        Ok(())
    }
}

/// Only accept a standalone, portable filename, also when exporting on Windows.
pub fn valid_file_name(name: &str) -> Result<()> {
    ensure!(!name.trim().is_empty(), "Введите имя файла");
    ensure!(
        name.encode_utf16().count() <= 255,
        "Слишком длинное имя файла"
    );
    ensure!(
        name.trim() == name && !name.ends_with('.'),
        "Уберите пробелы по краям и точку в конце имени"
    );
    ensure!(
        !name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)),
        "В имени файла есть недопустимые символы"
    );
    // Windows reserves device names even with an extension or a superscript digit.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let serial = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    ensure!(
        !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) && !serial.is_some_and(|number| matches!(
            number,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )),
        "Это имя зарезервировано Windows"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attachment(dir: &Path, name: &str, text: &str) -> Result<Incoming> {
        let path = dir.join(name);
        fs::write(&path, text)?;
        Ok(Incoming::File(path))
    }

    #[test]
    fn cursor_pages_seek_within_notes_and_cross_only_visible_entries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut add = |count| {
            db.insert(&Draft {
                files: vec![Incoming::Png(vec![0]); count],
                ..Default::default()
            })
        };
        let older = add(2)?;
        let archived = add(2)?;
        let target = add(4)?;
        let trashed = add(1)?;
        let newer = add(2)?;
        db.change_shelf(&[archived], ShelfAction::Archive, 1)?;
        db.change_shelf(&[trashed], ShelfAction::Trash, 2)?;
        let keys = |items: Vec<GalleryItem>| {
            items
                .into_iter()
                .map(|item| (item.entry_id, item.position))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(db.files_from((target, 2), 3)?),
            [(target, 2), (target, 3), (older, 0)]
        );
        assert_eq!(
            keys(db.files_before((target, 2), 3)?),
            [(target, 1), (target, 0), (newer, 1)]
        );
        assert_eq!(
            keys(db.files_from((target, 4), 3)?),
            [(older, 0), (older, 1)]
        );
        assert_eq!(
            keys(db.files_before((older, 0), 5)?),
            [
                (target, 3),
                (target, 2),
                (target, 1),
                (target, 0),
                (newer, 1)
            ]
        );
        assert!(db.files_from((older, 2), 1)?.is_empty());
        assert!(db.files_before((newer, 0), 1)?.is_empty());
        assert!(db.files_from((target, 1), 0)?.is_empty());
        drop(db);
        // Existing libraries receive the index on open as well.
        let db = Store::open(dir.path())?;
        assert_eq!(keys(db.files_from((archived, 0), 1)?), [(older, 0)]);
        Ok(())
    }

    #[test]
    fn files_are_filtered_individually_before_pagination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            body: "print(42)".into(),
            snippet_title: "Разбор отчёта".into(),
            tags: vec!["snippets/python".into(), "Работа/Сеть".into()],
            files: vec![
                attachment(dir.path(), "Проверка.LoG", "ручная")?,
                attachment(dir.path(), "trace.log", "Проверка.LoG")?,
                attachment(dir.path(), ".env", "тест")?,
                Incoming::Png(vec![0]),
            ],
            ..Default::default()
        })?;
        let newer = db.insert(&Draft {
            body: "## Новая\n#тема".into(),
            files: vec![attachment(dir.path(), "archive.tar.GZ", "abc")?],
            ..Default::default()
        })?;
        assert_eq!(db.catalog()?.files, 5);
        assert_eq!(
            db.file_formats(false)?,
            [
                (String::new(), 1),
                ("GZ".into(), 1),
                ("LOG".into(), 2),
                ("PNG".into(), 1)
            ]
        );
        let files = db.file_library("", false, None, 10)?;
        assert_eq!(
            files
                .iter()
                .map(|item| (item.entry_id, item.position))
                .collect::<Vec<_>>(),
            [(newer, 0), (id, 0), (id, 1), (id, 2), (id, 3)]
        );
        assert_eq!(files[0].title, "Новая");
        assert_eq!(files[1].title, "Разбор отчёта");
        assert_eq!(db.file_library("РОВЕРКА.log", false, None, 10)?.len(), 1);
        assert_eq!(
            db.file_library("", false, Some(""), 1)?[0].file.name,
            ".env"
        );
        assert_eq!(
            db.file_library("отчёта #работа #snippets tra", false, Some("log"), 1)?[0].position,
            1
        );
        assert!(db.file_library("trace", false, Some("PNG"), 1)?.is_empty());
        assert!(db.file_library("%", false, None, 1)?.is_empty());
        assert!(db.file_library("", false, None, 0)?.is_empty());
        db.change_shelf(&[id], ShelfAction::Archive, 1)?;
        assert_eq!(db.catalog()?.files, 1);
        assert_eq!(db.file_formats(false)?, [("GZ".into(), 1)]);
        assert_eq!(db.file_library("", true, None, 10)?.len(), 4);
        db.rename_file(id, 2, &files[3].file.path, "README")?;
        assert_eq!(db.file_library("readme", true, Some(""), 10)?.len(), 1);
        db.change_shelf(&[id], ShelfAction::Trash, 2)?;
        assert!(db.file_library("", true, None, 10)?.is_empty());
        assert!(db.file_formats(true)?.is_empty());
        assert!(db
            .rename_file(id, 2, &files[3].file.path, "hidden")
            .is_err());
        Ok(())
    }

    #[test]
    fn renaming_preserves_paths_source_ocr_layout_and_searchable_file_contents() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            body: "Фотографии".into(),
            files: vec![
                Incoming::Png(vec![0, 1]),
                attachment(dir.path(), "первый.txt", "текст про следы.log")?,
                attachment(dir.path(), "следы.log", "события")?,
            ],
            ..Default::default()
        })?;
        let before = db.search("", false, 1)?.remove(0).files;
        let job = db.next_image()?.unwrap();
        assert!(db.save_ocr(&job, Ok("Распознанное слово".into()))?);
        db.set_image_width(id, 0, &before[0].path, Some(35))?;
        for (i, name) in ["Снимок зимы.png", "описание.txt", "отчёт.log"]
            .into_iter()
            .enumerate()
        {
            db.rename_file(id, i, &before[i].path, name)?;
        }
        drop(db);

        let db = Store::open(dir.path())?;
        let after = db
            .search("описан отчёт текст событи распозн зимы следы", false, 1)?
            .remove(0);
        assert_eq!(after.body, "Фотографии");
        assert!(db.search("первый", false, 1)?.is_empty());
        assert!(db.file_library("следы", false, None, 1)?.is_empty());
        assert_eq!(
            db.file_library("отчёт", false, None, 1)?[0].file.name,
            "отчёт.log"
        );
        assert_eq!(
            db.gallery("зимы", false, 1)?[0].file.name,
            "Снимок зимы.png"
        );
        assert_eq!(after.files[0].width_pct, Some(35));
        assert!(db.next_image()?.is_none());
        assert_eq!(db.ocr_results(id)?[&0].as_deref(), Ok("Распознанное слово"));
        for (old, new) in before.iter().zip(&after.files) {
            assert_eq!(old.path, new.path);
            assert_eq!(old.size, new.size);
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("первый.txt"))?,
            "текст про следы.log"
        );
        assert_eq!(
            fs::read_to_string(&after.files[1].path)?,
            "текст про следы.log"
        );
        Ok(())
    }

    #[test]
    fn stale_or_unindexable_attachments_cannot_commit_a_partial_rename() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            files: vec![
                attachment(dir.path(), "old.LoG", "отладка")?,
                Incoming::Png(vec![0]),
            ],
            ..Default::default()
        })?;
        let before = db.search("", false, 1)?.remove(0).files;
        for name in ["../new.LoG", "new.log", "new", "new.exe", "NUL.LoG"] {
            assert!(db.rename_file(id, 0, &before[0].path, name).is_err());
        }
        assert!(db.rename_file(id, 0, &before[1].path, "new.LoG").is_err());
        let absent = dir.path().join("missing");
        fs::rename(&before[1].path, &absent)?;
        assert!(db.rename_file(id, 0, &before[0].path, "new.LoG").is_err());
        fs::rename(&absent, &before[1].path)?;
        assert_eq!(
            db.search("old отладка", false, 1)?[0].files[0].name,
            "old.LoG"
        );
        assert!(db.search("new", false, 1)?.is_empty());
        db.update(
            id,
            &Draft {
                files: vec![attachment(dir.path(), "replacement.LoG", "данные")?],
                ..Default::default()
            },
        )?;
        assert!(db.rename_file(id, 0, &before[0].path, "new.LoG").is_err());
        assert_eq!(
            db.search("replacement", false, 1)?[0].files[0].name,
            "replacement.LoG"
        );
        Ok(())
    }

    #[test]
    fn portable_names_reject_windows_devices_and_paths() {
        for name in [
            "",
            ".",
            "..",
            " .txt",
            "log ",
            "log.",
            "file:alt",
            "NUL",
            "a\nb",
            "file?.txt",
            "COM3.dat",
            "lpt¹.LOG",
            "aux .csv",
            "conout$.txt",
            "prn",
            "a/b",
            "a\\b",
            "C:\\dir\\test",
        ] {
            assert!(valid_file_name(name).is_err(), "{name:?}");
        }
        assert!(valid_file_name(&"😀".repeat(128)).is_err());
        for name in [
            ".env",
            "COM10.log",
            "Расчёт №1.tar.gz",
            "репорт",
            "файл.данные",
        ] {
            assert!(valid_file_name(name).is_ok(), "{name}");
        }
        assert_eq!(file_format(".env"), "");
        assert_eq!(file_format("файл.данные"), "ДАННЫЕ");
        assert_eq!(file_format("отчёт.tar.gz"), "GZ");
    }
}
