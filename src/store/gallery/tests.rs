use super::*;
use crate::location::Location;

fn attachment(dir: &Path, name: &str) -> Result<Incoming> {
    let path = dir.join(name);
    fs::write(&path, [0, 1, 2])?;
    Ok(Incoming::File(path))
}

#[test]
fn gallery_counts_images_orders_tiles_and_searches_the_parent_note_before_limiting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let older = db.insert(&Draft {
        body: "## Релиз\nСборка #Проект/Сайт".into(),
        tags: vec!["Тест".into()],
        files: vec![
            attachment(dir.path(), "Макет.JpEg")?,
            attachment(dir.path(), "trace.png.log")?,
            Incoming::Png(vec![4]),
        ],
        ..Default::default()
    })?;
    let job = db.next_image()?.unwrap();
    assert!(db.save_ocr(&job, Ok("Непредвиденная ошибка".into()))?);
    let newer = db.insert(&Draft {
        files: vec![attachment(dir.path(), "Заставка.WEBP")?],
        ..Default::default()
    })?;
    db.insert(&Draft {
        body: "Релиз без снимков".into(),
        ..Default::default()
    })?;

    let tiles = db.gallery("", false, 10)?;
    assert_eq!(db.catalog()?.images, 3);
    assert_eq!(
        tiles
            .iter()
            .map(|t| (t.entry_id, t.position))
            .collect::<Vec<_>>(),
        [(newer, 0), (older, 0), (older, 2)]
    );
    assert_eq!(tiles[1].title, "Релиз");
    assert_eq!(tiles[1].file.name, "Макет.JpEg");
    assert_eq!(fs::read(&tiles[2].file.path)?, [4]);
    assert_eq!(db.gallery("макет", false, 10)?.len(), 2);
    let matches = db.gallery("сбор #проект #тест ошиб", false, 1)?;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].entry_id, older);
    assert!(db.gallery("#проек", false, 10)?.is_empty());
    assert!(db.gallery("ошибка", true, 10)?.is_empty());
    assert!(db.gallery("", false, 0)?.is_empty());
    Ok(())
}

#[test]
fn gallery_omits_trash_and_keeps_archived_images_separate_until_restored() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&Draft {
        files: vec![Incoming::Png(vec![0]), Incoming::Png(vec![1])],
        ..Default::default()
    })?;
    let job = db.next_image()?.unwrap();
    assert!(db.save_ocr(&job, Ok("Парковка".into()))?);
    db.change_shelf(&[id], ShelfAction::Archive, 1)?;
    assert_eq!(db.catalog()?.images, 0);
    assert!(db.gallery("парк", false, 10)?.is_empty());
    assert_eq!(db.gallery("парк", true, 10)?.len(), 2);
    db.change_shelf(&[id], ShelfAction::Trash, 2)?;
    assert!(db.gallery("", true, 10)?.is_empty());
    assert!(db.gallery("", false, 10)?.is_empty());
    assert_eq!(db.catalog()?.images, 0);
    db.change_shelf(&[id], ShelfAction::Restore, 3)?;
    assert_eq!(db.gallery("", true, 10)?.len(), 2);
    assert_eq!(db.catalog()?.images, 0);
    db.change_shelf(&[id], ShelfAction::Unarchive, 4)?;
    assert_eq!(db.gallery("парк", false, 10)?.len(), 2);
    assert_eq!(db.catalog()?.images, 2);
    Ok(())
}

#[test]
fn image_width_is_bounded_and_tracks_the_file_across_edits_and_reordering() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&Draft {
        files: vec![
            Incoming::Png(vec![0]),
            Incoming::Png(vec![1]),
            attachment(dir.path(), "server.log")?,
        ],
        ..Default::default()
    })?;
    let old = db.search("", false, 1)?.remove(0).files;
    db.set_image_width(id, 0, &old[0].path, Some(15))?;
    db.set_image_width(id, 1, &old[1].path, Some(100))?;
    for width in [14, 101] {
        assert!(db
            .set_image_width(id, 0, &old[0].path, Some(width))
            .is_err());
    }
    assert!(db.set_image_width(id, 2, &old[2].path, Some(60)).is_err());
    let mut edit = Draft {
        body: "Новый текст".into(),
        files: old.iter().map(|f| Incoming::File(f.path.clone())).collect(),
        ..Default::default()
    };
    db.update(id, &edit)?;
    assert_eq!(db.gallery("", false, 1)?[0].file.width_pct, Some(15));
    edit.files.swap(0, 1);
    edit.files[2] = Incoming::Png(vec![2]);
    db.update(id, &edit)?;
    assert!(db.set_image_width(id, 0, &old[0].path, None).is_err());
    drop(db);

    let mut db = Store::open(dir.path())?;
    let files = db.search("новый", false, 1)?.remove(0).files;
    assert_eq!(files[0].width_pct, Some(100));
    assert_eq!(files[1].width_pct, Some(15));
    assert_eq!(files[2].width_pct, None);
    assert_eq!(fs::read(&files[0].path)?, [1]);
    db.set_image_width(id, 0, &files[0].path, None)?;
    let tiles = db.gallery("", false, 3)?;
    assert_eq!(tiles[0].file.width_pct, None);
    assert_eq!(tiles[1].file.width_pct, Some(15));
    Ok(())
}

#[test]
fn image_layout_and_ocr_survive_relocation_and_are_removed_on_purge() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(&dir.path().join("Stash"))?;
    let mut db = Store::open_profile(&profile)?;
    let id = db.insert(&Draft {
        files: vec![Incoming::Png(vec![5, 6])],
        ..Default::default()
    })?;
    let job = db.next_image()?.unwrap();
    assert!(db.save_ocr(&job, Ok("Регистрация".into()))?);
    db.set_image_width(id, 0, &job.path, Some(50))?;
    db.set_image_width(id, 0, &job.path, Some(75))?;
    let target = dir.path().join("Переезд");
    fs::create_dir(&target)?;
    assert_eq!(db.move_to(&profile, &target)?, None);
    drop(db);

    let mut db = Store::open_profile(&profile)?;
    let tile = db.gallery("регист", false, 1)?.remove(0);
    assert_eq!(tile.file.width_pct, Some(75));
    assert!(tile.file.path.starts_with(&target));
    assert_eq!(fs::read(&tile.file.path)?, [5, 6]);
    assert!(db.set_image_width(id, 0, &job.path, None).is_err());
    db.change_shelf(&[id], ShelfAction::Trash, 1)?;
    assert!(db.set_image_width(id, 0, &tile.file.path, None).is_err());
    assert_eq!(db.purge_expired(1 + TRASH_LIFETIME)?, 1);
    assert!(!tile.file.path.exists());
    assert!(db.ocr_results(id)?.is_empty());
    let layouts: usize = db
        .db
        .query_row("SELECT count(*) FROM image_layout", [], |r| r.get(0))?;
    assert_eq!(layouts, 0);
    Ok(())
}
