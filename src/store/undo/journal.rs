//! Keep the affected portion of the link graph alongside a one-step undo.
//! A task may disappear when a tag turns its parent into a snippet. Capture
//! the bindings before SQLite deletes the edges and tombstones the names.
use super::*;

#[derive(Default)]
pub(super) struct RemovedLinks {
    nodes: Vec<(i64, i64, String, i64)>,
    edges: Vec<(i64, i64)>,
    names: Vec<(i64, String, Option<i64>)>,
    first_tasks: Vec<(i64, i64)>,
    added_edges: Vec<(i64, i64)>,
}

// Temporary triggers run on this connection only, in the same transaction as
// the edit. A rollback therefore also rolls back the journal. Save bindings
// of edited sources too: refresh can discard those after the edit commits.
pub(super) fn begin(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS undo_nodes(id INTEGER PRIMARY KEY, entry_id, kind, slot);
         CREATE TEMP TABLE IF NOT EXISTS undo_edges(source, destination);
         CREATE TEMP TABLE IF NOT EXISTS undo_names(source, name, node, PRIMARY KEY(source,name));
         CREATE TEMP TABLE IF NOT EXISTS undo_first_tasks(node PRIMARY KEY, slot);
         CREATE TEMP TABLE IF NOT EXISTS undo_added_edges(source, destination);
         DELETE FROM temp.undo_first_tasks;
         DELETE FROM temp.undo_added_edges;
         DELETE FROM temp.undo_nodes;
         DELETE FROM temp.undo_edges;
         DELETE FROM temp.undo_names;
         CREATE TEMP TRIGGER IF NOT EXISTS undo_wiki_delete BEFORE DELETE ON main.wiki_nodes BEGIN
           INSERT INTO undo_nodes VALUES(old.id,old.entry_id,old.kind,old.slot);
           INSERT INTO undo_edges SELECT source,destination FROM wiki_edges
             WHERE source=old.id OR destination=old.id ORDER BY rowid;
           INSERT INTO undo_names SELECT source,name,node FROM wiki_names WHERE node=old.id
             ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER IF NOT EXISTS undo_wiki_name BEFORE UPDATE OF node ON main.wiki_names BEGIN
           INSERT INTO undo_names VALUES(old.source,old.name,old.node) ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER IF NOT EXISTS undo_wiki_edge AFTER INSERT ON main.wiki_edges BEGIN
           INSERT INTO undo_added_edges VALUES(new.source,new.destination);
         END;
         CREATE TEMP TRIGGER IF NOT EXISTS undo_wiki_source AFTER INSERT ON main.versions BEGIN
           INSERT INTO undo_first_tasks SELECT id,slot FROM wiki_nodes
             WHERE entry_id=new.entry_id AND kind='task' ORDER BY slot LIMIT 1
             ON CONFLICT DO NOTHING;
           INSERT INTO undo_names SELECT source,name,node FROM wiki_names WHERE source=new.entry_id
             ON CONFLICT DO NOTHING;
         END;",
    )?;
    Ok(())
}

pub(super) fn finish(db: &Connection) -> Result<RemovedLinks> {
    db.execute_batch(
        "DROP TRIGGER temp.undo_wiki_delete;
         DROP TRIGGER temp.undo_wiki_edge;
         DROP TRIGGER temp.undo_wiki_name;
         DROP TRIGGER temp.undo_wiki_source;",
    )?;
    let mut saved = RemovedLinks::default();
    let mut stmt = db.prepare(
        "SELECT node,slot FROM temp.undo_first_tasks
        WHERE node NOT IN (SELECT id FROM temp.undo_nodes)",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        saved.first_tasks.push((row.get(0)?, row.get(1)?));
    }
    let mut stmt = db.prepare("DELETE FROM temp.undo_added_edges RETURNING source,destination")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        saved.added_edges.push((row.get(0)?, row.get(1)?));
    }
    let mut stmt = db.prepare("DELETE FROM temp.undo_nodes RETURNING id,entry_id,kind,slot")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        saved
            .nodes
            .push((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
    }
    let mut stmt = db.prepare("DELETE FROM temp.undo_edges RETURNING source,destination")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        saved.edges.push((row.get(0)?, row.get(1)?));
    }
    let mut stmt = db.prepare("DELETE FROM temp.undo_names RETURNING source,name,node")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        saved.names.push((row.get(0)?, row.get(1)?, row.get(2)?));
    }
    Ok(saved)
}

impl RemovedLinks {
    pub(super) fn restore(self, tx: &rusqlite::Transaction<'_>) -> Result<()> {
        // Promoting a checklist can combine a referenced note and an already
        // referenced first checkbox. Undo the copied edges and give that
        // checkbox its original identity before re-creating the note node.
        for pair in self.added_edges {
            tx.prepare_cached("DELETE FROM wiki_edges WHERE source=? AND destination=?")?
                .execute(pair)?;
        }
        for (node, slot) in self.first_tasks {
            tx.prepare_cached(
                "UPDATE wiki_nodes SET kind='task',slot=? WHERE id=? AND kind='entry'",
            )?
            .execute((slot, node))?;
        }
        // IDs may already have been reused (e.g. by opening another item).
        // Map them to fresh identities before restoring either end of an edge.
        let mut ids = HashMap::new();
        for (old, entry, kind, slot) in self.nodes {
            let id: i64 = tx
                .prepare_cached(
                    "INSERT INTO wiki_nodes(entry_id,kind,slot) VALUES(?,?,?) RETURNING id",
                )?
                .query_row((entry, kind, slot), |row| row.get(0))?;
            ids.insert(old, id);
        }
        let current = |old| ids.get(&old).copied().unwrap_or(old);
        for (from, to) in self.edges {
            tx.prepare_cached("INSERT INTO wiki_edges(source,destination) VALUES(?,?)")?
                .execute((current(from), current(to)))?;
        }
        for (source, name, node) in self.names {
            tx.prepare_cached(
                "INSERT INTO wiki_names(source,name,node) VALUES(?,?,?)
                 ON CONFLICT(source,name) DO UPDATE SET node=excluded.node",
            )?
            .execute((source, name, node.map(current)))?;
        }
        Ok(())
    }
}
