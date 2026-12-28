//! Manual labels always form the prefix of the merged, searchable tag list.
//! Keep their count so a manual tag survives deletion of its inline occurrence.
use super::Catalog;
use crate::tags::MAX_DEPTH;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashSet};

pub(super) struct TagIndex {
    pub labels: String,
    pub keys: String,
    pub manual_count: usize,
    pub syntax: Option<&'static str>,
}

impl TagIndex {
    pub fn new(body: &str, manual: &[String]) -> Self {
        let mut seen = HashSet::new();
        let mut names: Vec<_> = manual
            .iter()
            .flat_map(|s| s.split_whitespace())
            .map(|t| t.trim_start_matches('#'))
            .filter(|t| !t.is_empty() && seen.insert(t.to_lowercase()))
            .map(str::to_owned)
            .collect();
        let manual_count = names.len();
        // A snippet is literal. Source lines such as #include, YARA counts
        // and task-like strings are not additional tags or reminders.
        let mut syntax = crate::snippets::manual(&names);
        if syntax.is_none() {
            let inline = crate::tags::inline(body);
            syntax = crate::snippets::manual(&inline);
            names.extend(
                inline
                    .into_iter()
                    .filter(|t| syntax.is_none() || crate::snippets::is_snippet(t))
                    .filter(|t| seen.insert(t.to_lowercase())),
            );
        }
        let labels = names.join("\n");
        let keys = format!("\n{}\n", labels.to_lowercase());
        Self {
            labels,
            keys,
            manual_count,
            syntax,
        }
    }

    pub fn apply(&self, tx: &rusqlite::Transaction<'_>, id: i64, body: &str) -> Result<()> {
        super::versions::remember(
            tx,
            id,
            body,
            self.syntax.is_none().then_some(""),
            &self.labels,
            self.manual_count,
        )?;
        super::links::move_tasks(tx, id, body, self.syntax.is_some())?;
        let n = tx.execute(
            "UPDATE entries SET manual_tag_count=?,syntax=? WHERE id=?",
            params![self.manual_count, self.syntax, id],
        )?;
        ensure!(n == 1, "Запись не найдена");
        if self.syntax.is_none() {
            super::reminders::transfer_claim(tx, id, body)?;
        }
        let n = tx.execute(
            "UPDATE content SET body=?,tags=?,tag_keys=?,
                snippet_title=CASE WHEN ? IS NULL THEN '' ELSE snippet_title END WHERE rowid=?",
            params![body, self.labels, self.keys, self.syntax, id],
        )?;
        ensure!(n == 1, "Запись не найдена");
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Branch {
    path: String,
    count: usize,
    last_entry: Option<i64>,
    children: BTreeMap<String, Branch>,
}

impl Branch {
    pub(super) fn add(&mut self, entry: i64, tag: &str) {
        let mut node = self;
        for (level, segment) in tag.splitn(MAX_DEPTH, '/').enumerate() {
            let parent = &node.path;
            node = node
                .children
                .entry(segment.to_lowercase())
                .or_insert_with(|| Self {
                    path: if level == 0 {
                        segment.to_owned()
                    } else {
                        format!("{parent}/{segment}")
                    },
                    ..Self::default()
                });
            // Entries arrive one at a time. Siblings and explicit ancestors
            // in the same note contribute just once to each shared parent.
            if node.last_entry != Some(entry) {
                node.last_entry = Some(entry);
                node.count += 1;
            }
        }
    }

    pub(super) fn flatten(self, tags: &mut Vec<(String, usize)>) {
        if !self.path.is_empty() {
            tags.push((self.path, self.count));
        }
        for child in self.children.into_values() {
            child.flatten(tags);
        }
    }
}

pub(super) fn catalog_tags(db: &Connection) -> Result<Vec<(String, usize)>> {
    Ok(scan_tags(db, false)?.paths)
}

pub(super) struct Tagged {
    pub entries: usize,
    pub paths: Vec<(String, usize)>,
}

pub(super) fn scan_tags(db: &Connection, active: bool) -> Result<Tagged> {
    let mut tree = Branch::default();
    let mut stmt = db.prepare(if active {
        "SELECT rowid,tags FROM content WHERE tags <> ''
         AND rowid NOT IN (SELECT entry_id FROM shelves) ORDER BY rowid"
    } else {
        "SELECT rowid,tags FROM content WHERE tags <> '' ORDER BY rowid"
    })?;
    let mut rows = stmt.query([])?;
    let mut entries = 0;
    while let Some(row) = rows.next()? {
        // Count each tagged entry once, regardless of how many branches it uses.
        entries += 1;
        let id = row.get(0)?;
        for tag in row.get_ref(1)?.as_str()?.lines() {
            tree.add(id, tag);
        }
    }
    let mut paths = Vec::new();
    tree.flatten(&mut paths);
    Ok(Tagged { entries, paths })
}

impl Catalog {
    /// In preorder the first child immediately follows its parent.
    pub fn has_children(&self, index: usize) -> bool {
        let Some((path, _)) = self.tags.get(index) else {
            return false;
        };
        self.tags
            .get(index + 1)
            .and_then(|(next, _)| next.strip_prefix(path.as_str()))
            .is_some_and(|suffix| suffix.starts_with('/'))
    }

    pub fn contains_tag(&self, path: &str) -> bool {
        self.tag_position(path).is_ok()
    }

    pub fn is_parent(&self, path: &str) -> bool {
        self.tag_position(path).is_ok_and(|i| self.has_children(i))
    }

    pub(super) fn tag_position(&self, path: &str) -> std::result::Result<usize, usize> {
        let key = path.to_lowercase();
        // Compare whole segments in the same order as the tree, not raw paths.
        self.tags.binary_search_by(|(name, _)| {
            name.to_lowercase()
                .splitn(MAX_DEPTH, '/')
                .cmp(key.splitn(MAX_DEPTH, '/'))
        })
    }
}

/// In 0.1.3 all tags were manual. A NULL count retains this interpretation.
/// Alter the schema and index old hashtags in one recoverable transaction.
pub(super) fn upgrade(db: &mut Connection) -> Result<()> {
    let column: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('entries') WHERE name='manual_tag_count')",
        [],
        |r| r.get(0),
    )?;
    if column {
        return Ok(());
    }

    let tx = db.transaction()?;
    tx.execute(
        "ALTER TABLE entries ADD COLUMN manual_tag_count INTEGER",
        [],
    )?;
    // Do not mutate FTS5 while scanning it, or buffer the entire library in memory.
    let ids = tx
        .prepare("SELECT rowid FROM content WHERE instr(body, '#') > 0")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    for id in ids {
        let (body, old): (String, String) =
            tx.query_row("SELECT body,tags FROM content WHERE rowid=?", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let manual: Vec<_> = old.lines().map(str::to_owned).collect();
        let index = TagIndex::new(&body, &manual);
        if index.labels != old {
            index.apply(&tx, id, &body)?;
        }
    }
    tx.commit()?;
    Ok(())
}
