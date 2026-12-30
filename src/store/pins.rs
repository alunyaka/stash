//! A note can be pinned independently in the library and in several tag views.
//! Tag names are stored as lower-case paths, just like the searchable tag index.
use super::{Catalog, Filter, Store, TagMove};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pinned_tabs (
            rank INTEGER PRIMARY KEY,
            entry_id INTEGER NOT NULL UNIQUE REFERENCES entries(id) ON DELETE CASCADE
         );
         CREATE TABLE IF NOT EXISTS note_pins (
            entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
            scope TEXT NOT NULL,
            rank INTEGER PRIMARY KEY,
            UNIQUE(entry_id, scope)
         );
         CREATE INDEX IF NOT EXISTS pins_by_scope ON note_pins(scope);
         CREATE TABLE IF NOT EXISTS tag_pins (
            path TEXT PRIMARY KEY NOT NULL CHECK (path <> ''),
            rank INTEGER NOT NULL
         );",
    )?;
    Ok(())
}

fn scopes(query: &str) -> impl Iterator<Item = &str> {
    super::query_tokens(query).filter_map(|token| token.strip_prefix('#').filter(|s| !s.is_empty()))
}

pub fn can_pin(query: &str, filter: Filter) -> bool {
    !filter.hidden() && scopes(query).nth(1).is_none()
}

/// A search within a tag retains its scope. Multiple tags are ambiguous.
pub fn pin_scope(query: &str) -> Option<&str> {
    let mut tags = scopes(query);
    let first = tags.next()?;
    tags.next().is_none().then_some(first)
}

