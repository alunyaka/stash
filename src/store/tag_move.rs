//! Dragging a branch changes metadata and the corresponding Markdown in one transaction.
use super::{tag_index, Catalog, Store, TagIndex};
use crate::tags::{self, MAX_DEPTH};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction, TransactionBehavior};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagMove {
    from: String,
    to: String,
    key: String,
    depth: usize,
    count: usize,
}

impl TagMove {
    pub fn from(&self) -> &str {
        &self.from
    }

    pub fn to(&self) -> &str {
        &self.to
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// Compare whole segments, then retain the original spelling of the suffix.
    /// A lowercased prefix can have a different byte length from the original.
    pub fn remap(&self, path: &str) -> Option<String> {
        let end = path
            .match_indices('/')
            .nth(self.depth - 1)
            .map_or(path.len(), |(i, _)| i);
        (path[..end].to_lowercase() == self.key).then(|| format!("{}{}", self.to, &path[end..]))
    }
}

fn depth(path: &str) -> usize {
    path.split('/').take(MAX_DEPTH + 1).count()
}

impl Catalog {
    /// Resolve the source and destination in the displayed tree, including
    /// implicit nodes. An empty destination is the root of the tag tree.
    pub fn tag_move(&self, from: &str, parent: &str) -> Result<TagMove> {
        let index = self
            .tag_position(from)
            .ok()
            .context("Исходный тег не найден")?;
        let (from, count) = &self.tags[index];
        let parent = if parent.is_empty() {
            ""
        } else {
            let i = self
                .tag_position(parent)
                .ok()
                .context("Родительский тег не найден")?;
            &self.tags[i].0
        };
        ensure!(
            !from.split('/').any(str::is_empty)
                && (parent.is_empty() || !parent.split('/').any(str::is_empty)),
            "В пути тега есть пустой уровень"
        );
        ensure!(
            parent != from
                && !parent
                    .strip_prefix(from.as_str())
                    .is_some_and(|s| s.starts_with('/')),
            "Нельзя перенести тег в себя или в его дочерний тег"
        );
        let (old_parent, name) = from.rsplit_once('/').unwrap_or(("", from));
        ensure!(old_parent != parent, "Тег уже находится здесь");
        let to = if parent.is_empty() {
            name.to_owned()
        } else {
            format!("{parent}/{name}")
        };
        let source_depth = depth(from);
        let target_depth = depth(&to);
        ensure!(
            source_depth <= MAX_DEPTH && target_depth <= MAX_DEPTH,
            "Вложенность тегов ограничена {MAX_DEPTH} уровнями"
        );

        // All normal ancestors are in the catalog. The final level can also
        // contain a compressed suffix of an unusually deep imported path.
        let occupied = self.tag_position(&to).is_ok()
            || (target_depth == MAX_DEPTH && {
                let prefix = format!("{}/", to.to_lowercase());
                let i = self.tag_position(&prefix).unwrap_or_else(|i| i);
                self.tags
                    .get(i)
                    .is_some_and(|(s, _)| s.to_lowercase().starts_with(&prefix))
            });
        ensure!(!occupied, "Тег #{to} уже существует");

        // Descendants are contiguous in preorder and share the parent's spelling.
        for (path, _) in &self.tags[index + 1..] {
            let Some(suffix) = path
                .strip_prefix(from.as_str())
                .and_then(|s| s.strip_prefix('/'))
            else {
                break;
            };
            ensure!(
                target_depth + depth(suffix) <= MAX_DEPTH,
                "После переноса будет больше {MAX_DEPTH} уровней тегов"
            );
        }
        Ok(TagMove {
            from: from.clone(),
            to,
            key: from.to_lowercase(),
            depth: source_depth,
            count: *count,
        })
    }
}

impl Store {
    pub fn move_tag(&mut self, plan: &TagMove) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A capture after the drag but before confirmation may introduce a collision.
        let current = Catalog {
            tags: tag_index::catalog_tags(&tx)?,
            ..Catalog::default()
        };
        let parent = plan.to.rsplit_once('/').map_or("", |(parent, _)| parent);
        ensure!(
            &current.tag_move(plan.from(), parent)? == plan,
            "Список тегов изменился. Повторите перенос."
        );

