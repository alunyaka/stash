//! Retain only parsed metadata, never whole note bodies or file contents.
//! The connection-local change set is updated by the writing transaction.
//! Reopening, relocating, switching consumers or an external commit invalidates
//! the cursor. In those cases the next refresh reads a fresh snapshot.
use super::*;
use crate::store::{is_image, tag_index, Catalog};
use rusqlite::{Connection, Transaction};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct LibraryIndex {
    cursor: Option<(i64, i64)>,
    entries: BTreeMap<i64, Parsed>,
    #[cfg(test)]
    parsed: usize,
}

#[derive(Default)]
struct Parsed {
    tags: String,
    starred: bool,
    nodes: Vec<Node>,
    files_start: usize,
    images: usize,
    mentions: Vec<Mention>,
    tasks: Vec<tasks::Task>,
    embedded: Vec<i64>,
}

struct Node {
    target: Target,
    title: String,
    context: String,
    preview: Arc<str>,
    headings: Option<Arc<[String]>>,
}

pub(super) struct Mention {
    pub source: Target,
    pub label: String,
    pub excerpt: Arc<str>,
}

fn preview(text: &str) -> Arc<str> {
    let end = text.char_indices().nth(360).map_or(text.len(), |(i, _)| i);
    text[..end].into()
}

impl Parsed {
    fn add(&mut self, target: Target, title: String, context: String, preview: Arc<str>) {
        self.nodes.push(Node {
            target,
            title: if title.is_empty() {
                target.qualifier()
            } else {
                title
            },
            context,
            preview,
            headings: None,
        });
    }

    fn from_row(row: &rusqlite::Row<'_>) -> Result<Self> {
        let id = row.get(0)?;
        let body = row.get_ref(2)?.as_str()?;
        let mut item = Self {
            tags: row.get(4)?,
            starred: row.get(6)?,
            nodes: Vec::with_capacity(1),
            ..Self::default()
        };
        let context = item
            .tags
            .lines()
            .next()
            .map(|s| format!("#{}", short(s)))
            .unwrap_or_else(|| format!("№{id}"));
        if row.get::<_, bool>(1)? {
            let source = Target::Snippet(id);
            let name = row.get_ref(3)?.as_str()?;
            let title = if name.is_empty() {
                body.trim_start().lines().next().unwrap_or_default()
            } else {
                name
            };
            item.add(source, short(title), context, preview(body));
            for (offset, label) in snippet_labels(body) {
                item.mentions.push(Mention {
                    source,
                    label: label.to_owned(),
                    excerpt: Links::sentence(body, offset),
                });
            }
        } else {
            let main = tasks::primary_marker(body, item.tags.lines().any(tasks::builtin));
            let note = (main.is_none() && !body.trim().is_empty()).then_some(Target::Note(id));
            if let Some(t) = note {
                item.embedded = crate::store::embedded::blocks(body)
                    .into_iter()
                    .map(|(_, id)| id)
                    .collect();
                item.add(t, heading(body), context, preview(body.trim_start()));
                if body.contains(['#', '-', '=']) {
                    let titles = crate::markup::outline(body)
                        .into_iter()
                        .map(|section| section.title)
                        .filter(|s| {
                            !s.trim().is_empty() && !s.contains(['[', ']', '|', '\n', '\r'])
                        })
                        .collect::<Vec<_>>();
                    if !titles.is_empty() {
                        item.nodes[0].headings = Some(titles.into());
                    }
                }
            }
            if body.contains("[ ]") || body.contains("[X]") || body.contains("[x]") {
                let manual = tasks::manual_tags(&item.tags, row.get(5)?)?;
                let mut tasks = tasks::parse(id, body, &manual);
                if main.is_some() && tasks.len() > 1 {
                    let parent = heading(&tasks[0].title);
                    for child in &mut tasks[1..] {
                        child.note.clone_from(&parent);
                    }
                }
                item.nodes.reserve_exact(tasks.len());
                for task in &tasks {
                    let mut detail = if note.is_some() {
                        item.nodes[0].title.clone()
                    } else if main.is_some_and(|marker| marker != task.marker) {
                        task.note.clone()
                    } else if let Some(tag) = task.tags.first() {
                        format!("#{}", short(tag))
                    } else {
                        String::new()
                    };
                    if task.done || task.due.is_some() {
                        if !detail.is_empty() {
                            detail.push_str(" · ");
                        }
                        if task.done {
                            detail.push_str("Завершена");
                        } else if let Some(day) = task.due {
                            detail.push_str(&day.format("%d.%m.%Y").to_string());
                        }
                    }
                    item.add(
                        Target::Task(id, task.marker),
                        heading(&task.title),
                        detail,
                        if main == Some(task.marker) {
                            preview(body)
                        } else {
                            preview(&task.title)
                        },
                    );
                }
                item.tasks = tasks;
            }
            // Mentions on checkbox lines belong to that task, not its parent.
            for (range, label) in spans(body) {
                let i = item
                    .tasks
                    .partition_point(|t| t.marker + t.source.len() <= range.start);
                let source = item
                    .tasks
                    .get(i)
                    .filter(|t| t.marker <= range.start)
                    .map(|t| Target::Task(id, t.marker))
                    .or(note)
                    .or_else(|| main.map(|marker| Target::Task(id, marker)));
                if let Some(source) = source {
                    item.mentions.push(Mention {
                        source,
                        label: label.to_owned(),
                        excerpt: Links::sentence(body, range.start),
                    });
                }
            }
        }
        item.files_start = item.nodes.len();
        Ok(item)
    }

