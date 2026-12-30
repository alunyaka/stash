//! Tag tree edits change metadata and the corresponding Markdown in one transaction.
use super::{tag_index, Catalog, Store, TagIndex};
use crate::tags::{self, MAX_DEPTH};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction, TransactionBehavior};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
    // Source keys that overlap existing nodes, including implicit ancestors.
    // Check their destination spelling and counts again after confirmation.
    merged: Arc<HashMap<String, (String, usize)>>,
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

    pub fn is_merge(&self) -> bool {
        !self.merged.is_empty()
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
        if self.merged.len() > 1 {
            // Keep the spelling of the deepest matching destination ancestor.
            let mut prefix = path;
            for _ in 0..MAX_DEPTH {
                if prefix.len() <= end {
                    break;
                }
                if let Some((target, _)) = self.merged.get(&prefix.to_lowercase()) {
                    return Some(format!("{target}{}", &path[prefix.len()..]));
                }
                prefix = split(prefix).0;
            }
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

fn descendant<'a>(path: &'a str, ancestor: &str) -> Option<&'a str> {
    path.strip_prefix(ancestor)?.strip_prefix('/')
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
            parent != from && descendant(parent, from).is_none(),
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

    fn merge_target(&self, from: &str, path: &str) -> Result<Option<&(String, usize)>> {
        ensure!(
            !self.has_compressed_children(path),
            "Вложенность тегов ограничена {MAX_DEPTH} уровнями"
        );
        // A case-only rename reuses its own slot. When moving into an ancestor
        // (#a/a → #a), the old subtree is also vacated in the same operation.
        Ok(self
            .tag_position(path)
            .ok()
            .map(|i| &self.tags[i])
            .filter(|(target, _)| target != from && descendant(target, from).is_none()))
    }

    fn plan(&self, index: usize, change: Change, mut to: String) -> Result<TagMove> {
        let (from, count) = &self.tags[index];
        ensure!(
            !crate::tags::builtin(from),
            "Встроенный тег нельзя изменять"
        );
        ensure!(
            tags::task_child(&to).is_none(),
            "У #tasks не может быть вложенных тегов"
        );
        ensure!(
            crate::snippets::is_snippet(from) == crate::snippets::is_snippet(&to)
                && (change == Change::Delete || !crate::tags::builtin(&to)),
            "Для смены типа назначьте записи тег #tasks или #snippets"
        );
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
        let mut merged = HashMap::new();
        if change != Change::Delete {
            if let Some(target) = self.merge_target(from, &to)? {
                to = target.0.clone();
                merged.insert(from.to_lowercase(), target.clone());
            }
        }
        // Descendants are contiguous in preorder and share the parent's spelling.
        for (path, _) in &self.tags[index + 1..] {
            let Some(suffix) = descendant(path, from) else {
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
                    let target = join(&to, child);
                    ensure!(
                        !crate::tags::builtin(&target),
                        "Тег #{target} зарезервирован"
                    );
                    ensure!(
                        self.merge_target(from, &target)?.is_none(),
                        "Тег #{target} уже существует"
                    );
                }
            } else if !merged.is_empty() {
                if let Some(target) = self.merge_target(from, &join(&to, suffix))? {
                    merged.insert(path.to_lowercase(), target.clone());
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
            merged: Arc::new(merged),
        })
    }
}

impl Store {
    /// Older callers never offered a merge confirmation.
    pub fn move_tag(&mut self, plan: &TagMove) -> Result<usize> {
        ensure!(!plan.is_merge(), "Подтвердите объединение тегов");
        self.apply_tag_change(plan)
    }

    pub fn apply_tag_change(&mut self, plan: &TagMove) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A capture before confirmation can introduce new entries or collisions.
        let current = Catalog {
            tags: tag_index::scan_tags(&tx, true)?.paths,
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
                 WHERE rowid NOT IN (SELECT entry_id FROM shelves)
                 AND (instr(tag_keys, ?) > 0 OR instr(tag_keys, ?) > 0) ORDER BY rowid",
            )?
            .query_map(
                params![format!("\n{}\n", plan.key), format!("\n{}/", plan.key)],
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        let files = super::file_tags::remap(&tx, plan)?;
        ensure!(
            ids.len() + files == plan.count,
            "Список записей изменился. Повторите действие."
        );
        for &id in &ids {
            change_entry(&tx, plan, id).with_context(|| format!("Запись №{id}"))?;
        }
        super::tag_icons::reconcile(&tx, Some((plan, &current)))?;
        tx.commit()?;
        Ok(ids.len() + files)
    }
}

