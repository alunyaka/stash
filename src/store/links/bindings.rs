//! Keep IDs only for referenced objects. A wiki name belongs to the object
//! it resolved to when used, even after a rename. Removing the destination
//! leaves the name unresolved until no source still uses it.
use super::{tasks, Target};
use crate::store::{Attachment, Incoming};
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::HashMap;

pub(in crate::store) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS wiki_nodes (
             id INTEGER PRIMARY KEY,
             entry_id INTEGER NOT NULL REFERENCES entries ON DELETE CASCADE,
             kind TEXT NOT NULL, slot INTEGER NOT NULL,
             UNIQUE(entry_id, kind, slot)
         );
         CREATE TABLE IF NOT EXISTS recent_items (
             id INTEGER PRIMARY KEY,
             node INTEGER NOT NULL UNIQUE REFERENCES wiki_nodes ON DELETE CASCADE
         );
         CREATE TABLE IF NOT EXISTS visit_settings (
             id INTEGER PRIMARY KEY CHECK(id=1),enabled INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO visit_settings VALUES(1,1);
         CREATE TABLE IF NOT EXISTS file_bookmarks (
             node INTEGER NOT NULL REFERENCES wiki_nodes ON DELETE CASCADE,
             line INTEGER NOT NULL CHECK (line > 0),
             PRIMARY KEY (node, line)
         );
         CREATE TABLE IF NOT EXISTS wiki_names (
             source INTEGER NOT NULL REFERENCES entries ON DELETE CASCADE,
             name TEXT NOT NULL,
             node INTEGER REFERENCES wiki_nodes ON DELETE SET NULL,
             PRIMARY KEY (source, name)
         );
         CREATE INDEX IF NOT EXISTS wiki_names_node ON wiki_names(node);
         CREATE TABLE IF NOT EXISTS wiki_edges (
             source INTEGER NOT NULL REFERENCES wiki_nodes ON DELETE CASCADE,
             destination INTEGER NOT NULL REFERENCES wiki_nodes ON DELETE CASCADE,
             PRIMARY KEY (source, destination)
         );
         CREATE INDEX IF NOT EXISTS wiki_edges_dest ON wiki_edges(destination);
         CREATE TABLE IF NOT EXISTS wiki_edge_lines (
             source INTEGER NOT NULL, destination INTEGER NOT NULL,
             line INTEGER NOT NULL CHECK(line > 0),
             PRIMARY KEY (source, destination),
             FOREIGN KEY (source, destination) REFERENCES wiki_edges ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

impl Target {
    fn address(self) -> (i64, &'static str, usize) {
        match self {
            Self::Note(id) | Self::Snippet(id) => (id, "entry", 0),
            Self::Task(id, marker) => (id, "task", marker),
            Self::File(id, position) => (id, "file", position),
        }
    }

    pub(super) fn entry(self) -> i64 {
        self.address().0
    }

    pub(super) fn check(self, tx: &Transaction<'_>) -> Result<()> {
        let (entry, _, slot) = self.address();
        let valid = tx.query_row(
            "SELECT e.syntax IS NOT NULL,c.body,
                EXISTS(SELECT 1 FROM files WHERE entry_id=e.id AND position=?2),c.tags
             FROM entries e JOIN content c ON e.id=c.rowid
             WHERE e.id=?1 AND e.id NOT IN (SELECT entry_id FROM shelves)",
            params![entry, slot],
            |r| {
                let snippet: bool = r.get(0)?;
                let body = r.get_ref(1)?.as_str()?;
                Ok(match self {
                    Self::Note(_) => {
                        !snippet && tasks::note_with_labels(body, r.get_ref(3)?.as_str()?)
                    }
                    Self::Snippet(_) => snippet,
                    Self::Task(..) => {
                        !snippet && tasks::lines(body).any(|(range, _)| range.start == slot)
                    }
                    Self::File(..) => r.get(2)?,
                })
            },
        );
        ensure!(
            valid.optional()?.unwrap_or(false),
            "Объект ссылки больше недоступен"
        );
        Ok(())
    }

    pub(super) fn node(self, tx: &Transaction<'_>) -> Result<i64> {
        let addr = self.address();
        tx.prepare_cached(
            "INSERT INTO wiki_nodes(entry_id,kind,slot) VALUES(?,?,?) ON CONFLICT DO NOTHING",
        )?
        .execute(addr)?;
        Ok(tx
            .prepare_cached("SELECT id FROM wiki_nodes WHERE entry_id=? AND kind=? AND slot=?")?
            .query_row(addr, |r| r.get(0))?)
    }
}

pub(in crate::store) fn connect_snippet(
    tx: &Transaction<'_>,
    id: i64,
    target: Target,
    line: Option<usize>,
) -> Result<()> {
    target.check(tx)?;
    let source = Target::Snippet(id).node(tx)?;
    let destination = target.node(tx)?;
    tx.execute(
        "INSERT INTO wiki_edges(source,destination) VALUES(?,?)",
        [source, destination],
    )?;
    if let Some(n) = line {
        ensure!(
            matches!(target, Target::File(..)) && n > 0,
            "Некорректная строка файла"
        );
        tx.execute(
            "INSERT INTO wiki_edge_lines(source,destination,line) VALUES(?,?,?)",
            params![source, destination, n],
        )?;
    }
    Ok(())
}

pub(super) fn set_link(
    db: &Connection,
    source: Target,
    destination: Target,
    active: bool,
) -> Result<()> {
    ensure!(source != destination, "Нельзя выбрать тот же объект");
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    source.check(&tx)?;
    destination.check(&tx)?;
    let sql = if active {
        "INSERT INTO wiki_edges(source,destination) VALUES(?,?) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM wiki_edges WHERE source=? AND destination=?"
    };
    tx.execute(sql, [source.node(&tx)?, destination.node(&tx)?])?;
    tx.commit()?;
    Ok(())
}

pub(super) fn nodes(tx: &Transaction<'_>) -> Result<HashMap<i64, Target>> {
    let mut stmt = tx.prepare(
        "SELECT n.id,n.entry_id,n.kind,n.slot,e.syntax IS NOT NULL
         FROM wiki_nodes n JOIN entries e ON n.entry_id=e.id
         WHERE n.entry_id NOT IN (SELECT entry_id FROM shelves)",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = HashMap::new();
    while let Some(r) = rows.next()? {
        let id = r.get(1)?;
        let target = match r.get_ref(2)?.as_str()? {
            "file" => Target::File(id, r.get(3)?),
            "task" => Target::Task(id, r.get(3)?),
            "entry" if r.get(4)? => Target::Snippet(id),
            "entry" => Target::Note(id),
            _ => continue,
        };
        out.insert(r.get(0)?, target);
    }
    Ok(out)
}

// Allow swaps and cycles by temporarily moving slots out of the live range.
// Never let a different task or attachment inherit a vacated position.
fn relocate(tx: &Transaction<'_>, id: i64, kind: &str, map: &HashMap<usize, usize>) -> Result<()> {
    let mut query =
        tx.prepare_cached("SELECT id,slot FROM wiki_nodes WHERE entry_id=? AND kind=?")?;
    let old = query
        .query_map((id, kind), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, usize>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut change = tx.prepare_cached("UPDATE wiki_nodes SET slot=? WHERE id=?")?;
    let mut moved = Vec::new();
    for (node, slot) in old {
        if let Some(&next) = map.get(&slot) {
            if next != slot {
                change.execute((-node, node))?;
                moved.push((next, node));
            }
        } else {
            tx.execute("DELETE FROM wiki_nodes WHERE id=?", [node])?;
        }
    }
    for pair in moved {
        change.execute(pair)?;
    }
    Ok(())
}

pub(in crate::store) fn move_files(
    tx: &Transaction<'_>,
    id: i64,
    old: &[Attachment],
    new: &[Incoming],
) -> Result<HashMap<usize, usize>> {
    // The editor passes the path of any retained original. Two different
    // files can have identical display names and sizes, so don't match by name.
    let mut slots = HashMap::new();
    for (i, input) in new.iter().enumerate() {
        if let Incoming::File(path) = input {
            slots.entry(path).or_insert(i);
        }
    }
    let map = old
        .iter()
        .enumerate()
        .filter_map(|(i, f)| Some((i, *slots.get(&f.path)?)))
        .collect();
    relocate(tx, id, "file", &map)?;
    Ok(map)
}

// An entry and a first checkbox may already have independent links when
// a checklist is explicitly promoted. Keep both sets on the single card.
fn promote(tx: &Transaction<'_>, id: i64, marker: usize) -> Result<()> {
    let overlap: Option<(i64, i64)> = tx
        .query_row(
            "SELECT e.id,t.id FROM wiki_nodes e JOIN wiki_nodes t USING(entry_id)
         WHERE e.entry_id=? AND e.kind='entry' AND t.kind='task' AND t.slot=?",
            (id, marker),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((entry, task)) = overlap {
        tx.execute("UPDATE wiki_names SET node=? WHERE node=?", (task, entry))?;
        tx.execute(
            "INSERT OR IGNORE INTO wiki_edges
                    SELECT ?1,destination FROM wiki_edges WHERE source=?2 AND destination<>?1
                    UNION ALL SELECT source,?1 FROM wiki_edges WHERE destination=?2 AND source<>?1",
            (task, entry),
        )?;
        tx.execute("INSERT OR IGNORE INTO wiki_edge_lines
                    SELECT ?1,destination,line FROM wiki_edge_lines WHERE source=?2 AND destination<>?1",
                    (task, entry))?;
        tx.execute(
            "UPDATE OR IGNORE recent_items SET node=? WHERE node=?",
            (task, entry),
        )?;
        tx.execute("DELETE FROM wiki_nodes WHERE id=?", [entry])?;
    } else {
        tx.execute(
            "UPDATE wiki_nodes SET kind='task',slot=? WHERE entry_id=? AND kind='entry'",
            (marker, id),
        )?;
    }
    Ok(())
}

pub(in crate::store) fn move_tasks(
    tx: &Transaction<'_>,
    id: i64,
    body: &str,
    tags: &crate::store::TagIndex,
) -> Result<()> {
    let linked_tasks: Option<bool> = tx
        .prepare_cached(
            "SELECT max(kind='task') FROM wiki_nodes
             WHERE entry_id=? AND kind IN ('entry','task')",
        )?
        .query_row([id], |r| r.get(0))?;
    let Some(linked_tasks) = linked_tasks else {
        return Ok(());
    };
    let snippet = tags.syntax.is_some();
    let next = if snippet {
        None
    } else {
        tasks::primary_marker(body, tags.labels.lines().any(tasks::builtin))
    };
    // Plain editor saves and snippet edits never need to read back the
    // whole old body unless individual checkboxes have incoming links.
    if !linked_tasks {
        if let Some(marker) = next {
            promote(tx, id, marker)?;
        } else if !snippet && body.trim().is_empty() {
            tx.execute(
                "DELETE FROM wiki_nodes WHERE entry_id=? AND kind='entry'",
                [id],
            )?;
        }
        return Ok(());
    }
    let (old, old_labels): (String, String) =
        tx.query_row("SELECT body,tags FROM content WHERE rowid=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let prior = tasks::primary_marker(&old, old_labels.lines().any(tasks::builtin));
    // Rename the node itself: bindings, edges, line numbers and recents are
    // keyed by node ID, so a type change does not invalidate any of them.
    if let Some(marker) = prior.filter(|_| next.is_none()) {
        tx.execute(
            "UPDATE wiki_nodes SET kind='entry',slot=0 WHERE entry_id=? AND kind='task' AND slot=?",
            (id, marker),
        )?;
    }
    if !snippet && body.trim().is_empty() {
        tx.execute(
            "DELETE FROM wiki_nodes WHERE entry_id=? AND kind='entry'",
            [id],
        )?;
    }
    if snippet {
        tx.execute(
            "DELETE FROM wiki_nodes WHERE entry_id=? AND kind='task'",
            [id],
        )?;
        return Ok(());
    }
    if old != body {
        let before = tasks::parse(id, &old, &[]);
        let after = tasks::parse(id, body, &[]);
        relocate_tasks(tx, id, &before, &after, prior.zip(next))?;
    }
    if let Some(marker) = next.filter(|_| prior.is_none()) {
        promote(tx, id, marker)?;
    }
    Ok(())
}

fn relocate_tasks(
    tx: &Transaction<'_>,
    id: i64,
    before: &[tasks::Task],
    after: &[tasks::Task],
    parent: Option<(usize, usize)>,
) -> Result<()> {
    let mut map = HashMap::new();
    let mut taken = vec![false; after.len()];
    // Renaming the parent and adding a subtask in the same edit must not
    // transfer all links to a child that happens to have the former title.
    if let Some((from, to)) = parent.filter(|_| !after.is_empty()) {
        map.insert(from, to);
        taken[0] = true;
    }
    // Prefer siblings left in place. Otherwise ticking one of two
    // identically named tasks would swap the links between them.
    if before.len() == after.len() {
        for (i, (a, b)) in before.iter().zip(after).enumerate() {
            if a.source == b.source {
                map.insert(a.marker, b.marker);
                taken[i] = true;
            }
        }
    }
    // Then match moved lines, then titles (e.g. ticked, rescheduled
    // or retagged tasks). A single unmatched pair is a rename.
    for exact in [true, false] {
        let key: fn(&tasks::Task) -> &str = if exact { |t| &t.source } else { |t| &t.title };
        let mut positions = HashMap::new();
        for (i, task) in after.iter().enumerate().rev() {
            if !taken[i] {
                positions.entry(key(task)).or_insert_with(Vec::new).push(i);
            }
        }
        for task in before {
            if let std::collections::hash_map::Entry::Vacant(slot) = map.entry(task.marker) {
                if let Some(next) = positions.get_mut(key(task)).and_then(Vec::pop) {
                    taken[next] = true;
                    slot.insert(after[next].marker);
                }
            }
        }
    }
    if before.len() == after.len() && map.len() + 1 == before.len() {
        if let (Some(a), Some(i)) = (
            before.iter().find(|t| !map.contains_key(&t.marker)),
            taken.iter().position(|v| !*v),
        ) {
            map.insert(a.marker, after[i].marker);
        }
    }
    relocate(tx, id, "task", &map)
}
