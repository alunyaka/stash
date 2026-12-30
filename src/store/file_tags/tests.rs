use super::*;
use crate::location::Location;
use std::sync::atomic::AtomicBool;

fn draft(name: &str) -> Draft {
    Draft {
        body: name.into(),
        files: vec![Incoming::Png(vec![1]), Incoming::Png(vec![2])],
        ..Default::default()
    }
}

#[test]
fn labels_are_independent_searchable_and_shared_with_the_sidebar() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let mut index = LibraryIndex::default();
    let id = db.insert(&draft("Ревью #Команда"))?;
    db.refresh_index(&mut index)?;
    let first = db.file_library("", false, None, 1)?.remove(0);
    for invalid in [
        "tasks",
        "#taSks/foo",
        "snippets/python",
        "#Snippets",
        "foo//abc",
    ] {
        assert!(db.set_file_tags(&first, invalid).is_err(), "{invalid}");
    }
    let (_, change) =
        db.reversible(|db| db.set_file_tags(&first, "#Логи/База #логи/база,Логи/Сервер"))?;
    assert!(db.set_file_tags(&first, "запоздалая").is_err());
    let items = db.file_library("#лоГИ #КОМАНДА", false, None, 2)?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].position, 0);
    assert_eq!(items[0].tags, ["Логи/База", "Логи/Сервер"]);
    assert!(db
        .file_library_scoped("#логи", false, None, 4, false)?
        .is_empty());
    assert_eq!(db.file_library("#команда", false, None, 2)?.len(), 2);
    assert_eq!(db.gallery("#логи/база", false, 2)?, items);
    assert!(db.search("#логи/база", false, 2)?.is_empty());
    assert_eq!(db.search("", false, 2)?[0].tags, ["Команда"]);
    assert_eq!(db.refresh_index(&mut index)?.2, db.catalog()?);
    assert!(db.catalog()?.tags.contains(&("Логи".into(), 1)));
    db.undo_change(change.unwrap())?;
    assert!(!db.catalog()?.contains_tag("Логи"));
    assert_eq!(db.refresh_index(&mut index)?.2, db.catalog()?);
    db.set_file_tags(&first, "метка")?;
    db.change_shelf(&[id], ShelfAction::Archive, 1)?;
    assert!(!db.catalog()?.contains_tag("метка"));
    assert_eq!(db.file_library("#метка", true, None, 2)?.len(), 1);
    db.change_shelf(&[id], ShelfAction::Trash, 2)?;
    assert!(db.file_library("#метка", true, None, 2)?.is_empty());
    assert!(db.set_file_tags(&first, "").is_err());
    Ok(())
}

#[test]
fn tree_edits_and_undo_reconcile_file_only_and_shared_tags() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    db.insert(&draft("Журнал #архив"))?;
    let files = db.file_library("", false, None, 2)?;
    db.set_file_tags(&files[0], "#База/Логи #архив/логи")?;
    db.set_file_tags(&files[1], "#База")?;
    let merge = db.catalog()?.tag_rename("База", "архив")?;
    assert!(merge.is_merge());
    let (n, change) = db.reversible(|db| db.apply_tag_change(&merge))?;
    assert_eq!(n, 2);
    assert_eq!(db.file_library("", false, None, 1)?[0].tags.len(), 1);
    assert!(!db.catalog()?.contains_tag("База"));
    db.undo_change(change.unwrap())?;
    assert_eq!(db.file_library("#База", false, None, 3)?.len(), 2);
    let rename = db.catalog()?.tag_rename("архив", "работа")?;
    assert_eq!(db.apply_tag_change(&rename)?, 2);
    assert_eq!(db.file_library("#работа/логи", false, None, 3)?.len(), 1);
    assert_eq!(db.search("#работа", false, 3)?.len(), 1);
    let delete = db.catalog()?.tag_delete("База")?;
    assert_eq!(db.apply_tag_change(&delete)?, 2);
    let files = db.file_library("", false, None, 2)?;
    assert_eq!(files[0].tags, ["Логи", "работа/логи"]);
    assert!(files[1].tags.is_empty());
    let (_, change) = db.reversible(|db| db.set_file_tags(&files[0], ""))?;
    let fresh = db.file_library("", false, None, 1)?.remove(0);
    db.set_file_tags(&fresh, "новая")?;
    assert!(db.undo_change(change.unwrap()).is_err());
    assert_eq!(db.file_library("", false, None, 1)?[0].tags, ["новая"]);
    Ok(())
}

#[test]
fn labels_follow_retained_slots_renames_merges_backup_and_relocation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(&dir.path().join("Профиль"))?;
    let mut db = Store::open_profile(&profile)?;
    let first = db.insert(&draft("Первая"))?;
    let files = db.file_library("", false, None, 2)?;
    db.set_file_tags(&files[0], "удалить")?;
    db.set_file_tags(&files[1], "оставить")?;
    db.rename_file(first, 1, &files[1].file.path, "Карта.png")?;
    db.update(
        first,
        &Draft {
            body: "Новая версия".into(),
            files: vec![
                Incoming::File(files[1].file.path.clone()),
                Incoming::Png(vec![3]),
            ],
            ..Default::default()
        },
    )?;
    let items = db.file_library("", false, None, 2)?;
    assert_eq!(items[0].tags, ["оставить"]);
    assert_eq!(items[0].file.name, "Карта.png");
    assert!(items[1].tags.is_empty());
    assert!(db.set_file_tags(&files[1], "устарело").is_err());
    assert!(!db.catalog()?.contains_tag("удалить"));
    assert_eq!(db.catalog()?.untagged, 1);
    let second = db.insert(&draft("Вторая"))?;
    let merge = db
        .plan_merge(&[second, first], "Вместе", vec![])?
        .stage(&AtomicBool::new(false))?;
    let merged = merge.commit(&mut db, None)?;
    let snapshot = backup::create(db.root(), &dir.path().join("Копии"), false)?;
    let moved = dir.path().join("Новое место");
    fs::create_dir(&moved)?;
    db.move_to(&profile, &moved)?;
    let check = |db: &Store| -> Result<()> {
        let items = db.file_library("#оставить", false, None, 4)?;
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].entry_id, items[0].position), (merged, 2));
        assert_eq!(fs::read(&items[0].file.path)?, [2]);
        assert_eq!(db.file_library("#оставить", true, None, 4)?.len(), 1);
        Ok(())
    };
    check(&db)?;
    backup::restore(&profile, &moved, &snapshot.path, dir.path())?;
    check(&Store::open_profile(&profile)?)?;
    Ok(())
}
