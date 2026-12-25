//! Tag tree edits change metadata and the corresponding Markdown in one transaction.
use super::{tag_index, Catalog, Store, TagIndex};
use crate::tags::{self, MAX_DEPTH};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction, TransactionBehavior};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Move,
    Rename,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagMove {
    change: Change,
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

    /// The new path, or the parent receiving children on deletion ("" for root).
    pub fn to(&self) -> &str {
        &self.to
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn is_delete(&self) -> bool {
        self.change == Change::Delete
    }

    /// None preserves the path, Some("") removes it. Compare whole segments,
    /// retaining suffix spelling even if lowercasing changes the byte length.
    pub fn remap(&self, path: &str) -> Option<String> {
        let end = path
            .match_indices('/')
            .nth(self.depth - 1)
            .map_or(path.len(), |(i, _)| i);
        if path[..end].to_lowercase() != self.key {
            return None;
        }
        if self.is_delete() && end == path.len() {
            return Some(String::new());
        }
        if self.to.is_empty() {
            return Some(path[end + 1..].to_owned());
        }
        Some(format!("{}{}", self.to, &path[end..]))
    }
}

fn depth(path: &str) -> usize {
    if path.is_empty() {
        return 0;
    }
    path.split('/').take(MAX_DEPTH + 1).count()
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

impl Catalog {
    /// Resolve the source and destination in the displayed tree, including
    /// implicit nodes. An empty destination is the root of the tag tree.
    pub fn tag_move(&self, from: &str, parent: &str) -> Result<TagMove> {
        let index = self.source_index(from)?;
        let from = &self.tags[index].0;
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
            parent != from
                && !parent
                    .strip_prefix(from.as_str())
                    .is_some_and(|s| s.starts_with('/')),
            "Нельзя перенести тег в себя или в его дочерний тег"
        );
        let (old_parent, name) = split(from);
        ensure!(old_parent != parent, "Тег уже находится здесь");
        self.plan(index, Change::Move, join(parent, name))
    }

    pub fn tag_rename(&self, from: &str, name: &str) -> Result<TagMove> {
        let index = self.source_index(from)?;
        let (parent, old_name) = split(&self.tags[index].0);
        let name = name.trim();
        let name = name.strip_prefix('#').unwrap_or(name);
        ensure!(
            name.chars().any(char::is_alphanumeric)
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                && !name.starts_with('-')
                && !name.ends_with('-'),
            "Введите одно имя из букв, цифр, подчёркиваний и внутренних дефисов"
        );
        ensure!(old_name != name, "У тега уже такое имя");
        self.plan(index, Change::Rename, join(parent, name))
    }

    pub fn tag_delete(&self, from: &str) -> Result<TagMove> {
        let index = self.source_index(from)?;
        let (parent, _) = split(&self.tags[index].0);
        self.plan(index, Change::Delete, parent.to_owned())
    }

    fn source_index(&self, from: &str) -> Result<usize> {
        self.tag_position(from)
            .ok()
            .context("Исходный тег не найден")
    }

    // The final catalog level can contain a compressed suffix of an unusually
    // deep imported path, so an existing branch might not have a visible node.
    fn has_compressed_children(&self, path: &str) -> bool {
        if depth(path) != MAX_DEPTH {
            return false;
        }
        let prefix = format!("{}/", path.to_lowercase());
        let i = self.tag_position(&prefix).unwrap_or_else(|i| i);
        self.tags
            .get(i)
            .is_some_and(|(s, _)| s.to_lowercase().starts_with(&prefix))
    }

    fn check_free(&self, path: &str, source: usize) -> Result<()> {
        // The source slot is vacated, including a rename changing just its case.
        ensure!(
            !self.tag_position(path).is_ok_and(|i| i != source)
                && !self.has_compressed_children(path),
            "Тег #{path} уже существует"
        );
        Ok(())
    }

    fn plan(&self, index: usize, change: Change, to: String) -> Result<TagMove> {
        let (from, count) = &self.tags[index];
        ensure!(
            !from.split('/').any(str::is_empty)
                && (to.is_empty() || !to.split('/').any(str::is_empty)),
            "В пути тега есть пустой уровень"
        );
        let source_depth = depth(from);
        let target_depth = depth(&to);
        ensure!(
            source_depth <= MAX_DEPTH
                && target_depth <= MAX_DEPTH
                && !self.has_compressed_children(from),
            "Вложенность тегов ограничена {MAX_DEPTH} уровнями"
        );
        if change != Change::Delete {
            self.check_free(&to, index)?;
        }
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
                "После изменения будет больше {MAX_DEPTH} уровней тегов"
            );
            if change == Change::Delete {
                // Check each promoted branch, including implicit children. At
                // MAX_DEPTH its first segment can be part of a compressed suffix.
                if !suffix.contains('/') || source_depth + 1 == MAX_DEPTH {
                    let child = suffix.split('/').next().unwrap();
                    ensure!(!child.is_empty(), "В пути тега есть пустой уровень");
                    self.check_free(&join(&to, child), index)?;
                }
            }
        }
        Ok(TagMove {
            change,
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
        self.apply_tag_change(plan)
    }

    pub fn apply_tag_change(&mut self, plan: &TagMove) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A capture before confirmation can introduce new entries or collisions.
        let current = Catalog {
            tags: tag_index::catalog_tags(&tx)?,
            ..Catalog::default()
        };
        let (parent, name) = split(plan.to());
        let fresh = match plan.change {
            Change::Move => current.tag_move(plan.from(), parent)?,
            Change::Rename => current.tag_rename(plan.from(), name)?,
            Change::Delete => current.tag_delete(plan.from())?,
        };
        ensure!(
            &fresh == plan,
            "Список тегов изменился. Повторите действие."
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
            "Список записей изменился. Повторите действие."
        );
        for &id in &ids {
            change_entry(&tx, plan, id).with_context(|| format!("Запись №{id}"))?;
        }
        tx.commit()?;
        Ok(ids.len())
    }
}

