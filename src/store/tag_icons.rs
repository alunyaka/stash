//! Icons belong to tag paths, not individual notes. The reusable SVG library
//! lives in the same SQLite snapshot as the notes and survives a folder move.
use super::{pins, tag_index, Catalog, Store, TagMove};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::HashMap;

pub const MAX_CUSTOM_ICONS: usize = 128;
pub const MAX_ICON_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagIcon {
    Builtin(String),
    Custom(i64),
}

#[derive(Clone, Debug)]
pub struct CustomIcon {
    pub id: i64,
    pub name: String,
    pub svg: Vec<u8>,
}

pub(super) fn init(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS custom_icons (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            svg BLOB NOT NULL
         );
         CREATE TABLE IF NOT EXISTS tag_icons (
            path TEXT PRIMARY KEY NOT NULL,
            builtin TEXT,
            custom_id INTEGER REFERENCES custom_icons(id) ON DELETE CASCADE,
            CHECK ((builtin IS NULL) <> (custom_id IS NULL))
         );",
    )?;
    Ok(())
}

pub(super) fn assignments(db: &Connection) -> Result<HashMap<String, TagIcon>> {
    let mut stmt = db.prepare("SELECT path,builtin,custom_id FROM tag_icons")?;
    let rows = stmt.query_map([], |row| {
        let icon = match row.get::<_, Option<i64>>(2)? {
            Some(id) => TagIcon::Custom(id),
            None => TagIcon::Builtin(row.get(1)?),
        };
        Ok((row.get(0)?, icon))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn insert(tx: &Transaction<'_>, path: &str, icon: &TagIcon) -> Result<()> {
    let (builtin, custom) = match icon {
        TagIcon::Builtin(key) => {
            ensure!(!key.trim().is_empty(), "Не указана иконка");
            (Some(key), None)
        }
        TagIcon::Custom(id) => (None, Some(id)),
    };
    tx.execute(
        "INSERT INTO tag_icons(path,builtin,custom_id) VALUES (?,?,?)
         ON CONFLICT(path) DO NOTHING",
        params![path, builtin, custom],
    )
    .context("Не удалось назначить иконку")?;
    Ok(())
}

fn tags(tx: &Transaction<'_>) -> Result<Catalog> {
    Ok(Catalog {
        tags: tag_index::catalog_tags(tx)?,
        ..Catalog::default()
    })
}

fn assign(tx: &Transaction<'_>, path: &str, icon: Option<&TagIcon>) -> Result<()> {
    // A capture or a deletion may have changed the tree while the picker was open.
    ensure!(
        !crate::tags::builtin(path),
        "Встроенный тег нельзя изменять"
    );
    ensure!(tags(tx)?.contains_tag(path), "Тег не найден");
    let key = path.to_lowercase();
    tx.execute("DELETE FROM tag_icons WHERE path=?", [&key])?;
    if let Some(icon) = icon {
        insert(tx, &key, icon)?;
    }
    Ok(())
}

// A path still present after a move may belong to a hidden note or to an
// incoming branch. Only the former keeps its original icon at that path.
fn used_on_shelf(tx: &Transaction<'_>, path: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM shelves s JOIN content c ON c.rowid=s.entry_id
            WHERE instr(c.tag_keys, ?1) > 0 OR instr(c.tag_keys, ?2) > 0
            UNION ALL SELECT 1 FROM shelves s JOIN file_tags f ON f.entry_id=s.entry_id
            WHERE instr(f.tag_keys, ?1) > 0 OR instr(f.tag_keys, ?2) > 0
        )",
        [format!("\n{path}\n"), format!("\n{path}/")],
        |row| row.get(0),
    )?)
}