fn change_entry(tx: &Transaction<'_>, plan: &TagMove, id: i64) -> Result<()> {
    let (body, labels, manual_count, has_files, literal): (String, String, Option<usize>, bool,bool) = tx
        .query_row(
            "SELECT c.body, c.tags, e.manual_tag_count, e.folder IS NOT NULL, e.syntax IS NOT NULL FROM content c
             JOIN entries e ON e.id=c.rowid WHERE e.id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?,r.get(4)?)),
        )?;
    // Manual tags come first, so keeping the first matching path also retains
    // manual status when an inline tag merges with a manual one.
    let count = labels.lines().count();
    let old_manual = manual_count.unwrap_or(count);
    ensure!(old_manual <= count, "Повреждены данные тегов");
    let mut seen = HashSet::new();
    let mut expected = Vec::with_capacity(count);
    let mut new_manual = 0;
    for (position, tag) in labels.lines().enumerate() {
        let mapped = plan.remap(tag).unwrap_or_else(|| tag.to_owned());
        if mapped.is_empty() || (plan.is_merge() && !seen.insert(mapped.to_lowercase())) {
            continue;
        }
        if position < old_manual {
            new_manual += 1;
        }
        expected.push(mapped);
    }
    let manual = &expected[..new_manual];
    if literal {
        // Even when an inline #snippets path introduced the mode, never
        // rewrite code to reflect a tree operation.
        ensure!(
            !labels
                .lines()
                .skip(old_manual)
                .any(|tag| plan.remap(tag).is_some()),
            "Тег указан в тексте сниппета. Измените его в самой записи"
        );
        return TagIndex::new(&body, manual).apply(tx, id, &body);
    }
    let mut rewritten = if plan.is_merge() {
        tags::merge(&body, |tag| plan.remap(tag))
    } else {
        tags::rewrite(&body, |tag| plan.remap(tag))
    };
    if plan.is_delete() && !has_files && rewritten.trim().is_empty() {
        rewritten = tags::demote(&body, |tag| plan.remap(tag).is_some_and(|s| s.is_empty()));
    }
    ensure!(
        body == rewritten || valid_rewrite(plan, &body, &rewritten),
        "После изменения #{} теги в тексте будут распознаваться неверно",
        plan.from
    );
    let index = TagIndex::new(&rewritten, manual);
    ensure!(
        index.manual_count == manual.len()
            && index.labels.lines().eq(expected.iter().map(String::as_str)),
        "Изменение затронуло бы другие теги записи"
    );
    index.apply(tx, id, &rewritten)
}

