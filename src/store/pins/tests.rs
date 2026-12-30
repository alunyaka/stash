use super::*;
use crate::{
    location::Location,
    store::{Draft, ShelfAction},
};

fn note(db: &mut Store, body: &str) -> Result<i64> {
    db.insert(&Draft {
        body: body.to_owned(),
        ..Default::default()
    })
}

fn order(db: &Store, query: &str) -> Result<Vec<(i64, bool)>> {
    Ok(db
        .search_filtered(query, Filter::All, 100, true)?
        .into_iter()
        .map(|entry| (entry.id, entry.pinned))
        .collect())
}

#[test]
fn pins_precede_pagination_without_leaking_between_scopes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let old = note(&mut db, "Задача 1 #Планы/Дома #Лето")?;
    let middle = note(&mut db, "Задача 2 #планы/дома #лето")?;
    let new = note(&mut db, "Задача 3 #планы/дома #лето")?;
    db.set_note_pin(old, Some("пЛаНы"), true)?;
    assert_eq!(
        db.search_filtered("зад #Планы", Filter::All, 1, true)?[0].id,
        old
    );
    assert_eq!(
        order(&db, "#Планы")?,
        [(old, true), (new, false), (middle, false)]
    );
    for q in ["", "#планы/дома", "#лето", "#планы #лето"] {
        assert_eq!(
            order(&db, q)?,
            [(new, false), (middle, false), (old, false)]
        );
    }
    db.set_note_pin(middle, None, true)?;
    db.set_note_pin(old, None, true)?;
    db.set_note_pin(middle, None, true)?;
    assert_eq!(
        order(&db, "задач")?,
        [(old, true), (middle, true), (new, false)]
    );
    assert_eq!(
        order(&db, "#планы")?,
        [(old, true), (new, false), (middle, false)]
    );
    assert_eq!(
        order(&db, "#Планы #Лето")?,
        [(new, false), (middle, false), (old, false)]
    );
    assert!(db.search_filtered("", Filter::All, 0, true)?.is_empty());
    db.set_note_pin(old, None, false)?;
    assert_eq!(
        order(&db, "")?,
        [(middle, true), (new, false), (old, false)]
    );
    db.set_note_pin(old, Some("ПЛАНЫ"), false)?;
    assert!(order(&db, "#планы")?.iter().all(|(_, p)| !*p));
    db.set_starred(middle, true)?;
    db.set_starred(new, true)?;
    assert_eq!(db.search("зад", true, 1)?[0].id, middle);
    assert_eq!(pin_scope("зад #Планы"), Some("Планы"));
    assert_eq!(pin_scope("#Планы #лето"), None);
    assert!(!can_pin("#Планы #лето", Filter::All));
    assert!(!can_pin("#лето", Filter::Trash));
    assert!(!can_pin("", Filter::Archive));
    assert!(db.set_note_pin(old, Some("план"), true).is_err());
    assert!(db.set_note_pin(999, None, true).is_err());
    assert!(db.set_tag_pin("планы/дом", true).is_err());
    Ok(())
}

#[test]
fn pins_survive_rename_branch_move_merge_and_promoted_children() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let id = note(&mut db, "#Проект/Дизайн #Работа/Архив/Дизайн")?;
    let second = note(&mut db, "#Работа/Архив/Дизайн")?;
    for key in ["проект", "проект/дизайн", "Работа/Архив/Дизайн"]
    {
        db.set_tag_pin(key, true)?;
        db.set_note_pin(id, Some(key), true)?;
    }
    db.set_tag_pin("ПРОЕКТ", true)?;
    let catalog = db.catalog()?;
    assert_eq!(
        catalog.pinned_tags,
        ["Работа/Архив/Дизайн", "Проект/Дизайн", "Проект"]
    );
    assert!(catalog.is_parent("проект"));
    db.apply_tag_change(&catalog.tag_rename("проект", "Архив")?)?;
    assert_eq!(order(&db, "#архив")?, [(id, true)]);
    db.apply_tag_change(&db.catalog()?.tag_move("архив", "работа")?)?;
    assert_eq!(
        db.catalog()?.pinned_tags,
        ["Работа/Архив/Дизайн", "Работа/Архив"]
    );
    assert_eq!(
        order(&db, "#работа/архив/дизайн")?,
        [(id, true), (second, false)]
    );
    assert_eq!(order(&db, "#работа/архив")?, [(id, true), (second, false)]);
    db.apply_tag_change(&db.catalog()?.tag_delete("работа/архив")?)?;
    assert_eq!(db.catalog()?.pinned_tags, ["Работа/Дизайн"]);
    assert_eq!(order(&db, "#работа/дизайн")?, [(id, true), (second, false)]);
    assert_eq!(order(&db, "#работа")?, [(second, false), (id, false)]);
    assert_eq!(order(&db, "")?, [(second, false), (id, false)]);
    db.set_tag_pin("работа/дизайн", false)?;
    assert!(db.catalog()?.pinned_tags.is_empty());
    Ok(())
}

