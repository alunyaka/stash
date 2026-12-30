//! A file can have its own tags in addition to the ones inherited from its
//! parent. Keep them on the attachment slot, separate from the note's FTS row.
use super::*;
use rusqlite::{Transaction, TransactionBehavior};

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS file_tags (
            entry_id INTEGER NOT NULL,
            position INTEGER NOT NULL,
            tags TEXT NOT NULL,
            tag_keys TEXT NOT NULL,
            PRIMARY KEY(entry_id,position),
            FOREIGN KEY(entry_id,position) REFERENCES files(entry_id,position) ON DELETE CASCADE
         )",
    )?;
    Ok(())
}

fn labels<'a>(values: impl Iterator<Item = &'a str>) -> Result<String> {
    let mut seen = HashSet::new();
    let mut tags = Vec::new();
    for tag in values {
        let tag = tag.trim_start_matches('#');
        if tag.is_empty() || !seen.insert(tag.to_lowercase()) {
            continue;
        }
        ensure!(
            !crate::snippets::is_snippet(tag)
                && !tasks::builtin(tag)
                && crate::tags::task_child(tag).is_none(),
            "Теги #tasks и #snippets задают тип записи. Выберите для файла обычные теги."
        );
        ensure!(
            !tag.split('/').any(str::is_empty) && !tag.chars().any(char::is_control),
            "В теге есть пустой уровень или недопустимый символ"
        );
        tags.push(tag);
    }
    Ok(tags.join("\n"))
}

// Only nonempty sets have a row. Delete + insert also lets the one-step
// undo journal capture just the affected slots, not every tag in the library.
pub(super) fn write(tx: &Transaction<'_>, id: i64, pos: usize, labels: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM file_tags WHERE entry_id=? AND position=?")?
        .execute((id, pos))?;
    if !labels.is_empty() {
        tx.prepare_cached(
            "INSERT INTO file_tags(entry_id,position,tags,tag_keys) VALUES(?,?,?,?)",
        )?
        .execute((id, pos, labels, format!("\n{}\n", labels.to_lowercase())))?;
    }
    Ok(())
}

impl Store {
    /// Verify both the attachment identity and its original labels: a stale
    /// dialog must never rename tags on a different file occupying this slot.
    pub fn set_file_tags(&mut self, item: &GalleryItem, raw: &str) -> Result<()> {
        let tags = labels(raw.split(|c: char| c.is_whitespace() || c == ','))?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (id, pos) = (item.entry_id, item.position);
        let (folder, name, original): (String, String, String) = tx
            .query_row(
                "SELECT e.folder,f.name,coalesce(t.tags,'')
                 FROM files f JOIN entries e ON f.entry_id=e.id
                 LEFT JOIN file_tags t ON t.entry_id=f.entry_id AND t.position=f.position
                 LEFT JOIN shelves s ON s.entry_id=e.id
                 WHERE f.entry_id=? AND f.position=? AND s.trashed_at IS NULL",
                (id, pos),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .context("Вложение недоступно")?;
        ensure!(
            copy_path(&self.folder_path(&folder)?, pos, &name) == item.file.path
                && original.lines().eq(item.tags.iter().map(String::as_str)),
            "Файл или его теги изменились. Откройте файл заново."
        );
        if tags != original {
            write(&tx, id, pos, &tags)?;
            tag_icons::reconcile(&tx, None)?;
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn for_entry(db: &Connection, id: i64) -> Result<Vec<(usize, String)>> {
    let mut stmt = db
        .prepare_cached("SELECT position,tags FROM file_tags WHERE entry_id=? ORDER BY position")?;
    let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn collect(db: &Connection, active: bool, tree: &mut tag_index::Branch) -> Result<()> {
    // The negative rowid distinguishes a tagged file from a note. Sibling tags
    // on the same file count once per ancestor, as they do on notes.
    let mut stmt = db.prepare_cached(
        "SELECT -rowid,tags FROM file_tags
         WHERE NOT ? OR entry_id NOT IN (SELECT entry_id FROM shelves) ORDER BY entry_id,position",
    )?;
    let mut rows = stmt.query([active])?;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        for tag in row.get_ref(1)?.as_str()?.lines() {
            tree.add(id, tag);
        }
    }
    Ok(())
}

pub(super) fn remap(tx: &Transaction<'_>, plan: &TagMove) -> Result<usize> {
    let key = plan.from().to_lowercase();
    let affected = tx
        .prepare(
            "SELECT entry_id,position,tags FROM file_tags
             WHERE entry_id NOT IN (SELECT entry_id FROM shelves)
             AND (instr(tag_keys,?)>0 OR instr(tag_keys,?)>0)",
        )?
        .query_map((format!("\n{key}\n"), format!("\n{key}/")), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, usize>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, pos, old) in &affected {
        let updated = old
            .lines()
            .map(|t| plan.remap(t).unwrap_or_else(|| t.into()))
            .collect::<Vec<_>>();
        write(tx, *id, *pos, &labels(updated.iter().map(String::as_str))?)?;
    }
    Ok(affected.len())
}

// The quick finder combines tag filters with its regular FTS and source
// predicates. Keep attachment hits separate so a match on a single slot does
// not offer the parent record or its siblings for one-click pasting.
pub(super) fn matching(
    db: &Connection,
    query: &str,
    limit: i64,
    mut visit: impl FnMut(i64, usize, i64, &str),
) -> Result<()> {
    let Ok((plain, sources)) = global_search::split_sources(query) else {
        return Ok(());
    };
    let mut sql = String::from(
        "SELECT ft.entry_id,ft.position,-ft.rowid,ft.tags FROM file_tags ft
         JOIN entries e ON e.id=ft.entry_id JOIN content c ON c.rowid=e.id
         LEFT JOIN shelves s ON s.entry_id=e.id WHERE 1",
    );
    let mut args = Vec::new();
    sources.append_sql(&mut sql, &mut args);
    append_search_in(&mut sql, &mut args, &plain, Filter::All, true, true);
    sql.push_str(" ORDER BY ft.entry_id DESC,ft.position LIMIT ?");
    args.push(limit.into());
    let mut stmt = db.prepare_cached(&sql)?;
    let mut rows = stmt.query(params_from_iter(args))?;
    while let Some(row) = rows.next()? {
        visit(
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get_ref(3)?.as_str()?,
        );
    }
    Ok(())
}

impl Store {
    pub fn matching_file_tags(&self, query: &str, limit: usize) -> Result<Vec<(i64, usize)>> {
        let mut result = Vec::new();
        matching(
            &self.db,
            query,
            i64::try_from(limit)?,
            |entry, pos, _, _| result.push((entry, pos)),
        )?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