// A valid child such as #topic/abc may become a color when moved to the root.
// Verify every occurrence, allowing only repeats of merged paths to disappear.
fn valid_rewrite(plan: &TagMove, body: &str, rewritten: &str) -> bool {
    let mut merge = plan
        .is_merge()
        .then(|| tags::merge_mapping(body, |tag| plan.remap(tag)));
    let wanted = tags::occurrences(body).filter_map(|span| {
        let offset = span.start;
        let tag = &body[span];
        let mapped = match &mut merge {
            Some(map) => map(offset, tag),
            None => plan.remap(tag),
        }
        .unwrap_or_else(|| tag.to_owned());
        (!mapped.is_empty()).then_some(mapped)
    });
    wanted.eq(tags::occurrences(rewritten).map(|span| &rewritten[span]))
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
            inline: Vec::new(),
            snippet_title: String::new(),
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
    fn rejects_cycles_noops_and_excess_depth() -> Result<()> {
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
            ("work", "missing"),
            ("gone", "work"),
            ("", "work"),
            ("work/app", parent.as_str()),
        ] {
            assert!(catalog.tag_move(from, to).is_err(), "{from} -> {to}");
        }
        assert!(catalog.tag_move("work/App", "home")?.is_merge());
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
        assert!(!plan.is_merge());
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
            inline: Vec::new(),
            snippet_title: String::new(),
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
        assert!(catalog.tag_rename("base/old", "New")?.is_merge());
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
    fn confirmed_rename_merges_manual_and_inline_paths_without_touching_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#Дом #Дом/Архив #Дом/Планы")?;
        let log = tmp.path().join("server.log");
        fs::write(&log, "slowdown")?;
        let protected = "`#Быт` [#Быт](#Дом) https://site.ru/#Быт";
        let id = db.insert(&Draft {
            inline: Vec::new(),
            snippet_title: String::new(),
            body: format!(
                "#Быт #дом #БЫТ/архив #ДОМ/Архив #дом/ПЛАНЫ #быт/Планы #быт/Сад #Бытовой #Мир #Мир\n{protected}"
            ),
            tags: vec!["Быт".into(), "дом".into(), "Быт/архив".into(), "Дом/Планы".into()],
            files: vec![Incoming::File(log)],
            starred: true,
        })?;
        let old = db.search("slowdown #Быт", true, 1)?.remove(0);
        let plan = db.catalog()?.tag_rename("быт", "ДОМ")?;
        assert!(plan.is_merge());
        assert_eq!(plan.to(), "Дом");
        assert_eq!(plan.count(), 1);
        assert_eq!(db.apply_tag_change(&plan)?, 1);
        drop(db);

        let db = Store::open(tmp.path())?;
        let new = db.search("slowdown #Дом #Дом/Сад", true, 1)?.remove(0);
        assert_eq!(
            new.body,
            format!("#Дом #Дом/Архив #дом/ПЛАНЫ #Дом/Сад #Бытовой #Мир #Мир\n{protected}")
        );
        assert_eq!(new.manual_tags(), ["Дом", "Дом/Архив", "Дом/Планы"]);
        assert_eq!(
            new.tags,
            ["Дом", "Дом/Архив", "Дом/Планы", "Дом/Сад", "Бытовой", "Мир"]
        );
        assert_eq!((new.id, new.created_at), (id, old.created_at));
        assert_eq!(new.files[0].path, old.files[0].path);
        assert!(db.search_tags("#Быт", false, 1, true)?.is_empty());
        assert_eq!(db.search("#Дом/Архив", false, 5)?.len(), 2);
        Ok(())
    }

    #[test]
    fn moving_implicit_branches_merges_recursively_at_segment_boundaries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(
            &mut db,
            "#One/App/LOGIC/ui #One/app/logic/Backend #One/App/X #One/Apps",
        )?;
        let other = "#Work/APP/Logic/UI #Work/APP/Other";
        note(&mut db, other)?;
        let plan = db.catalog()?.tag_move("one/app", "work")?;
        assert!(plan.is_merge());
        assert_eq!(plan.to(), "Work/APP");
        assert_eq!(
            plan.remap("ONE/app/logic/ui").as_deref(),
            Some("Work/APP/Logic/UI")
        );
        assert_eq!(
            plan.remap("one/app/logic/New").as_deref(),
            Some("Work/APP/Logic/New")
        );
        assert_eq!(plan.remap("one/apps"), None);
        // The legacy method never asks for merge confirmation.
        assert!(db.move_tag(&plan).is_err());
        assert_eq!(db.search("#One/App/X", false, 1)?.len(), 1);
        assert_eq!(db.apply_tag_change(&plan)?, 1);
        assert_eq!(
            db.search("#Work/App/X", false, 1)?[0].body,
            "#Work/APP/Logic/UI #Work/APP/Logic/Backend #Work/APP/X #One/Apps"
        );
        assert_eq!(db.search("#Work/App/Other", false, 1)?[0].body, other);
        assert_eq!(db.search("#Work/App/Logic/UI", false, 5)?.len(), 2);
        assert!(db.search_tags("#One/App", false, 1, true)?.is_empty());
        Ok(())
    }

    #[test]
    fn merging_into_an_ancestor_maps_each_original_path_only_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#A #A/a #A/a/a #A/a/a/a #A/a/B #A/b #A/a/B/c")?;
        let plan = db.catalog()?.tag_move("a/a", "")?;
        assert!(plan.is_merge());
        assert_eq!(plan.to(), "A");
        assert_eq!(db.apply_tag_change(&plan)?, 1);
        let note = db.search("#A/a/a", false, 1)?.remove(0);
        assert_eq!(note.body, "#A #A/a #A/a/a #A/b #A/b/c");
        assert_eq!(note.tags, ["A", "A/a", "A/a/a", "A/b", "A/b/c"]);
        Ok(())
    }

    #[test]
    fn a_stale_merge_cannot_change_its_overlaps_or_turn_into_a_plain_rename() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        note(&mut db, "#old/path")?;
        let other = note(&mut db, "#new/other")?;
        let plan = db.catalog()?.tag_rename("old", "new")?;
        assert!(plan.is_merge());
        db.update(
            other,
            &Draft {
                body: "#new/path".into(),
                ..Draft::default()
            },
        )?;
        assert!(db.apply_tag_change(&plan).is_err());
        let plan = db.catalog()?.tag_rename("old", "new")?;
        db.delete(other)?;
        assert!(!db.catalog()?.tag_rename("old", "new")?.is_merge());
        assert!(db.apply_tag_change(&plan).is_err());
        assert_eq!(db.search("#old/path", false, 1)?[0].body, "#old/path");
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
            &catalog.tag_rename("source", "target")?,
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

        // A pre-existing manual destination still cannot make a color parse
        // as an inline tag. The failure must also revert the earlier child.
        db.insert(&Draft {
            body: "Цвет".into(),
            tags: vec!["abc".into()],
            ..Draft::default()
        })?;
        let merge = db.catalog()?.tag_move("src/abc", "")?;
        assert!(merge.is_merge());
        assert!(db.apply_tag_change(&merge).is_err());
        assert_eq!(db.search("#abc", false, 1)?[0].body, "Цвет");
        assert_eq!(
            db.search("#src/abc/detail", false, 1)?[0].body,
            "#src/abc/detail"
        );
        Ok(())
    }
}