        // Finish the FTS5 scan before writing, and only buffer row IDs.
        let ids = tx
            .prepare(
                "SELECT rowid FROM content
                 WHERE instr(tag_keys, ?) > 0 OR instr(tag_keys, ?) > 0 ORDER BY rowid",
            )?
            .query_map(
                params![format!("\n{}\n", plan.key), format!("\n{}/", plan.key)],
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        ensure!(
            ids.len() == plan.count,
            "Список записей изменился. Повторите перенос."
        );
        for &id in &ids {
            move_entry(&tx, plan, id).with_context(|| format!("Запись №{id}"))?;
        }
        tx.commit()?;
        Ok(ids.len())
    }
}

fn move_entry(tx: &Transaction<'_>, plan: &TagMove, id: i64) -> Result<()> {
    let (body, labels, manual_count): (String, String, Option<usize>) = tx.query_row(
        "SELECT c.body, c.tags, e.manual_tag_count FROM content c
         JOIN entries e ON e.id=c.rowid WHERE e.id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let renamed = |tag: &str| plan.remap(tag).unwrap_or_else(|| tag.to_owned());
    let expected: Vec<_> = labels.lines().map(renamed).collect();
    let manual = expected
        .get(..manual_count.unwrap_or(expected.len()))
        .context("Повреждены данные тегов")?;
    let rewritten = tags::rewrite(&body, |tag| plan.remap(tag));
    // A valid child such as #topic/abc may become a color or a directive when
    // moved to the root. Check every occurrence, even repeats and manual tags.
    if body != rewritten {
        let wanted = tags::occurrences(&body).map(|span| renamed(&body[span]));
        let actual = tags::occurrences(&rewritten).map(|span| &rewritten[span]);
        ensure!(
            wanted.eq(actual),
            "После переноса #{} перестанет распознаваться как тег в тексте",
            plan.to
        );
    }
    let index = TagIndex::new(&rewritten, manual);
    ensure!(
        index.manual_count == manual.len()
            && index.labels.lines().eq(expected.iter().map(String::as_str)),
        "Перенос изменил бы другие теги записи"
    );
    index.apply(tx, id, &rewritten)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming};
    use std::fs;

    fn note(db: &mut Store, body: &str) -> Result<i64> {
        db.insert(&Draft {
            body: body.to_owned(),
            ..Draft::default()
        })
    }

    #[test]
    fn moves_manual_and_inline_subtrees_without_reimporting_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let log = tmp.path().join("server.log");
        fs::write(&log, "timeout")?;
        let id = db.insert(&Draft {
            body: "#РАБОТА/Код, #работа! #Работа/Код\n`#Работа` #Работать #Иное/Работа".into(),
            files: vec![Incoming::File(log)],
            tags: vec!["Работа".into(), "Работа/Сеть".into()],
            starred: true,
        })?;
        let old = db.search("timeout #Работа", true, 1)?.remove(0);
        note(&mut db, "#работа/Сеть/Сервер")?;
        note(&mut db, "#Архив/Счета")?;
        let plan = db.catalog()?.tag_move("работа", "АРХИВ")?;
        assert_eq!(plan.from(), "Работа");
        assert_eq!(plan.to(), "Архив/Работа");
        assert_eq!(plan.count(), 2);
        assert_eq!(
            plan.remap("Работа/код").as_deref(),
            Some("Архив/Работа/код")
        );
        assert_eq!(plan.remap("работать"), None);
        assert_eq!(plan.remap("иное/Работа"), None);
        assert_eq!(db.move_tag(&plan)?, 2);
        drop(db);

        let db = Store::open(tmp.path())?;
        let new = db.search("timeout #архив/работа/код", true, 1)?.remove(0);
        assert_eq!(
            new.body,
            "#Архив/Работа/Код, #Архив/Работа! #Архив/Работа/Код\n`#Работа` #Работать #Иное/Работа"
        );
        assert_eq!(new.manual_tags(), ["Архив/Работа", "Архив/Работа/Сеть"]);
        assert_eq!((new.id, new.created_at), (id, old.created_at));
        assert_eq!(new.files[0].path, old.files[0].path);
        assert_eq!(fs::read_to_string(&new.files[0].path)?, "timeout");
        assert!(db.search_tags("#работа", false, 10, true)?.is_empty());
        assert_eq!(db.search("#архив/работа/сеть/сервер", false, 5)?.len(), 1);
        Ok(())
    }