#[test]
fn editing_away_the_last_matching_tag_removes_stale_pins() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let id = note(&mut db, "Текст")?;
    let tags = ["проект/первый".into(), "проект/второй".into()];
    db.set_tags(id, &tags)?;
    for tag in ["проект", "проект/первый"] {
        db.set_tag_pin(tag, true)?;
        db.set_note_pin(id, Some(tag), true)?;
    }
    db.set_tags(id, &tags[1..])?;
    assert_eq!(order(&db, "#проект")?, [(id, true)]);
    db.set_tags(id, &tags)?;
    assert_eq!(order(&db, "#проект/первый")?, [(id, false)]);
    assert_eq!(db.catalog()?.pinned_tags, ["проект"]);
    db.set_note_pin(id, None, true)?;
    db.update(
        id,
        &Draft {
            body: "Пусто".into(),
            ..Default::default()
        },
    )?;
    assert_eq!(db.search_filtered("", Filter::Untagged, 1, true)?[0].id, id);
    db.set_tags(id, &tags)?;
    assert_eq!(order(&db, "#проект")?, [(id, false)]);
    assert!(db.catalog()?.pinned_tags.is_empty());
    assert_eq!(order(&db, "")?, [(id, true)]);
    Ok(())
}

#[test]
fn hidden_note_keeps_its_scope_until_restored_and_permanent_deletion_cleans_up() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let id = note(&mut db, "#Планы")?;
    let active = note(&mut db, "#Планы")?;
    db.set_tag_pin("Планы", true)?;
    for note in [id, active] {
        db.set_note_pin(note, Some("планы"), true)?;
        db.set_note_pin(note, None, true)?;
    }
    db.change_shelf(&[id], ShelfAction::Archive, 1)?;
    assert!(!db.search_filtered("#планы", Filter::Archive, 10, true)?[0].pinned);
    assert!(db.set_note_pin(id, None, true).is_err());
    db.apply_tag_change(&db.catalog()?.tag_rename("планы", "Дела")?)?;
    assert_eq!(db.catalog()?.pinned_tags, ["Дела"]);
    assert_eq!(order(&db, "#дела")?, [(active, true)]);
    db.change_shelf(&[id], ShelfAction::Unarchive, 2)?;
    assert_eq!(order(&db, "#планы")?, [(id, true)]);
    assert_eq!(db.catalog()?.pinned_tags.len(), 2);
    db.change_shelf(&[id, active], ShelfAction::Trash, 3)?;
    assert!(db.catalog()?.pinned_tags.is_empty());
    assert!(db
        .search_filtered("", Filter::Trash, 10, true)?
        .iter()
        .all(|e| !e.pinned));
    db.change_shelf(&[id], ShelfAction::Restore, 4)?;
    assert_eq!(order(&db, "#планы")?, [(id, true)]);
    db.change_shelf(&[active], ShelfAction::Purge, 5)?;
    db.delete(id)?;
    for table in ["note_pins", "tag_pins"] {
        assert_eq!(
            db.db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
    }
    Ok(())
}

#[test]
fn existing_profile_opens_unpinned_and_preserves_pins_through_relocation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let location = Location::new(root.path())?;
    let mut db = Store::open_profile(&location)?;
    let id = note(&mut db, "#пример")?;
    db.db
        .execute_batch("DROP TABLE note_pins; DROP TABLE tag_pins;")?;
    drop(db);
    let mut db = Store::open_profile(&location)?;
    assert_eq!(order(&db, "")?, [(id, false)]);
    db.set_note_pin(id, None, true)?;
    db.set_note_pin(id, Some("пример"), true)?;
    db.set_tag_pin("пример", true)?;
    let to = tempfile::tempdir()?;
    db.move_to(&location, to.path())?;
    drop(db);
    let db = Store::open_profile(&location)?;
    assert_eq!(order(&db, "")?, [(id, true)]);
    assert_eq!(order(&db, "#пример")?, [(id, true)]);
    assert_eq!(db.catalog()?.pinned_tags, ["пример"]);
    Ok(())
}

#[test]
fn deleting_pinned_parent_never_promotes_its_pin_to_global() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let id = note(&mut db, "#Планы/Май")?;
    db.set_note_pin(id, Some("планы"), true)?;
    db.set_tag_pin("планы", true)?;
    db.apply_tag_change(&db.catalog()?.tag_delete("Планы")?)?;
    assert_eq!(order(&db, "")?, [(id, false)]);
    assert_eq!(order(&db, "#май")?, [(id, false)]);
    assert!(db.catalog()?.pinned_tags.is_empty());
    Ok(())
}