    fn add_file(&mut self, row: &rusqlite::Row<'_>) -> Result<()> {
        let id = row.get(0)?;
        let context = self
            .nodes
            .first()
            .filter(|n| !matches!(n.target, Target::File(..)))
            .map(|n| n.title.clone())
            .unwrap_or_else(|| format!("№{id}"));
        let target = Target::File(id, row.get(1)?);
        let name = row.get_ref(2)?.as_str()?;
        self.images += usize::from(is_image(name));
        let preview = format!("{} байт  ·  {}", row.get::<_, u64>(3)?, context);
        self.add(target, short(name), context, preview.into());
        Ok(())
    }
}

fn install(db: &Connection) -> Result<()> {
    // All body/tag/title edits also update entries.manual_tag_count or syntax.
    // OCR only updates the FTS file_text field, which is not part of this index.
    db.execute_batch(
        "CREATE TEMP TABLE snapshot_cursor(token INTEGER NOT NULL);
         INSERT INTO snapshot_cursor VALUES(random());
         CREATE TEMP TABLE snapshot_dirty(id INTEGER PRIMARY KEY,starred INTEGER);
         CREATE TEMP TRIGGER snapshot_star AFTER UPDATE OF starred ON main.entries BEGIN
           INSERT INTO snapshot_dirty VALUES(new.id,new.starred)
             ON CONFLICT(id) DO UPDATE SET starred=excluded.starred WHERE starred IS NOT NULL;
         END;",
    )?;
    for (table, key) in [
        ("entries", "id"),
        ("files", "entry_id"),
        ("shelves", "entry_id"),
    ] {
        for (action, row) in [("INSERT", "new"), ("UPDATE", "new"), ("DELETE", "old")] {
            // NULL means a full reparse is needed. A star-only change may
            // update a pending star, but cannot override a pending reparse.
            let fields = if table == "entries" && action == "UPDATE" {
                " OF manual_tag_count,syntax,folder"
            } else {
                ""
            };
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER snapshot_{table}_{action} AFTER {action}{fields} ON main.{table} BEGIN
                   INSERT INTO snapshot_dirty VALUES({row}.{key},NULL)
                     ON CONFLICT(id) DO UPDATE SET starred=NULL;
                 END;"
            ))?;
        }
    }
    Ok(())
}

const ENTRIES: &str = "SELECT e.id,e.syntax IS NOT NULL,c.body,coalesce(c.snippet_title,''),c.tags,e.manual_tag_count,e.starred
    FROM content c JOIN entries e ON e.id=c.rowid
    WHERE e.id NOT IN (SELECT entry_id FROM shelves)";
const FILES: &str = "SELECT entry_id,position,name,size FROM files";