    #[test]
    fn implicit_nodes_can_move_to_root_and_collisions_are_rechecked() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#Team/App/Notes #Team/App/Logs")?;
        note(&mut db, "#Next/Group")?;
        let to_root = db.catalog()?.tag_move("TEAM/App", "")?;
        assert_eq!(db.move_tag(&to_root)?, 1);
        assert_eq!(
            db.search("#app/notes", false, 1)?[0].body,
            "#App/Notes #App/Logs"
        );
        let plan = db.catalog()?.tag_move("App", "Next")?;
        note(&mut db, "#Next/APP/Unexpected")?;
        assert!(db.move_tag(&plan).is_err());
        assert_eq!(db.search("#app/notes", false, 1)?.len(), 1);
        Ok(())
    }

    #[test]
    fn rejects_cycles_noops_collisions_and_excess_depth() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#work/app/child #home/APP/other #leaf")?;
        let parent = vec!["dir"; MAX_DEPTH - 1].join("/");
        note(&mut db, &format!("#{parent}"))?;
        let catalog = db.catalog()?;
        for (from, to) in [
            ("work", ""),
            ("work/app", "WORK"),
            ("work", "Work"),
            ("work", "WORK/app/child"),
            ("work/App", "home"),
            ("work", "missing"),
            ("gone", "work"),
            ("", "work"),
            ("work/app", parent.as_str()),
        ] {
            assert!(catalog.tag_move(from, to).is_err(), "{from} -> {to}");
        }
        assert!(catalog.tag_move("leaf", &parent).is_ok());
        note(&mut db, &format!("#{parent}/LEAF/extra"))?;
        assert!(db.catalog()?.tag_move("leaf", &parent).is_err());
        Ok(())
    }

    #[test]
    fn sqlite_failure_reverts_earlier_records_and_their_index() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#source/path")?;
        note(&mut db, "#source #target")?;
        let plan = db.catalog()?.tag_move("source", "target")?;
        db.db.execute_batch(
            "CREATE TEMP TRIGGER stop_move BEFORE UPDATE ON entries WHEN OLD.id=2
             BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )?;
        assert!(db.move_tag(&plan).is_err());
        drop(db);
        let db = Store::open(tmp.path())?;
        assert_eq!(db.search("#source/path", false, 1)?[0].body, "#source/path");
        assert!(db.search("target #source/path", false, 1)?.is_empty());
        assert_eq!(db.catalog()?.tag_move("source", "target")?, plan);
        Ok(())
    }

    #[test]
    fn ambiguous_inline_color_rolls_back_all_prior_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#src/abc/detail")?;
        db.insert(&Draft {
            body: "Второй #src/abc".into(),
            tags: vec!["src/abc".into()],
            ..Draft::default()
        })?;
        let plan = db.catalog()?.tag_move("src/abc", "")?;
        let err = db.move_tag(&plan).unwrap_err();
        assert!(format!("{err:#}").contains("распознаваться"));
        assert_eq!(
            db.search("#src/abc/detail", false, 1)?[0].body,
            "#src/abc/detail"
        );
        assert_eq!(
            db.search("#src/abc", false, 1)?[0].manual_tags(),
            ["src/abc"]
        );
        assert!(db.search_tags("#abc", false, 10, true)?.is_empty());
        Ok(())
    }
}