impl Store {
    pub fn set_note_pin(&mut self, id: i64, scope: Option<&str>, on: bool) -> Result<()> {
        ensure!(scope.is_none_or(valid_path), "Неверный путь тега");
        let key = scope.unwrap_or_default().to_lowercase();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM content c JOIN entries e ON e.id=c.rowid
             WHERE c.rowid=?1 AND c.rowid NOT IN (SELECT entry_id FROM shelves)
             AND (?2='' OR instr(c.tag_keys,?3)>0 OR instr(c.tag_keys,?4)>0
                  OR (?2='tasks' AND e.syntax IS NULL AND stash_tasks(c.body))))",
            params![id, key, format!("\n{key}\n"), format!("\n{key}/")],
            |r| r.get(0),
        )?;
        ensure!(active, "Записи больше нет в этом разделе");
        if on {
            tx.execute(
                "INSERT OR IGNORE INTO note_pins(entry_id,scope) VALUES(?,?)",
                params![id, key],
            )?;
        } else {
            tx.execute(
                "DELETE FROM note_pins WHERE entry_id=? AND scope=?",
                params![id, key],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_tag_pin(&mut self, path: &str, on: bool) -> Result<()> {
        ensure!(
            !on || !crate::tags::builtin(path),
            "У встроенного тега постоянное место"
        );
        ensure!(valid_path(path), "Неверный путь тега");
        let key = path.to_lowercase();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if on {
            let active: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM content
                 WHERE rowid NOT IN (SELECT entry_id FROM shelves)
                 AND (instr(tag_keys,?)>0 OR instr(tag_keys,?)>0))",
                [format!("\n{key}\n"), format!("\n{key}/")],
                |r| r.get(0),
            )?;
            ensure!(active, "Тег не найден");
            tx.execute(
                "INSERT OR IGNORE INTO tag_pins(path,rank)
                        VALUES(?,(SELECT coalesce(max(rank),0)+1 FROM tag_pins))",
                [key],
            )?;
        } else {
            tx.execute("DELETE FROM tag_pins WHERE path=?", [key])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The target is an ID, not a row index. A search or pagination can hide
    /// other pins between the two rows, and new ones may arrive during a drag.
    pub fn reorder_note_pin(
        &mut self,
        id: i64,
        target: i64,
        scope: Option<&str>,
        after: bool,
    ) -> Result<()> {
        ensure!(scope.is_none_or(valid_path), "Неверный путь тега");
        let key = scope.unwrap_or_default().to_lowercase();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut ids, ranks): (Vec<i64>, Vec<i64>) = tx
            .prepare(
                "SELECT entry_id,rank FROM note_pins WHERE scope=?1
                 AND entry_id NOT IN (SELECT entry_id FROM shelves)
                 AND EXISTS(SELECT 1 FROM content c JOIN entries e ON e.id=c.rowid
                    WHERE c.rowid=entry_id
                    AND (?1='' OR instr(c.tag_keys,?2)>0 OR instr(c.tag_keys,?3)>0
                         OR (?1='tasks' AND e.syntax IS NULL AND stash_tasks(c.body))))
                 ORDER BY rank DESC",
            )?
            .query_map(
                params![key, format!("\n{key}\n"), format!("\n{key}/")],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        let changed = reposition(&mut ids, id, target, after)?;
        if changed.len() > 1 {
            // rank is the global primary key. Reuse only this scope's active
            // slots, vacating them first to avoid transient uniqueness conflicts.
            let mut remove = tx.prepare("DELETE FROM note_pins WHERE rank=?")?;
            let mut put = tx.prepare("INSERT INTO note_pins(entry_id,scope,rank) VALUES(?,?,?)")?;
            for i in changed.clone() {
                remove.execute([ranks[i]])?;
            }
            for i in changed {
                put.execute(params![ids[i], key, ranks[i]])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reorder_tag_pin(&mut self, path: &str, target: &str, after: bool) -> Result<()> {
        ensure!(valid_path(path) && valid_path(target), "Неверный путь тега");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let catalog = Catalog {
            tags: super::tag_index::scan_tags(&tx, true)?.paths,
            ..Catalog::default()
        };
        let mut paths = tx
            .prepare("SELECT path FROM tag_pins ORDER BY rank DESC,path")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let (slots, mut active): (Vec<_>, Vec<_>) = paths
            .iter()
            .enumerate()
            .filter(|(_, name)| catalog.contains_tag(name))
            .map(|(i, name)| (i, name.clone()))
            .unzip();
        let changed = reposition(
            &mut active,
            path.to_lowercase(),
            target.to_lowercase(),
            after,
        )?;
        if changed.len() > 1 {
            for i in changed {
                paths[slots[i]] = std::mem::take(&mut active[i]);
            }
            // A rename can leave an archived path and its replacement tied.
            // Give every path a distinct rank, keeping hidden slots in place.
            let mut put = tx.prepare("UPDATE tag_pins SET rank=?1 WHERE path=?2 AND rank<>?1")?;
            for (i, name) in paths.iter().rev().enumerate() {
                put.execute(params![i + 1, name])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

// Rotate through the gap immediately before or after the target. Dropping on
// oneself or on the current gap leaves a one-element range and needs no writes.
fn reposition<T: Eq>(
    keys: &mut [T],
    source: T,
    target: T,
    after: bool,
) -> Result<std::ops::Range<usize>> {
    let position = |key| {
        keys.iter()
            .position(|k| *k == key)
            .context("Закрепление больше недоступно")
    };
    let from = position(source)?;
    let gap = position(target)? + usize::from(after);
    if from < gap {
        keys[from..gap].rotate_left(1);
        Ok(from..gap)
    } else {
        keys[gap..=from].rotate_right(1);
        Ok(gap..from + 1)
    }
}

fn valid_path(path: &str) -> bool {
    !path.is_empty() && !path.contains(char::is_whitespace) && !path.starts_with('#')
}

pub(super) fn active_tags(db: &Connection, catalog: &Catalog) -> Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT path FROM tag_pins ORDER BY rank DESC,path")?;
    let mut rows = stmt.query([])?;
    let mut tags = Vec::new();
    while let Some(row) = rows.next()? {
        if let Ok(index) = catalog.tag_position(row.get_ref(0)?.as_str()?) {
            tags.push(catalog.tags[index].0.clone());
        }
    }
    Ok(tags)
}

pub(super) fn reconcile_notes(tx: &Transaction<'_>, change: Option<&TagMove>) -> Result<()> {
    if let Some(plan) = change {
        let key = plan.from().to_lowercase();
        // Vacate the whole branch first, including moves like a/a/a → a/a → a.
        // Archived and trashed notes retain their own original tag scopes.
        let moved = tx
            .prepare(
                "DELETE FROM note_pins WHERE entry_id NOT IN (SELECT entry_id FROM shelves)
             AND (scope=? OR instr(scope,?)=1) RETURNING entry_id,scope,rank",
            )?
            .query_map(params![key, format!("{key}/")], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, path, rank) in moved {
            if let Some(to) = plan.remap(&path).filter(|s| !s.is_empty()) {
                tx.execute(
                    "INSERT INTO note_pins(entry_id,scope,rank) VALUES(?,?,?)
                     ON CONFLICT(entry_id,scope) DO UPDATE SET rank=max(rank,excluded.rank)",
                    params![id, to.to_lowercase(), rank],
                )?;
            }
        }
    }
    // Removing an assignment can also remove the last child of an implicit
    // parent. Do not resurrect such pins when the same name is used later.
    tx.execute(
        "DELETE FROM note_pins WHERE scope<>'' AND NOT EXISTS(
             SELECT 1 FROM content c WHERE c.rowid=note_pins.entry_id AND
             (instr(c.tag_keys,char(10)||scope||char(10))>0 OR instr(c.tag_keys,char(10)||scope||'/')>0))",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