impl LibraryIndex {
    pub(super) fn read_all(&mut self, tx: &Transaction<'_>) -> Result<()> {
        self.entries.clear();
        let mut stmt = tx.prepare(&format!("{ENTRIES} ORDER BY c.rowid"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            self.entries.insert(row.get(0)?, Parsed::from_row(row)?);
        }
        #[cfg(test)]
        {
            self.parsed += self.entries.len();
        }
        let mut stmt = tx.prepare(&format!("{FILES} ORDER BY entry_id,position"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(item) = self.entries.get_mut(&row.get::<_, i64>(0)?) {
                item.add_file(row)?;
            }
        }
        Ok(())
    }

    fn read_dirty(&mut self, tx: &Transaction<'_>) -> Result<()> {
        let mut ids = tx.prepare("SELECT id,starred FROM temp.snapshot_dirty")?;
        let mut rows = ids.query([])?;
        let mut stmt = tx.prepare_cached(&format!("{ENTRIES} AND c.rowid=?"))?;
        let mut files =
            tx.prepare_cached(&format!("{FILES} WHERE entry_id=? ORDER BY position"))?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            if let Some(starred) = r.get(1)? {
                if let Some(entry) = self.entries.get_mut(&id) {
                    entry.starred = starred;
                }
                continue;
            }
            let mut matching = stmt.query([id])?;
            if let Some(row) = matching.next()? {
                let mut item = Parsed::from_row(row)?;
                #[cfg(test)]
                {
                    self.parsed += 1;
                }
                let mut attached = files.query([id])?;
                while let Some(row) = attached.next()? {
                    item.add_file(row)?;
                }
                self.entries.insert(id, item);
            } else {
                self.entries.remove(&id);
            }
        }
        Ok(())
    }

    pub(super) fn links(&self, tx: &Transaction<'_>) -> Result<Links> {
        // Preserve the public ordering: notes and their tasks newest first,
        // followed by files newest first and by position within each note.
        let count = self.entries.values().map(|item| item.nodes.len()).sum();
        let mut links = Links {
            items: Vec::with_capacity(count),
            positions: HashMap::with_capacity(count),
            previews: HashMap::with_capacity(count),
            ..Default::default()
        };
        let entries = self.entries.values().rev();
        let main = entries.clone().flat_map(|e| &e.nodes[..e.files_start]);
        let files = entries.clone().flat_map(|e| &e.nodes[e.files_start..]);
        for node in main.chain(files) {
            links.positions.insert(node.target, links.items.len());
            links.items.push(Item {
                target: node.target,
                title: node.title.clone(),
                label: String::new(),
                context: node.context.clone(),
            });
            links.previews.insert(node.target, node.preview.clone());
            if let Some(titles) = &node.headings {
                links.headings.insert(node.target, titles.clone());
            }
        }
        // Re-evaluate name collisions, newly resolvable references, moved
        // slots, tombstones and manual edges against the entire active graph.
        links.connect(tx, entries.flat_map(|e| &e.mentions))?;
        for (&id, entry) in &self.entries {
            if let Some(Target::Task(_, marker)) = entry.nodes.first().map(|n| n.target) {
                if let Some(t) = entry.tasks.first() {
                    links.blocks.insert(
                        id,
                        TaskBlock {
                            marker,
                            done: t.done,
                            date: t.due.or(t.deadline),
                            time: t.time,
                        },
                    );
                }
            }
            for &task in &entry.embedded {
                let Some(Target::Task(_, marker)) = self
                    .entries
                    .get(&task)
                    .and_then(|e| e.nodes.first())
                    .map(|n| n.target)
                else {
                    continue;
                };
                let parents = links.task_parents.entry(task).or_default();
                if parents.contains(&id) {
                    continue;
                }
                parents.push(id);
                let labels = links.inherited.entry(task).or_default();
                for label in entry.tags.lines().filter(|s| !crate::tags::builtin(s)) {
                    if !labels
                        .iter()
                        .any(|old| old.to_lowercase() == label.to_lowercase())
                    {
                        labels.push(label.to_owned());
                    }
                }
                let source = Target::Note(id);
                let dest = Target::Task(task, marker);
                if !links
                    .from
                    .get(&source)
                    .is_some_and(|targets| targets.contains(&dest))
                {
                    links.connect_pair(source, dest);
                }
            }
        }
        Ok(links)
    }

    /// Select the agenda without removing checkboxes from the Markdown
    /// parser. Raw checkboxes are still addressable by old wiki links.
    pub fn checkboxes(&self, id: i64) -> &[tasks::Task] {
        self.entries.get(&id).map_or(&[], |entry| &entry.tasks)
    }

    pub fn agenda(&self, links: &Links, tasks: &mut Vec<tasks::Task>, catalog: &mut Catalog) {
        tasks.retain_mut(|task| {
            let Some(entry) = self.entries.get(&task.entry_id) else {
                return false;
            };
            let primary = entry
                .nodes
                .first()
                .is_some_and(|n| n.target == Target::Task(task.entry_id, task.marker));
            if primary {
                catalog.count = catalog.count.saturating_sub(1);
                catalog.starred = catalog.starred.saturating_sub(usize::from(entry.starred));
                catalog.untagged = catalog
                    .untagged
                    .saturating_sub(usize::from(entry.tags.lines().all(crate::tags::builtin)));
                for label in links.inherited_tags(task.entry_id) {
                    if !task
                        .inherited_tags
                        .iter()
                        .chain(&task.tags)
                        .any(|old| old.to_lowercase() == label.to_lowercase())
                    {
                        task.inherited_tags.push(label.to_owned());
                    }
                }
            }
            crate::store::embedded::scheduled(task, primary)
        });
    }

    fn catalog(&self, db: &Connection) -> Result<Catalog> {
        let mut catalog = Catalog {
            count: self.entries.len(),
            ..Default::default()
        };
        let mut tree = tag_index::Branch::default();
        for (&id, entry) in &self.entries {
            match entry.nodes.first().map(|n| n.target) {
                Some(Target::Note(_)) => catalog.notes += 1,
                Some(Target::Snippet(_)) => catalog.snippets += 1,
                _ => {}
            }
            catalog.images += entry.images;
            catalog.files += entry.nodes.len() - entry.files_start;
            catalog.starred += usize::from(entry.starred);
            catalog.untagged += usize::from(entry.tags.lines().all(crate::tags::builtin));
            for tag in entry.tags.lines() {
                tree.add(id, tag);
            }
        }
        crate::store::file_tags::collect(db, true, &mut tree)?;
        tree.flatten(&mut catalog.tags);
        catalog.finish(db)
    }

    fn sync(&mut self, tx: &Transaction<'_>) -> Result<(i64, i64)> {
        let previous = self.cursor.take();
        if !tx
            .prepare_cached("SELECT 1 FROM sqlite_temp_schema WHERE name='snapshot_cursor'")?
            .exists([])?
        {
            install(tx)?;
        }
        let version: i64 = tx.pragma_query_value(None, "data_version", |row| row.get(0))?;
        let token: i64 = tx.query_row("SELECT token FROM temp.snapshot_cursor", [], |row| {
            row.get(0)
        })?;
        if previous == Some((token, version)) {
            self.read_dirty(tx)?;
        } else {
            self.read_all(tx)?;
        }
        tx.execute("DELETE FROM temp.snapshot_dirty", [])?;
        let next = tx.query_row(
            "UPDATE temp.snapshot_cursor SET token=random() RETURNING token",
            [],
            |row| row.get(0),
        )?;
        Ok((next, version))
    }
}

impl Store {
    /// One consistent snapshot for the editor, search and sidebar. The cursor
    /// stays invalid if any read, binding update or transaction commit fails.
    pub fn refresh_index(
        &self,
        cache: &mut LibraryIndex,
    ) -> Result<(Links, Vec<tasks::Task>, Catalog)> {
        let tx = self.db.unchecked_transaction()?;
        let next = cache.sync(&tx)?;
        let links = cache.links(&tx)?;
        let catalog = cache.catalog(&tx)?;
        let tasks = cache
            .entries
            .values()
            .rev()
            .flat_map(|e| e.tasks.iter().cloned())
            .collect();
        tx.commit()?;
        cache.cursor = Some(next);
        Ok((links, tasks, catalog))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming, ShelfAction};
    use Target::*;