fn change_entry(tx: &Transaction<'_>, plan: &TagMove, id: i64) -> Result<()> {
    let (body, labels, manual_count, has_files): (String, String, Option<usize>, bool) = tx
        .query_row(
            "SELECT c.body, c.tags, e.manual_tag_count, e.folder IS NOT NULL FROM content c
             JOIN entries e ON e.id=c.rowid WHERE e.id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    let renamed = |tag: &str| plan.remap(tag).unwrap_or_else(|| tag.to_owned());
    let mut expected: Vec<_> = labels.lines().map(renamed).collect();
    // Split the old manual prefix before discarding deleted labels. Otherwise
    // the first inline tag would silently become a permanent manual tag.
    let manual_count = expected
        .get(..manual_count.unwrap_or(expected.len()))
        .context("Повреждены данные тегов")?
        .iter()
        .filter(|tag| !tag.is_empty())
        .count();
    expected.retain(|tag| !tag.is_empty());
    let manual = &expected[..manual_count];
    let mut rewritten = tags::rewrite(&body, |tag| plan.remap(tag));
    if plan.is_delete() && !has_files && rewritten.trim().is_empty() {
        rewritten = tags::demote(&body, |tag| plan.remap(tag).is_some_and(|s| s.is_empty()));
    }
    // A valid child such as #topic/abc may become a color or a directive when
    // moved to the root. Check every occurrence, even repeats and manual tags.
    if body != rewritten {
        let wanted = tags::occurrences(&body)
            .map(|span| renamed(&body[span]))
            .filter(|tag| !tag.is_empty());
        let actual = tags::occurrences(&rewritten).map(|span| &rewritten[span]);
        ensure!(
            wanted.eq(actual),
            "После изменения #{} теги в тексте будут распознаваться неверно",
            plan.from
        );
    }
    let index = TagIndex::new(&rewritten, manual);
    ensure!(
        index.manual_count == manual.len()
            && index.labels.lines().eq(expected.iter().map(String::as_str)),
        "Изменение затронуло бы другие теги записи"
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
        note(&mut db, &format!("#{parent}/existing"))?;
        let catalog = db.catalog()?;
        assert!(catalog.tag_move("leaf", &parent).is_err());
        assert!(catalog
            .tag_rename(&format!("{parent}/existing"), "leaf")
            .is_err());
        Ok(())
    }

    #[test]
    fn rename_accepts_case_changes_and_only_rewrites_recognized_paths() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let protected = "`#Дом/Сад` [#Дом/Сад](#Дом/Сад) https://site.ru/#Дом/Сад";
        db.insert(&Draft {
            body: format!("#дом/сад #ДОМ/САД/Лето #Дом/Садик\n{protected}"),
            tags: vec!["Дом/Сад".into(), "дом/сад/Урожай".into()],
            ..Draft::default()
        })?;
        let plan = db.catalog()?.tag_rename("ДОМ/сад", " #САД ")?;
        assert_eq!(plan.to(), "Дом/САД");
        assert!(!plan.is_delete());
        assert_eq!(db.apply_tag_change(&plan)?, 1);
        let old = db.search("#дом/сад", false, 1)?.remove(0);
        assert_eq!(old.manual_tags(), ["Дом/САД", "Дом/САД/Урожай"]);
        assert_eq!(
            old.body,
            format!("#Дом/САД #Дом/САД/Лето #Дом/Садик\n{protected}")
        );
        let plan = db.catalog()?.tag_rename("дом/сад", "Мой-сад_2")?;
        db.apply_tag_change(&plan)?;
        assert!(db.search_tags("#дом/сад", false, 1, true)?.is_empty());
        let new = db
            .search("#Дом/Мой-сад_2/лето #Дом/Садик", false, 1)?
            .remove(0);
        assert_eq!(new.manual_tags(), ["Дом/Мой-сад_2", "Дом/Мой-сад_2/Урожай"]);
        assert_eq!((new.id, new.created_at), (old.id, old.created_at));
        Ok(())
    }

    #[test]
    fn deleting_a_node_promotes_children_and_preserves_manual_boundaries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        db.insert(&Draft {
            body: "Текст #ДОМ/Сад #дом/сад/Яблони #Дом/Садик #Рядом".into(),
            tags: vec!["Дом/Сад".into(), "Дом/Сад/Груши".into(), "Ещё".into()],
            ..Draft::default()
        })?;
        note(&mut db, "#дом/Сад/Груши/План")?;
        let plan = db.catalog()?.tag_delete("дом/сад")?;
        assert!(plan.is_delete());
        assert_eq!(plan.to(), "Дом");
        assert_eq!(plan.remap("Дом/сад").as_deref(), Some(""));
        assert_eq!(plan.remap("Дом/Садик"), None);
        assert_eq!(db.apply_tag_change(&plan)?, 2);
        assert!(db.search_tags("#дом/сад", false, 10, true)?.is_empty());
        let note = db.search("#Дом/Яблони", false, 1)?.remove(0);
        assert_eq!(note.body, "Текст #Дом/Яблони #Дом/Садик #Рядом");
        assert_eq!(note.manual_tags(), ["Дом/Груши", "Ещё"]);
        let plan = db.catalog()?.tag_delete("Дом")?; // implicit ancestor
        assert_eq!(plan.to(), "");
        assert_eq!(plan.remap("Дом/Груши/План").as_deref(), Some("Груши/План"));
        assert_eq!(db.apply_tag_change(&plan)?, 2);
        assert_eq!(db.search("#Груши/План", false, 1)?[0].body, "#Груши/План");
        assert_eq!(
            db.search("#рядом #садик", false, 1)?[0].manual_tags(),
            ["Груши", "Ещё"]
        );
        assert!(db.search_tags("#Дом", false, 10, true)?.is_empty());
        Ok(())
    }

    #[test]
    fn delete_keeps_words_only_when_a_note_would_be_empty() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let id = note(&mut db, "#Тема #тема\r\n#ТЕМА")?;
        let log = tmp.path().join("system.log");
        fs::write(&log, "oranges")?;
        db.insert(&Draft {
            body: "#тема".into(),
            tags: vec!["тема".into()],
            files: vec![Incoming::File(log)],
            starred: true,
        })?;
        let old = db.search("oranges", true, 1)?.remove(0);
        let plan = db.catalog()?.tag_delete("тема")?;
        assert_eq!(db.apply_tag_change(&plan)?, 2);
        drop(db);
        let db = Store::open(tmp.path())?;
        assert!(db.catalog()?.tags.is_empty());
        let words = db.search("тема", false, 1)?.remove(0);
        assert_eq!(words.id, id);
        assert_eq!(words.body, "Тема тема\r\nТЕМА");
        let file = db.search("oranges", true, 1)?.remove(0);
        assert!(file.body.is_empty());
        assert_eq!((file.id, file.created_at), (old.id, old.created_at));
        assert_eq!(file.files[0].path, old.files[0].path);
        assert_eq!(fs::read_to_string(&file.files[0].path)?, "oranges");
        Ok(())
    }

    #[test]
    fn rejects_invalid_names_and_stale_plans_including_implicit_conflicts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#base/old/child/leaf")?;
        let catalog = db.catalog()?;
        for name in [
            "", " ", "#", "old", "#old", "a b", "##alt", "new/path", "---", "-bad", "bad-", "bad!",
        ] {
            assert!(catalog.tag_rename("base/old", name).is_err(), "{name}");
        }
        let delete = catalog.tag_delete("BASE/OLD")?;
        let rename = catalog.tag_rename("BASE/OLD", "new")?;
        note(&mut db, "#Base/CHILD/other #Base/NEW/nested")?;
        assert!(db.apply_tag_change(&delete).is_err());
        assert!(db.apply_tag_change(&rename).is_err());
        let catalog = db.catalog()?;
        assert!(catalog.tag_delete("base/old").is_err());
        assert!(catalog.tag_rename("base/old", "New").is_err());
        let stale = catalog.tag_delete("base/old/child")?;
        note(&mut db, "#base/old/child")?;
        assert!(db.apply_tag_change(&stale).is_err());
        assert_eq!(
            db.search("#base/old/child/leaf", false, 1)?[0].body,
            "#base/old/child/leaf"
        );
        Ok(())
    }

    #[test]
    fn refuses_to_create_or_lose_other_inline_tags() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#Старый #первый")?;
        note(&mut db, "#первый#скрытый #старый/abc")?;
        let catalog = db.catalog()?;
        for plan in [
            catalog.tag_delete("первый")?,
            catalog.tag_delete("старый")?,
            catalog.tag_rename("старый", "include")?,
        ] {
            assert!(db.apply_tag_change(&plan).is_err());
            assert_eq!(db.search("#старый", false, 1)?[0].body, "#Старый #первый");
            assert_eq!(db.catalog()?.tags, catalog.tags);
        }
        Ok(())
    }

    #[test]
    fn sqlite_failure_reverts_earlier_records_and_their_index() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#source/path")?;
        note(&mut db, "#source #target")?;
        let catalog = db.catalog()?;
        let plan = catalog.tag_move("source", "target")?;
        db.db.execute_batch(
            "CREATE TEMP TRIGGER stop_move BEFORE UPDATE ON entries WHEN OLD.id=2
             BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )?;
        for change in [
            &plan,
            &catalog.tag_rename("source", "other")?,
            &catalog.tag_delete("source")?,
        ] {
            assert!(db.apply_tag_change(change).is_err());
            assert_eq!(db.catalog()?.tags, catalog.tags);
        }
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
