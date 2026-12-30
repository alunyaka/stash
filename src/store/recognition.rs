//! OCR is an optional, local extension of the existing FTS attachment index.
use super::*;
use rusqlite::OptionalExtension;

pub struct OcrJob {
    pub entry_id: i64,
    pub position: usize,
    pub path: PathBuf,
    folder: String,
}

pub type OcrResult = std::result::Result<String, String>;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS image_text (
            entry_id INTEGER NOT NULL,
            position INTEGER NOT NULL,
            text TEXT NOT NULL,
            failure TEXT,
            PRIMARY KEY(entry_id, position),
            FOREIGN KEY(entry_id, position) REFERENCES files(entry_id, position) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

// Keep only the coordinates of still-unprocessed images. Repeated polls
// (including an empty queue) should never walk the processed file history.
// TEMP triggers participate in the originating transaction and stay out of
// backups. The initial scan is deferred until the first OCR request.
fn install_queue(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE ocr_generation(version INTEGER NOT NULL);
         CREATE TEMP TABLE ocr_queue(
             entry_id INTEGER, position INTEGER, PRIMARY KEY(entry_id,position)
         ) WITHOUT ROWID;
         CREATE TEMP VIEW ocr_pending AS
           SELECT f.entry_id,f.position FROM main.files f
           JOIN main.entries e ON e.id=f.entry_id
           LEFT JOIN main.shelves s ON s.entry_id=f.entry_id
           WHERE s.trashed_at IS NULL AND e.folder IS NOT NULL
           AND (f.name LIKE '%.png' OR f.name LIKE '%.jpg' OR f.name LIKE '%.jpeg')
           AND NOT EXISTS (SELECT 1 FROM main.image_text t
               WHERE t.entry_id=f.entry_id AND t.position=f.position);
         CREATE TEMP TRIGGER ocr_processed AFTER INSERT ON main.image_text BEGIN
           DELETE FROM ocr_queue WHERE entry_id=new.entry_id AND position=new.position;
         END;
         CREATE TEMP TRIGGER ocr_removed AFTER DELETE ON main.files BEGIN
           DELETE FROM ocr_queue WHERE entry_id=old.entry_id AND position=old.position;
         END;",
    )?;
    for (name, action, row) in [
        ("insert", "INSERT ON main.files", "new"),
        ("rename", "UPDATE OF name ON main.files", "new"),
        ("retry", "DELETE ON main.image_text", "old"),
    ] {
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER ocr_{name} AFTER {action} BEGIN
               DELETE FROM ocr_queue WHERE entry_id={row}.entry_id AND position={row}.position;
               INSERT INTO ocr_queue SELECT * FROM ocr_pending
                 WHERE entry_id={row}.entry_id AND position={row}.position;
             END;"
        ))?;
    }
    // Archives remain eligible. Only moving to/from trash changes visibility.
    for (name, action, id) in [
        (
            "trash",
            "INSERT ON main.shelves WHEN new.trashed_at IS NOT NULL",
            "new.entry_id",
        ),
        (
            "restore",
            "DELETE ON main.shelves WHEN old.trashed_at IS NOT NULL",
            "old.entry_id",
        ),
        (
            "shelf",
            "UPDATE OF trashed_at ON main.shelves",
            "new.entry_id",
        ),
        (
            "folder",
            "UPDATE OF folder ON main.entries WHEN (old.folder IS NULL) != (new.folder IS NULL)",
            "new.id",
        ),
    ] {
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER ocr_{name} AFTER {action} BEGIN
               DELETE FROM ocr_queue WHERE entry_id={id};
               INSERT INTO ocr_queue SELECT * FROM ocr_pending WHERE entry_id={id};
             END;"
        ))?;
    }
    Ok(())
}

fn sync_queue(db: &Connection) -> Result<()> {
    if !db
        .prepare_cached("SELECT 1 FROM sqlite_temp_schema WHERE name='ocr_generation'")?
        .exists([])?
    {
        install_queue(db)?;
    }
    // Other connections do not fire our TEMP triggers. An external commit
    // invalidates the queue, while our own writes keep it current.
    let version: i64 = db.pragma_query_value(None, "data_version", |r| r.get(0))?;
    if !db
        .prepare_cached("SELECT 1 FROM temp.ocr_generation WHERE version=?")?
        .exists([version])?
    {
        db.execute_batch(
            "DELETE FROM temp.ocr_queue;
             INSERT INTO temp.ocr_queue SELECT * FROM temp.ocr_pending;
             DELETE FROM temp.ocr_generation;",
        )?;
        db.execute("INSERT INTO temp.ocr_generation VALUES(?)", [version])?;
    }
    Ok(())
}