    fn note(text: &str) -> Draft {
        Draft {
            body: text.to_owned(),
            ..Default::default()
        }
    }

    fn check(db: &Store, index: &mut LibraryIndex, changed: usize) -> Result<Links> {
        let before = index.parsed;
        let (links, tasks, catalog) = db.refresh_index(index)?;
        assert_eq!(index.parsed - before, changed);
        assert_eq!(tasks, db.tasks()?);
        assert_eq!(catalog, db.catalog()?);
        // An anchor may have just acquired its first persisted spelling.
        // Compare resolved public results, not the internal alias cache.
        let full = db.links()?;
        assert_eq!(links.items(), full.items());
        assert_eq!(links.manual, full.manual);
        assert_eq!(links.missing, full.missing);
        assert_eq!(links.from, full.from);
        assert_eq!(links.to, full.to);
        assert_eq!(links.sentences, full.sentences);
        assert_eq!(links.previews, full.previews);
        assert_eq!(links.headings, full.headings);
        for label in full.names.keys() {
            assert_eq!(links.destination(label), full.destination(label));
        }
        Ok(links)
    }

    #[test]
    fn refresh_parses_changed_notes_only_and_rebinds_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut index = LibraryIndex::default();
        for n in 0..100 {
            db.insert(&note(&format!("# Запись {n} #проект/{n}")))?;
        }
        let src = db.insert(&note("Обзор\n[[Назначение#Детали]] [[Дело]]"))?;
        let initial = check(&db, &mut index, 101)?;
        assert!(initial.unresolved(Note(src)));
        check(&db, &mut index, 0)?;
        let dest = db.insert(&note("# Назначение\n## Детали\n- [ ] Дело #проект"))?;
        let linked = check(&db, &mut index, 1)?;
        assert!(!linked.unresolved(Note(src)));
        assert!(Arc::ptr_eq(
            &initial.previews[&Note(src)],
            &linked.previews[&Note(src)]
        ));
        db.set_tags(dest, &["Работа/Сегодня".into()])?;
        check(&db, &mut index, 1)?;
        db.set_tag_pin("Работа", true)?;
        check(&db, &mut index, 0)?;
        let task = db.tasks()?.remove(0);
        db.set_link(Note(src), Task(dest, task.marker), true)?;
        check(&db, &mut index, 0)?;
        db.set_task_done(&task, true)?;
        check(&db, &mut index, 1)?;
        let (_, point) = db.reversible(|db| db.add_tag_to_entries(&[dest], "snippets/python"))?;
        assert!(check(&db, &mut index, 1)?.unresolved(Note(src)));
        db.undo_change(point.unwrap())?;
        assert!(check(&db, &mut index, 1)?.manual(Note(src), Task(dest, task.marker)));
        db.update(dest, &note("# Новое имя\n## Детали\n- [x] Дело"))?;
        let links = check(&db, &mut index, 1)?;
        assert_eq!(
            links.resolve("Назначение#Детали").unwrap().target,
            Note(dest)
        );
        db.insert(&note("# Назначение"))?;
        check(&db, &mut index, 1)?;
        db.change_shelf(&[dest], ShelfAction::Archive, 100)?;
        assert!(check(&db, &mut index, 0)?.unresolved(Note(src)));
        db.change_shelf(&[dest], ShelfAction::Unarchive, 101)?;
        check(&db, &mut index, 1)?;
        db.change_shelf(&[dest], ShelfAction::Trash, 102)?;
        check(&db, &mut index, 0)?;
        db.change_shelf(&[dest], ShelfAction::Purge, 103)?;
        check(&db, &mut index, 0)?;
        Ok(())
    }

