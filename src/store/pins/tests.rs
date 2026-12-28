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