/// The pre-edit catalog identifies exactly which paths moved. The post-edit
/// catalog includes the archive and trash, whose notes keep their old paths.
pub(super) fn reconcile(tx: &Transaction<'_>, change: Option<(&TagMove, &Catalog)>) -> Result<()> {
    pins::reconcile_notes(tx, change.map(|(plan, _)| plan))?;
    let icons = assignments(tx)?;
    let pinned = tx
        .prepare("SELECT path,rank FROM tag_pins")?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if icons.is_empty() && pinned.is_empty() {
        return Ok(());
    }
    let live = tags(tx)?;
    // Pins and icons follow the same path changes, even when a hidden note
    // keeps the old path and therefore needs a copy of its original metadata.
    let destination = |path: &str| -> Result<(bool, Option<String>)> {
        let target = change
            .and_then(|(plan, active)| plan.remap(path).filter(|_| active.contains_tag(path)));
        let remove = !live.contains_tag(path) || (target.is_some() && !used_on_shelf(tx, path)?);
        let moved = target
            .filter(|to| !to.is_empty() && live.contains_tag(to))
            .map(|to| to.to_lowercase());
        Ok((remove, moved))
    };
    let mut moved_icons = Vec::new();
    for (path, icon) in icons {
        let (remove, target) = destination(&path)?;
        if remove {
            tx.execute("DELETE FROM tag_icons WHERE path=?", [&path])?;
        }
        if let Some(to) = target {
            moved_icons.push((to, icon));
        }
    }
    // Vacate every moving key first: e.g. #a/a/a → #a/a while #a/a → #a.
    // ON CONFLICT keeps the existing icon on each destination of a merge.
    for (path, icon) in moved_icons {
        insert(tx, &path, &icon)?;
    }
    let mut moved_pins = Vec::new();
    for (path, rank) in pinned {
        let (remove, target) = destination(&path)?;
        if remove {
            tx.execute("DELETE FROM tag_pins WHERE path=?", [&path])?;
        }
        if let Some(to) = target {
            moved_pins.push((to, rank));
        }
    }
    for (path, rank) in moved_pins {
        tx.execute(
            "INSERT INTO tag_pins(path,rank) VALUES(?,?)
                    ON CONFLICT(path) DO UPDATE SET rank=max(rank,excluded.rank)",
            params![path, rank],
        )?;
    }
    Ok(())
}

impl Store {
    pub fn set_tag_icon(&mut self, path: &str, icon: Option<TagIcon>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        assign(&tx, path, icon.as_ref())?;
        tx.commit()?;
        Ok(())
    }