    #[test]
    fn refresh_sees_files_but_skips_ocr_and_rolled_back_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut index = LibraryIndex::default();
        let id = db.insert(&note("Заметка"))?;
        check(&db, &mut index, 1)?;
        db.append_quick(
            id,
            &Draft {
                files: vec![Incoming::Png(vec![0])],
                ..Default::default()
            },
        )?;
        let links = check(&db, &mut index, 1)?;
        assert!(links.get(File(id, 0)).is_some());
        let job = db.next_image()?.unwrap();
        db.save_ocr(&job, Ok("Пример".into()))?;
        check(&db, &mut index, 0)?;
        db.rename_file(id, 0, &job.path, "График.png")?;
        assert!(check(&db, &mut index, 1)?.resolve("График.png").is_some());
        db.set_starred(id, true)?;
        check(&db, &mut index, 0)?;
        db.set_starred(id, false)?;
        db.set_starred(id, true)?;
        check(&db, &mut index, 0)?;
        assert!(db
            .add_tag_to_entries(&[id, i64::MAX], "snippets/python")
            .is_err());
        check(&db, &mut index, 0)?;
        db.set_starred(id, false)?;
        db.update(id, &note("Изменения"))?;
        db.set_starred(id, true)?;
        assert!(check(&db, &mut index, 1)?.get(File(id, 0)).is_none());
        Ok(())
    }

    #[test]
    fn refresh_reloads_after_connection_switch_and_external_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let mut first = LibraryIndex::default();
        let mut other = LibraryIndex::default();
        let id = db.insert(&note("Первая"))?;
        db.insert(&note("Вторая"))?;
        check(&db, &mut first, 2)?;
        db.set_tags(id, &["Работа".to_owned()])?;
        check(&db, &mut other, 2)?;
        check(&db, &mut first, 2)?;
        let mut writer = Store::open(dir.path())?;
        writer.update(id, &note("Другое соединение"))?;
        check(&db, &mut first, 2)?;
        check(&writer, &mut first, 2)?;
        let other_dir = tempfile::tempdir()?;
        let db = Store::open(other_dir.path())?;
        assert!(check(&db, &mut first, 0)?.items().is_empty());
        Ok(())
    }
}