#[test]
fn failed_pin_remap_rolls_back_tag_and_note_changes_together() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let id = note(&mut db, "#Проект/Май")?;
    db.set_note_pin(id, Some("проект"), true)?;
    db.set_tag_pin("проект", true)?;
    let plan = db.catalog()?.tag_rename("Проект", "Архив")?;
    db.db.execute_batch("CREATE TRIGGER fail_pin BEFORE INSERT ON tag_pins BEGIN SELECT RAISE(ABORT,'fail pin'); END")?;
    assert!(db.apply_tag_change(&plan).is_err());
    assert_eq!(order(&db, "#проект")?, [(id, true)]);
    assert!(order(&db, "#архив")?.is_empty());
    assert_eq!(db.catalog()?.pinned_tags, ["Проект"]);
    Ok(())
}

fn pinned(db: &Store, query: &str) -> Result<Vec<i64>> {
    Ok(order(db, query)?
        .into_iter()
        .filter_map(|(id, pinned)| pinned.then_some(id))
        .collect())
}

#[test]
fn reorder_uses_relative_ids_and_preserves_other_scopes_even_with_interleaved_ranks() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let a = note(&mut db, "Отчёт первый #Работа/Код #планы")?;
    let b = note(&mut db, "Список #работа/код #планы")?;
    let c = note(&mut db, "Отчёт второй #работа/код #планы")?;
    let d = note(&mut db, "Смета #работа/код #планы")?;
    for id in [a, b, c, d] {
        for scope in [None, Some("планы"), Some("Работа"), Some("работа/код")] {
            db.set_note_pin(id, scope, true)?;
        }
    }
    db.reorder_note_pin(a, c, Some("РАБОТА"), false)?;
    assert_eq!(pinned(&db, "#работа")?, [d, a, c, b]);
    assert_eq!(pinned(&db, "отчёт #Работа")?, [a, c]);
    assert_eq!(
        db.search_filtered("отчёт #работа", Filter::All, 1, true)?[0].id,
        a
    );
    db.reorder_note_pin(d, b, None, true)?;
    assert_eq!(pinned(&db, "")?, [c, b, d, a]);
    db.reorder_note_pin(a, c, None, true)?;
    assert_eq!(pinned(&db, "")?, [c, a, b, d]);
    db.reorder_note_pin(c, d, None, false)?;
    drop(db);
    let mut db = Store::open(root.path())?;
    assert_eq!(pinned(&db, "")?, [a, b, c, d]);
    assert_eq!(pinned(&db, "#Работа")?, [d, a, c, b]);
    for query in ["#планы", "#Работа/Код"] {
        assert_eq!(pinned(&db, query)?, [d, c, b, a]);
    }
    let new = note(&mut db, "Ещё одна #работа")?;
    db.set_note_pin(new, Some("работа"), true)?;
    db.set_note_pin(a, Some("работа"), true)?;
    assert_eq!(pinned(&db, "#работа")?, [new, d, a, c, b]);
    db.apply_tag_change(&db.catalog()?.tag_rename("работа", "Архивы")?)?;
    assert_eq!(pinned(&db, "#архивы")?, [new, d, a, c, b]);
    assert_eq!(pinned(&db, "")?, [a, b, c, d]);
    Ok(())
}

#[test]
fn reorder_rejects_hidden_or_stale_pins_and_preserves_hidden_slots() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let a = note(&mut db, "#a")?;
    let b = note(&mut db, "#b")?;
    let c = note(&mut db, "#c")?;
    let d = note(&mut db, "#d")?;
    for (id, tag) in [(a, "a"), (b, "b"), (c, "c"), (d, "d")] {
        db.set_note_pin(id, None, true)?;
        db.set_tag_pin(tag, true)?;
    }
    db.set_note_pin(a, None, false)?;
    db.set_tag_pin("a", false)?;
    db.change_shelf(&[c], ShelfAction::Archive, 1)?;
    for (missing, tag) in [(a, "a"), (c, "c"), (999, "deleted")] {
        assert!(db.reorder_note_pin(missing, b, None, true).is_err());
        assert!(db.reorder_note_pin(d, missing, None, false).is_err());
        assert!(db.reorder_tag_pin(tag, "b", true).is_err());
        assert!(db.reorder_tag_pin("d", tag, false).is_err());
    }
    assert!(db.reorder_note_pin(d, b, Some(""), true).is_err());
    assert!(db.reorder_note_pin(d, b, Some("b"), true).is_err());
    assert_eq!(pinned(&db, "")?, [d, b]);
    assert_eq!(db.catalog()?.pinned_tags, ["d", "b"]);
    db.reorder_note_pin(b, d, None, false)?;
    db.reorder_tag_pin("d", "b", true)?;
    db.change_shelf(&[c], ShelfAction::Unarchive, 2)?;
    assert_eq!(pinned(&db, "")?, [b, c, d]);
    assert_eq!(db.catalog()?.pinned_tags, ["b", "c", "d"]);
    Ok(())
}