const NEXT_IMAGE: &str = "SELECT f.entry_id,f.position,f.name,e.folder FROM
       (SELECT * FROM temp.ocr_queue ORDER BY entry_id DESC,position DESC LIMIT 1) q
     JOIN files f ON f.entry_id=q.entry_id AND f.position=q.position
     JOIN entries e ON e.id=q.entry_id";

impl Store {
    pub fn next_image(&self) -> Result<Option<OcrJob>> {
        let tx = self.db.unchecked_transaction()?;
        sync_queue(&tx)?;
        let row: Option<(i64, usize, String, String)> = tx
            .prepare_cached(NEXT_IMAGE)?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        tx.commit()?;
        let Some((entry_id, position, name, folder)) = row else {
            return Ok(None);
        };
        Ok(Some(OcrJob {
            entry_id,
            position,
            path: copy_path(&self.folder_path(&folder)?, position, &name),
            folder,
        }))
    }

    pub fn save_ocr(&mut self, job: &OcrJob, result: OcrResult) -> Result<bool> {
        let (text, failure) = match result {
            Ok(text) => (text, None),
            Err(err) => (String::new(), Some(err)),
        };
        // Replacing attachments allocates a different folder, even for the same file name.
        let tx = self.db.transaction()?;
        let changed = tx.execute(
            "INSERT OR IGNORE INTO image_text(entry_id,position,text,failure)
             SELECT f.entry_id,f.position,?,? FROM files f JOIN entries e ON f.entry_id=e.id
             LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE e.id=? AND f.position=? AND e.folder=? AND s.trashed_at IS NULL",
            params![text, failure, job.entry_id, job.position, job.folder],
        )?;
        if changed != 0 && !text.is_empty() {
            let used: usize = tx.query_row(
                "SELECT length(CAST(file_text AS BLOB)) FROM content WHERE rowid=?",
                [job.entry_id],
                |r| r.get(0),
            )?;
            let mut end = text.len().min(ENTRY_INDEX_LIMIT.saturating_sub(used + 1));
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            if end > 0 {
                tx.execute(
                    "UPDATE content SET file_text=file_text||char(10)||? WHERE rowid=?",
                    params![&text[..end], job.entry_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(changed != 0)
    }

    pub fn ocr_results(&self, id: i64) -> Result<HashMap<usize, OcrResult>> {
        let mut stmt = self
            .db
            .prepare("SELECT position,text,failure FROM image_text WHERE entry_id=?")?;
        let rows = stmt.query_map([id], |r| {
            let text = match r.get::<_, Option<String>>(2)? {
                Some(err) => Err(err),
                None => Ok(r.get(1)?),
            };
            Ok((r.get(0)?, text))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Explicit language retries keep the existing text available until the
    /// replacement and the file search index can be published atomically.
    pub fn recognized_image(&self, entry_id: i64, position: usize) -> Result<OcrJob> {
        let (folder, name): (String, String) = self
            .db
            .query_row(
                "SELECT e.folder,f.name FROM files f JOIN entries e ON f.entry_id=e.id
             JOIN image_text t ON t.entry_id=f.entry_id AND t.position=f.position
             LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE e.id=? AND f.position=? AND s.trashed_at IS NULL",
                params![entry_id, position],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .context("Изображение недоступно")?;
        Ok(OcrJob {
            entry_id,
            position,
            path: copy_path(&self.folder_path(&folder)?, position, &name),
            folder,
        })
    }

    pub fn replace_ocr(&self, job: &OcrJob, text: &str) -> Result<bool> {
        ensure!(!text.trim().is_empty(), "Текст на изображении не найден");
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let changed = tx.execute(
            "UPDATE image_text SET text=?1, failure=NULL
             WHERE entry_id=?2 AND position=?3 AND EXISTS (
                 SELECT 1 FROM entries e LEFT JOIN shelves s ON s.entry_id=e.id
                 WHERE e.id=?2 AND e.folder=?4 AND s.trashed_at IS NULL
             )",
            params![text, job.entry_id, job.position, job.folder],
        )?;
        if changed != 0 {
            self.rebuild_attachment_index(&tx, job.entry_id, &job.folder)?;
        }
        tx.commit()?;
        Ok(changed != 0)
    }

    pub fn retry_ocr(&self, id: i64, position: usize) -> Result<()> {
        self.db.execute(
            "DELETE FROM image_text WHERE entry_id=? AND position=? AND failure IS NOT NULL",
            params![id, position],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognized_text_follows_attachment_identity_and_shelf() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut draft = Draft {
            files: vec![Incoming::Png(vec![0])],
            ..Default::default()
        };
        let id = db.insert(&draft)?;
        let first = db.next_image()?.unwrap();
        assert!(db.save_ocr(&first, Ok("Неверный формат".into()))?);
        assert!(!db.save_ocr(&first, Ok("дубликат".into()))?);
        assert_eq!(db.search("неверн", false, 1)?[0].id, id);
        draft.body = "тест".into();
        draft.files = vec![Incoming::File(first.path.clone())];
        db.update(id, &draft)?;
        assert!(db.next_image()?.is_none());
        assert_eq!(db.search("формат", false, 1)?[0].id, id);
        draft.files = vec![Incoming::Png(vec![2])];
        db.update(id, &draft)?;
        assert!(!db.save_ocr(&first, Ok("устарело".into()))?);
        assert!(db.search("формат", false, 1)?.is_empty());
        let next = db.next_image()?.unwrap();
        db.save_ocr(&next, Err("ошибка".into()))?;
        assert!(db.next_image()?.is_none());
        db.retry_ocr(id, 0)?;
        assert!(db.next_image()?.is_some());
        db.change_shelf(&[id], ShelfAction::Trash, 10)?;
        assert!(db.next_image()?.is_none());
        assert!(!db.save_ocr(&next, Ok("пропуск".into()))?);
        db.change_shelf(&[id], ShelfAction::Restore, 20)?;
        db.change_shelf(&[id], ShelfAction::Archive, 21)?;
        assert!(db.save_ocr(&next, Ok("новый снимок".into()))?);
        assert!(db.search("снимок", false, 1)?.is_empty());
        assert_eq!(
            db.search_filtered("снимок", Filter::Archive, 1, true)?[0].id,
            id
        );
        assert_eq!(db.ocr_results(id)?[&0].as_deref(), Ok("новый снимок"));
        Ok(())
    }

    #[test]
    fn language_retry_replaces_only_the_right_ocr_and_preserves_it_on_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let log = dir.path().join("данные.log");
        fs::write(&log, "Соседний лог")?;
        let id = db.insert(&Draft {
            files: vec![
                Incoming::Png(vec![1]),
                Incoming::Png(vec![2]),
                Incoming::File(log),
            ],
            ..Default::default()
        })?;
        let second = db.next_image()?.unwrap();
        assert_eq!(second.position, 1);
        db.save_ocr(&second, Ok("Соседний снимок".into()))?;
        let job = db.next_image()?.unwrap();
        db.save_ocr(&job, Ok("HanpVIMep".into()))?;
        let retry = db.recognized_image(id, 0)?;
        assert!(db.next_image()?.is_none());
        assert!(db.replace_ocr(&retry, "").is_err());
        assert!(db.replace_ocr(&retry, "Например")?);
        assert_eq!(db.ocr_results(id)?[&0].as_deref(), Ok("Например"));
        assert!(db.search("HanpVIMep", false, 10)?.is_empty());
        for query in ["Например", "данные", "лог", "снимок"] {
            assert_eq!(db.search(query, false, 10)?[0].id, id, "{query}");
        }
        db.change_shelf(&[id], ShelfAction::Trash, 10)?;
        assert!(!db.replace_ocr(&retry, "В корзине")?);
        db.change_shelf(&[id], ShelfAction::Restore, 11)?;
        fs::remove_file(&second.path)?;
        assert!(db.replace_ocr(&retry, "Нельзя обновить индекс").is_err());
        assert_eq!(db.ocr_results(id)?[&0].as_deref(), Ok("Например"));
        assert_eq!(db.search("например", false, 10)?[0].id, id);
        db.update(
            id,
            &Draft {
                files: vec![Incoming::Png(vec![3])],
                ..Default::default()
            },
        )?;
        let replacement = db.next_image()?.unwrap();
        db.save_ocr(&replacement, Err("no language".into()))?;
        assert!(!db.replace_ocr(&retry, "Устарело")?);
        let job = db.recognized_image(id, 0)?;
        assert!(db.replace_ocr(&job, "Восстановлено")?);
        assert_eq!(db.ocr_results(id)?[&0].as_deref(), Ok("Восстановлено"));
        Ok(())
    }

    #[test]
    fn queue_updates_on_changes_retry_and_rollback() -> Result<()> {
        use ShelfAction::*;
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        assert!(db.next_image()?.is_none());
        let file = |name: &str| -> Result<Incoming> {
            let path = dir.path().join(name);
            fs::write(&path, [0])?;
            Ok(Incoming::File(path))
        };
        let id = db.insert(&Draft {
            files: vec![
                file("a.PnG")?,
                file("b.jpg")?,
                file("c.JPEG")?,
                file("d.webp")?,
                file("e.log")?,
            ],
            ..Default::default()
        })?;
        let job = db.next_image()?.unwrap();
        assert_eq!((job.entry_id, job.position), (id, 2));
        db.rename_file(id, 2, &job.path, "Снимок.JPEG")?;
        assert_eq!(db.next_image()?.unwrap().path, job.path);
        assert!(db.change_shelf(&[id, i64::MAX], Trash, 1).is_err());
        assert_eq!(db.next_image()?.unwrap().position, 2);
        db.change_shelf(&[id], Archive, 2)?;
        db.change_shelf(&[id], Trash, 3)?;
        assert!(db.next_image()?.is_none());
        db.change_shelf(&[id], Restore, 4)?;
        let job = db.next_image()?.unwrap();
        assert_eq!(job.position, 2);
        assert!(db.save_ocr(&job, Err("Ошибка".into()))?);
        assert_eq!(db.next_image()?.unwrap().position, 1);
        db.retry_ocr(id, 2)?;
        for position in (0..=2).rev() {
            let job = db.next_image()?.unwrap();
            assert_eq!(job.position, position);
            db.save_ocr(&job, Ok(String::new()))?;
        }
        assert!(db.next_image()?.is_none());
        db.change_shelf(&[id], Trash, 5)?;
        db.change_shelf(&[id], Purge, 6)?;
        assert!(db.next_image()?.is_none());
        let mut writer = Store::open(dir.path())?;
        let fresh = writer.insert(&Draft {
            files: vec![file("new.png")?],
            ..Default::default()
        })?;
        assert_eq!(db.next_image()?.unwrap().entry_id, fresh);
        writer.change_shelf(&[fresh], Trash, 7)?;
        assert!(db.next_image()?.is_none());
        Ok(())
    }

    #[test]
    fn queue_polls_do_not_rescan_processed_images() -> Result<()> {
        use rusqlite::StatementStatus;
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            files: vec![Incoming::Png(vec![0])],
            ..Default::default()
        })?;
        // Simulate 10k newer, completed siblings. No file bytes are read.
        db.db.execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
             INSERT INTO files(entry_id,position,name,size) SELECT ?,i,'photo.jpg',1 FROM n",
            [id],
        )?;
        db.db.execute(
            "INSERT INTO image_text(entry_id,position,text)
             SELECT entry_id,position,'' FROM files WHERE position>0",
            [],
        )?;
        assert!(!db
            .db
            .prepare("SELECT 1 FROM sqlite_temp_schema WHERE name='ocr_queue'")?
            .exists([])?);
        let last = db.next_image()?.unwrap();
        assert_eq!(last.position, 0);
        let poll = |db: &Store, expected: bool| -> Result<()> {
            let before = db.db.total_changes();
            assert_eq!(db.next_image()?.is_some(), expected);
            assert_eq!(
                db.db.total_changes(),
                before,
                "warm polls must not refill the queue"
            );
            let mut stmt = db.db.prepare(NEXT_IMAGE)?;
            assert_eq!(stmt.exists([])?, expected);
            assert_eq!(stmt.get_status(StatementStatus::FullscanStep), 0);
            assert_eq!(stmt.get_status(StatementStatus::Sort), 0);
            Ok(())
        };
        poll(&db, true)?;
        db.save_ocr(&last, Ok(String::new()))?;
        assert!(db.next_image()?.is_none());
        poll(&db, false)?;
        Ok(())
    }
}