    /// Takes SVG data already validated by the importer. Reuse identical files,
    /// even if they have different filenames or the icon library is at capacity.
    pub fn import_tag_icon(&mut self, path: &str, name: &str, svg: &[u8]) -> Result<i64> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 255 && !name.contains(char::is_control),
            "Некорректное имя иконки"
        );
        ensure!(
            (1..=MAX_ICON_BYTES).contains(&svg.len()),
            "Нужен непустой SVG до 64 КиБ"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row("SELECT id FROM custom_icons WHERE svg=?", [svg], |r| {
                r.get(0)
            })
            .optional()?;
        let id = if let Some(id) = existing {
            id
        } else {
            let count: usize =
                tx.query_row("SELECT count(*) FROM custom_icons", [], |r| r.get(0))?;
            ensure!(
                count < MAX_CUSTOM_ICONS,
                "Можно добавить до {MAX_CUSTOM_ICONS} своих иконок"
            );
            tx.execute(
                "INSERT INTO custom_icons(name,svg) VALUES (?,?)",
                params![name, svg],
            )?;
            tx.last_insert_rowid()
        };
        assign(&tx, path, Some(&TagIcon::Custom(id)))?;
        tx.commit()?;
        Ok(id)
    }

    pub fn custom_icons(&self) -> Result<Vec<CustomIcon>> {
        let mut stmt = self.db.prepare(
            "SELECT id,name,svg FROM custom_icons WHERE length(svg) BETWEEN 1 AND ? ORDER BY id DESC LIMIT ?"
        )?;
        let rows = stmt.query_map(params![MAX_ICON_BYTES, MAX_CUSTOM_ICONS], |r| {
            Ok(CustomIcon {
                id: r.get(0)?,
                name: r.get(1)?,
                svg: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Cascading deletion clears assignments without touching notes or other SVGs.
    pub fn delete_custom_icon(&mut self, id: i64) -> Result<()> {
        let n = self
            .db
            .execute("DELETE FROM custom_icons WHERE id=?", [id])?;
        ensure!(n == 1, "Иконка не найдена");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        location::Location,
        store::{Draft, ShelfAction},
    };

    const SVG: &[u8] = br#"<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#;

    fn builtin(key: &str) -> TagIcon {
        TagIcon::Builtin(key.to_owned())
    }

    fn draft(text: &str) -> Draft {
        Draft {
            body: text.into(),
            ..Draft::default()
        }
    }

    #[test]
    fn upgrade_and_relocation_preserve_the_library_and_original_notes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = Location::new(&temp.path().join("default"))?;
        let mut db = Store::open_profile(&profile)?;
        let text = "Сводка #Работа/Код #Личное/Код";
        let entry = db.insert(&draft(text))?;
        db.db
            .execute_batch("DROP TABLE tag_icons; DROP TABLE custom_icons;")?;
        drop(db);

        let mut db = Store::open_profile(&profile)?;
        assert!(db.catalog()?.icons.is_empty());
        db.set_tag_icon("рАбота", Some(builtin("case")))?;
        let id = db.import_tag_icon("РАБОТА/код", "Код", SVG)?;
        let dest = temp.path().join("archive");
        std::fs::create_dir(&dest)?;
        db.move_to(&profile, &dest)?;
        drop(db);

        let db = Store::open_profile(&profile)?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 2);
        assert_eq!(icons["работа"], builtin("case"));
        assert_eq!(icons["работа/код"], TagIcon::Custom(id));
        let library = db.custom_icons()?;
        assert_eq!(library.len(), 1);
        assert_eq!((library[0].id, library[0].name.as_str()), (id, "Код"));
        assert_eq!(library[0].svg, SVG);
        let note = db.search("сводка #работа/код", false, 1)?.remove(0);
        assert_eq!((note.id, note.body.as_str()), (entry, text));
        Ok(())
    }

    #[test]
    fn reset_unassigns_one_tag_and_library_deletion_unassigns_every_use() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft("#one #two #three"))?;
        db.set_tag_icon("three", Some(builtin("star")))?;
        let id = db.import_tag_icon("one", "First", SVG)?;
        assert_eq!(db.import_tag_icon("two", "Copy", SVG)?, id);
        assert_eq!(db.custom_icons()?.len(), 1);
        assert_eq!(db.custom_icons()?[0].name, "First");
        db.set_tag_icon("one", None)?;
        assert_eq!(db.catalog()?.icons["two"], TagIcon::Custom(id));
        db.set_tag_icon("two", None)?;
        assert_eq!(db.custom_icons()?.len(), 1);
        for path in ["one", "two"] {
            db.set_tag_icon(path, Some(TagIcon::Custom(id)))?;
        }
        db.delete_custom_icon(id)?;
        assert!(db.custom_icons()?.is_empty());
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 1);
        assert_eq!(icons["three"], builtin("star"));
        assert!(db.set_tag_icon("three", Some(TagIcon::Custom(id))).is_err());
        assert_eq!(db.catalog()?.icons, icons);
        assert!(db.import_tag_icon("one", "New", SVG)? > id);
        Ok(())
    }

    #[test]
    fn invalid_targets_and_limits_leave_icons_unchanged() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft("#workshop #work/task"))?;
        db.set_tag_icon("work", Some(builtin("pen")))?;
        assert!(db.import_tag_icon("task", "missing", SVG).is_err());
        assert!(db.import_tag_icon("work", " ", SVG).is_err());
        assert!(db.import_tag_icon("work", "empty", &[]).is_err());
        assert!(db
            .import_tag_icon("work", "large", &vec![0; MAX_ICON_BYTES + 1])
            .is_err());
        assert!(db.custom_icons()?.is_empty());
        let id = db.import_tag_icon("workshop", "first", SVG)?;
        let tx = db.db.transaction()?;
        for i in 1..MAX_CUSTOM_ICONS {
            let data = format!(r#"<svg><circle r="{i}"/></svg>"#);
            tx.execute(
                "INSERT INTO custom_icons(name,svg) VALUES ('test',?)",
                [data.as_bytes()],
            )?;
        }
        tx.commit()?;
        assert!(db.import_tag_icon("work", "new", b"<svg/>").is_err());
        assert_eq!(db.catalog()?.icons["work"], builtin("pen"));
        assert_eq!(db.import_tag_icon("work", "copy", SVG)?, id);
        assert_eq!(db.custom_icons()?.len(), MAX_CUSTOM_ICONS);
        Ok(())
    }

    #[test]
    fn icons_follow_renames_moves_and_promoted_children_by_full_path() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft("#team/work/task #workshop #archive"))?;
        for tag in ["team", "team/work", "team/work/task", "workshop"] {
            db.set_tag_icon(tag, Some(builtin(tag)))?;
        }
        let rename = db.catalog()?.tag_rename("team/work", "Office")?;
        db.apply_tag_change(&rename)?;
        assert_eq!(db.catalog()?.icons["team/office"], builtin("team/work"));
        let move_plan = db.catalog()?.tag_move("team/office", "archive")?;
        db.apply_tag_change(&move_plan)?;
        let icons = db.catalog()?.icons;
        assert!(!icons.contains_key("team"));
        assert_eq!(icons["archive/office"], builtin("team/work"));
        let delete = db.catalog()?.tag_delete("archive/office")?;
        db.apply_tag_change(&delete)?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 2);
        assert_eq!(icons["archive/task"], builtin("team/work/task"));
        assert_eq!(icons["workshop"], builtin("workshop"));
        Ok(())
    }

    #[test]
    fn rename_keeps_shared_and_hidden_icons_without_creating_phantom_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft("#work/task"))?;
        let archived = db.insert(&draft("#Work/History"))?;
        let trashed = db.insert(&draft("#work/task #work/log"))?;
        let svg = db.import_tag_icon("work/history", "History", SVG)?;
        for path in ["work", "work/task", "work/log"] {
            db.set_tag_icon(path, Some(builtin(path)))?;
        }
        db.change_shelf(&[archived], ShelfAction::Archive, 1)?;
        db.change_shelf(&[trashed], ShelfAction::Trash, 2)?;

        let rename = db.catalog()?.tag_rename("work", "office")?;
        db.apply_tag_change(&rename)?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 6);
        assert_eq!(icons["office"], builtin("work"));
        assert_eq!(icons["office/task"], builtin("work/task"));
        assert_eq!(icons["work"], builtin("work"));
        assert_eq!(icons["work/task"], builtin("work/task"));
        assert_eq!(icons["work/log"], builtin("work/log"));
        assert_eq!(icons["work/history"], TagIcon::Custom(svg));

        db.change_shelf(&[trashed], ShelfAction::Purge, 3)?;
        db.change_shelf(&[archived], ShelfAction::Unarchive, 4)?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 4);
        assert_eq!(icons["work/history"], TagIcon::Custom(svg));
        assert_eq!(icons["work"], builtin("work"));
        assert_eq!(icons["office/task"], builtin("work/task"));
        Ok(())
    }

    #[test]
    fn merge_cannot_copy_a_hidden_only_icon_onto_an_existing_destination() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft("#source #destination/log"))?;
        let deleted = db.insert(&draft("#source/log"))?;
        db.set_tag_icon("source/log", Some(builtin("archive")))?;
        db.change_shelf(&[deleted], ShelfAction::Trash, 1)?;
        let merge = db.catalog()?.tag_rename("source", "destination")?;
        assert!(merge.is_merge());
        db.apply_tag_change(&merge)?;
        db.change_shelf(&[deleted], ShelfAction::Restore, 2)?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 1);
        assert_eq!(icons["source/log"], builtin("archive"));
        Ok(())
    }

    #[test]
    fn merge_prefers_destination_and_only_maps_original_keys_once() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft(
            "#a #a/a #a/a/a #a/a/notes #a/notes #a/a/files #a/files",
        ))?;
        let id = db.import_tag_icon("a/a/a", "test", SVG)?;
        for path in ["a", "a/a", "a/a/notes", "a/notes", "a/a/files"] {
            db.set_tag_icon(path, Some(builtin(path)))?;
        }
        let plan = db.catalog()?.tag_move("a/a", "")?;
        assert!(plan.is_merge());
        db.apply_tag_change(&plan)?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 4);
        assert_eq!(icons["a"], builtin("a"));
        assert_eq!(icons["a/a"], TagIcon::Custom(id));
        assert_eq!(icons["a/notes"], builtin("a/notes"));
        assert_eq!(icons["a/files"], builtin("a/a/files"));
        Ok(())
    }

    #[test]
    fn remove_only_assignments_whose_last_occurrence_disappears() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        let one = db.insert(&draft("note #parent/one"))?;
        let two = db.insert(&draft("other"))?;
        db.set_tags(two, &["Parent/Two".into()])?;
        for key in ["parent", "parent/one", "parent/two"] {
            db.set_tag_icon(key, Some(builtin("item")))?;
        }
        db.set_tags(two, &[])?;
        assert!(!db.catalog()?.icons.contains_key("parent/two"));
        db.update(one, &draft("note #parent/three"))?;
        let icons = db.catalog()?.icons;
        assert_eq!(icons.len(), 1);
        assert!(icons.contains_key("parent"));
        db.delete(one)?;
        assert!(db.catalog()?.icons.is_empty());
        Ok(())
    }

    #[test]
    fn a_failed_icon_write_rolls_back_svg_import_and_note_rename() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = Store::open(temp.path())?;
        db.insert(&draft("#before"))?;
        db.set_tag_icon("before", Some(builtin("star")))?;
        db.db.execute_batch(
            "CREATE TRIGGER reject_icon BEFORE INSERT ON tag_icons
             BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )?;
        assert!(db.import_tag_icon("before", "test", SVG).is_err());
        assert!(db.custom_icons()?.is_empty());
        let plan = db.catalog()?.tag_rename("before", "after")?;
        assert!(db.apply_tag_change(&plan).is_err());
        assert_eq!(db.catalog()?.icons["before"], builtin("star"));
        assert_eq!(db.search("#before", false, 1)?[0].body, "#before");
        Ok(())
    }
}
