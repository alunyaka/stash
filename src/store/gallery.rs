//! Gallery queries are attachment-based. A note with three images produces three tiles.
use super::*;
use std::sync::LazyLock;

const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"];

pub fn is_image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        EXTENSIONS
            .iter()
            .any(|image| image.eq_ignore_ascii_case(ext))
    })
}

// Only the fixed extension list is interpolated. Bind user input as in the library.
static IMAGES: LazyLock<String> = LazyLock::new(|| {
    EXTENSIONS
        .iter()
        .map(|ext| format!("f.name LIKE '%.{ext}'"))
        .collect::<Vec<_>>()
        .join(" OR ")
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryItem {
    pub entry_id: i64,
    pub position: usize,
    pub file: Attachment,
    pub created_at: i64,
    pub title: String,
    /// Explicit file labels only. Parent labels are inherited in searches.
    pub tags: Vec<String>,
}

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS image_layout (
            entry_id INTEGER NOT NULL,
            position INTEGER NOT NULL,
            width_pct INTEGER NOT NULL CHECK (width_pct BETWEEN 15 AND 100),
            PRIMARY KEY(entry_id,position),
            FOREIGN KEY(entry_id,position) REFERENCES files(entry_id,position) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

pub(super) fn count(db: &Connection) -> Result<usize> {
    let sql = format!("SELECT count(*) FROM files f WHERE ({}) AND f.entry_id NOT IN (SELECT entry_id FROM shelves)", *IMAGES);
    Ok(db.query_row(&sql, [], |r| r.get(0))?)
}

impl Store {
    pub fn gallery(&self, query: &str, archive: bool, limit: usize) -> Result<Vec<GalleryItem>> {
        let mut sql = format!(
            "SELECT f.entry_id,f.position,e.folder,f.name,f.size,e.created_at,
                    substr(coalesce(nullif(c.snippet_title,''),c.body),1,160),l.width_pct,coalesce(ft.tags,'')
             FROM files f JOIN entries e ON e.id=f.entry_id JOIN content c ON c.rowid=e.id
             LEFT JOIN shelves s ON s.entry_id=e.id
             LEFT JOIN file_tags ft ON ft.entry_id=f.entry_id AND ft.position=f.position
             LEFT JOIN image_layout l ON l.entry_id=f.entry_id AND l.position=f.position
             WHERE ({})",
            *IMAGES
        );
        let filter = if archive {
            Filter::Archive
        } else {
            Filter::All
        };
        let mut args = Vec::new();
        append_search_in(&mut sql, &mut args, query, filter, true, true);
        sql.push_str(" ORDER BY f.entry_id DESC, f.position LIMIT ?");
        args.push(i64::try_from(limit)?.into());
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let position = row.get(1)?;
            let folder: String = row.get(2)?;
            let name = row.get::<_, String>(3)?;
            let body: String = row.get(6)?;
            let title = body
                .trim()
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches('#')
                .trim()
                .to_owned();
            items.push(GalleryItem {
                entry_id: row.get(0)?,
                position,
                created_at: row.get(5)?,
                title,
                tags: row
                    .get_ref(8)?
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
        Ok(items)
    }

    /// Save only display metadata. The file and its OCR/search index stay untouched.
    pub fn set_image_width(
        &mut self,
        id: i64,
        position: usize,
        path: &Path,
        width: Option<u8>,
    ) -> Result<()> {
        ensure!(
            width.is_none_or(|w| (15..=100).contains(&w)),
            "Неверная ширина изображения"
        );
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (folder, name): (String, String) = tx
            .query_row(
                "SELECT e.folder,f.name FROM entries e JOIN files f ON e.id=f.entry_id
             LEFT JOIN shelves s ON s.entry_id=e.id
             WHERE f.entry_id=? AND f.position=? AND s.trashed_at IS NULL",
                params![id, position],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("Изображение недоступно")?;
        ensure!(
            is_image(&name) && copy_path(&self.attachments.join(&folder), position, &name) == path,
            "Вложение изменилось"
        );
        match width {
            Some(pct) => {
                tx.execute(
                    "INSERT INTO image_layout VALUES(?,?,?)
                     ON CONFLICT(entry_id,position) DO UPDATE SET width_pct=excluded.width_pct",
                    params![id, position, pct],
                )?;
            }
            None => {
                tx.execute(
                    "DELETE FROM image_layout WHERE entry_id=? AND position=?",
                    params![id, position],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
