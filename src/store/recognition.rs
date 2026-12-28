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

impl Store {
    pub fn next_image(&self) -> Result<Option<OcrJob>> {
        let row: Option<(i64, usize, String, String)> = self
            .db
            .query_row(
                "SELECT f.entry_id,f.position,f.name,e.folder FROM files f
             JOIN entries e ON e.id=f.entry_id
             LEFT JOIN image_text t ON t.entry_id=f.entry_id AND t.position=f.position
             LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE t.entry_id IS NULL AND s.trashed_at IS NULL AND e.folder IS NOT NULL
             AND (f.name LIKE '%.png' OR f.name LIKE '%.jpg' OR f.name LIKE '%.jpeg')
             ORDER BY f.entry_id DESC,f.position DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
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
}
