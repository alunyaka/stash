//! Optional, local metadata. Nothing here participates in full-text indexing,
//! revision history or Markdown export. Backups keep the SQLite tables intact.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct CaptureSource {
    pub app: String,
    pub title: String,
    pub url: String,
}

impl CaptureSource {
    pub fn is_empty(&self) -> bool {
        self.app.is_empty() && self.title.is_empty() && self.url.is_empty()
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct EntrySources {
    pub capture: CaptureSource,
    /// Attachment position and original import path, in display order.
    pub files: Vec<(usize, String)>,
}

impl EntrySources {
    pub fn is_empty(&self) -> bool {
        self.capture.is_empty() && self.files.is_empty()
    }
}

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS capture_sources (
             entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
             app TEXT NOT NULL, title TEXT NOT NULL, url TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS file_sources (
             entry_id INTEGER NOT NULL, position INTEGER NOT NULL, path TEXT NOT NULL,
             PRIMARY KEY (entry_id,position),
             FOREIGN KEY (entry_id,position) REFERENCES files(entry_id,position) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

pub(super) fn paths(db: &Connection, id: i64) -> Result<Vec<(usize, String)>> {
    let mut stmt = db.prepare_cached(
        "SELECT position,path FROM file_sources WHERE entry_id=? ORDER BY position",
    )?;
    let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// Load only for the open record, not for each search result.
    pub fn sources(&self, id: i64) -> Result<EntrySources> {
        let capture = self
            .db
            .prepare_cached("SELECT app,title,url FROM capture_sources WHERE entry_id=?")?
            .query_row([id], |r| {
                Ok(CaptureSource {
                    app: r.get(0)?,
                    title: r.get(1)?,
                    url: r.get(2)?,
                })
            })
            .optional()?
            .unwrap_or_default();
        Ok(EntrySources {
            capture,
            files: paths(&self.db, id)?,
        })
    }

    /// The file viewer needs only the current path, not sibling metadata.
    pub fn file_source(&self, id: i64, position: usize) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT path FROM file_sources WHERE entry_id=? AND position=?")?
            .query_row((id, position), |row| row.get(0))
            .optional()?)
    }

    pub fn forget_file_source(&self, id: i64, position: usize) -> Result<()> {
        self.db.execute(
            "DELETE FROM file_sources WHERE entry_id=? AND position=?",
            (id, position),
        )?;
        Ok(())
    }

    pub fn forget_sources(&self, id: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM capture_sources WHERE entry_id=?", [id])?;
        tx.execute("DELETE FROM file_sources WHERE entry_id=?", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn forget_all_sources(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch("DELETE FROM capture_sources; DELETE FROM file_sources;")?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn save(
    tx: &Transaction<'_>,
    id: i64,
    capture: Option<&CaptureSource>,
    files: &[(usize, String)],
) -> Result<()> {
    if let Some(source) = capture.filter(|s| !s.is_empty()) {
        tx.execute(
            "INSERT INTO capture_sources(entry_id,app,title,url) VALUES(?,?,?,?)",
            params![id, source.app, source.title, source.url],
        )?;
    }
    if !files.is_empty() {
        let mut stmt =
            tx.prepare_cached("INSERT INTO file_sources(entry_id,position,path) VALUES(?,?,?)")?;
        for (position, path) in files {
            stmt.execute((id, position, path))?;
        }
    }
    Ok(())
}

/// Never mistake an internal attachment for its source. Use canonical paths
/// only for the exclusion check; preserve the spelling the user imported.
pub(super) fn external_path(managed: &Path, path: &Path) -> Option<String> {
    let absolute = std::path::absolute(path).ok()?;
    if absolute.canonicalize().ok()?.starts_with(managed) {
        return None;
    }
    // Clipboard exports are disposable %TEMP%/Stash-*/<slot>/<filename>
    // copies (see file_export). They have no useful original path.
    let slot = absolute.parent()?;
    if let Some(dir) = slot.parent() {
        if dir.parent() == Some(std::env::temp_dir().as_path())
            && dir.file_name()?.to_str()?.starts_with("Stash-")
            && slot.file_name()?.to_str()?.parse::<usize>().is_ok()
        {
            return None;
        }
    }
    absolute.into_os_string().into_string().ok()
}

#[cfg(test)]
mod tests;