#[test]
fn reordered_tag_branches_preserve_paths_and_split_ranks_survive_rename_and_merge() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let archived = note(&mut db, "#Планы")?;
    let id = note(&mut db, "#Планы #Работа/Код #Дом")?;
    for name in ["Планы", "Работа/Код", "работа"] {
        db.set_tag_pin(name, true)?;
    }
    db.change_shelf(&[archived], ShelfAction::Archive, 1)?;
    db.apply_tag_change(&db.catalog()?.tag_rename("Планы", "Задачи")?)?;
    db.change_shelf(&[archived], ShelfAction::Unarchive, 2)?;
    // The archived path and the renamed path start with identical ranks.
    assert_eq!(
        db.catalog()?.pinned_tags,
        ["Работа", "Работа/Код", "Задачи", "Планы"]
    );
    db.reorder_tag_pin("ПЛАНЫ", "задачи", false)?;
    assert_eq!(
        db.catalog()?.pinned_tags,
        ["Работа", "Работа/Код", "Планы", "Задачи"]
    );
    db.reorder_tag_pin("РАБОТА", "Задачи", true)?;
    assert_eq!(order(&db, "#работа/код")?, [(id, false)]);
    drop(db);
    let mut db = Store::open(root.path())?;
    assert_eq!(
        db.catalog()?.pinned_tags,
        ["Работа/Код", "Планы", "Задачи", "Работа"]
    );
    db.apply_tag_change(&db.catalog()?.tag_rename("Задачи", "Планы")?)?;
    db.set_tag_pin("дом", true)?;
    assert_eq!(
        db.catalog()?.pinned_tags,
        ["Дом", "Работа/Код", "Планы", "Работа"]
    );
    Ok(())
}

#[test]
fn no_op_drops_dont_write_and_failed_rank_changes_roll_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let a = note(&mut db, "#a")?;
    let b = note(&mut db, "#b")?;
    for (id, path) in [(a, "a"), (b, "b")] {
        db.set_note_pin(id, None, true)?;
        db.set_tag_pin(path, true)?;
    }
    db.db.execute_batch(
        "CREATE TRIGGER fail_note BEFORE INSERT ON note_pins WHEN new.rank=1
            BEGIN SELECT RAISE(ABORT,'fail pin'); END;
         CREATE TRIGGER fail_tag BEFORE UPDATE ON tag_pins WHEN new.rank=2
            BEGIN SELECT RAISE(ABORT,'fail tag'); END;",
    )?;
    db.reorder_note_pin(a, a, None, true)?;
    db.reorder_note_pin(b, a, None, false)?;
    db.reorder_tag_pin("a", "b", true)?;
    db.reorder_tag_pin("B", "b", false)?;
    assert!(db.reorder_note_pin(a, b, None, false).is_err());
    assert!(db.reorder_tag_pin("b", "a", true).is_err());
    assert_eq!(pinned(&db, "")?, [b, a]);
    assert_eq!(db.catalog()?.pinned_tags, ["b", "a"]);
    Ok(())
}

#[test]
fn first_page_does_not_classify_the_entire_library() -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    for _ in 0..30 {
        note(&mut db, "ordinary note")?;
    }
    db.set_note_pin(1, None, true)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    db.db.create_scalar_function(
        "stash_note",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |_| {
            observed.fetch_add(1, Ordering::Relaxed);
            Ok(true)
        },
    )?;
    let rows = db.search_filtered("", Filter::Notes, 4, true)?;
    assert_eq!(
        rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        [1, 30, 29, 28]
    );
    assert!(calls.load(Ordering::Relaxed) < 10);
    Ok(())
}

#[test]
fn virtual_task_hashtag_accepts_local_pins_and_reordering() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Store::open(root.path())?;
    let first = note(&mut db, "- [ ] Проверить журнал")?;
    let next = note(&mut db, "Список\n- [ ] Вложенная")?;
    let other = note(&mut db, "Обычный текст")?;
    let scope = Some("tasks");
    assert!(db.set_note_pin(other, scope, true).is_err());
    db.set_note_pin(first, scope, true)?;
    db.set_note_pin(next, scope, true)?;
    assert_eq!(pinned(&db, "#tasks")?, [next, first]);
    db.reorder_note_pin(first, next, scope, false)?;
    assert_eq!(pinned(&db, "#tasks")?, [first, next]);
    assert!(pinned(&db, "")?.is_empty());
    Ok(())
}
