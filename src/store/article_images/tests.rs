use super::*;
use crate::location::Location;
use std::sync::{atomic::AtomicBool, Arc};

const A: &str = "0123456789abcdef0123456789abcdef";
const B: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn source() -> CaptureSource {
    CaptureSource {
        app: "Google Chrome".into(),
        title: "Заголовок окна".into(),
        url: "https://example.test/secret".into(),
    }
}

fn draft(tokens: &[&str]) -> Draft {
    let mut article = Draft {
        body: "# Статья".into(),
        ..Default::default()
    };
    for (i, token) in tokens.iter().enumerate() {
        article
            .body
            .push_str(&format!("\n\n![Схема {i}](stash-image:{token})"));
        article.files.push(Incoming::Png(vec![i as u8]));
    }
    article
}

fn plan(db: &Store, tokens: &[&str]) -> Result<ImportPlan> {
    db.plan_article(
        Arc::new(draft(tokens)),
        source(),
        tokens.iter().map(|t| t.to_string()).collect(),
    )
}

fn import(db: &mut Store, tokens: &[&str]) -> Result<i64> {
    plan(db, tokens)?
        .stage(&AtomicBool::new(false))?
        .commit(db, None)
}

fn latest(db: &Store) -> Result<Entry> {
    Ok(db.search("", false, 1)?.remove(0))
}

#[test]
fn tokens_are_strict_unique_and_bound_only_to_own_png_slots() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    for tokens in [
        &["short"][..],
        &["ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"][..],
        &[A, A][..],
    ] {
        assert!(plan(&db, tokens).is_err());
    }
    assert!(db
        .plan_article(Arc::new(draft(&[A])), source(), vec![])
        .is_err());
    let mut invalid = draft(&[A]);
    invalid.files[0] = Incoming::File(home.path().join("photo.png"));
    assert!(db
        .plan_article(Arc::new(invalid), source(), vec![A.into()])
        .is_err());
    let text = import(&mut db, &[])?;
    assert_eq!(db.sources(text)?.capture, source());
    assert!(db.article_images(text)?.is_empty());
    let no_source = db
        .plan_article(
            Arc::new(draft(&[A])),
            CaptureSource::default(),
            vec![A.into()],
        )?
        .record_paths(true)
        .stage(&AtomicBool::new(false))?
        .commit(&mut db, None)?;
    assert!(db.sources(no_source)?.is_empty());
    assert_eq!(db.article_images(no_source)?, [(0, A.into())]);
    assert!(!db
        .db
        .prepare("SELECT 1 FROM capture_sources WHERE entry_id=?")?
        .exists([no_source])?);
    Ok(())
}

#[test]
fn sources_and_image_bindings_commit_together_or_not_at_all() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    assert!(plan(&db, &[])?.stage(&AtomicBool::new(true)).is_err());
    assert!(plan(&db, &[A])?.stage(&AtomicBool::new(true)).is_err());
    db.db.execute_batch(
        "CREATE TRIGGER reject_second BEFORE INSERT ON article_images WHEN NEW.position=1
           BEGIN SELECT RAISE(FAIL,'image'); END;",
    )?;
    assert!(import(&mut db, &[A, B]).is_err());
    for table in [
        "entries",
        "content",
        "files",
        "capture_sources",
        "article_images",
    ] {
        assert!(
            !db.db
                .prepare(&format!("SELECT 1 FROM {table}"))?
                .exists([])?,
            "{table}"
        );
    }
    assert_eq!(fs::read_dir(&db.attachments)?.count(), 0);
    assert!(!db.db.prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}

#[test]
fn inline_images_follow_renames_edits_and_reorders_but_not_replacement_files() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    let id = import(&mut db, &[A, B])?;
    db.forget_sources(id)?;
    db.forget_all_sources()?;
    let before = latest(&db)?;
    db.rename_file(id, 1, &before.files[1].path, "Диаграмма.png")?;
    db.append_quick(
        id,
        &Draft {
            body: "Позже".into(),
            files: vec![Incoming::Png(vec![5])],
            ..Default::default()
        },
    )?;
    assert_eq!(db.article_images(id)?, [(0, A.into()), (1, B.into())]);
    let row = latest(&db)?;
    let reorder = Draft {
        body: row.body.clone(),
        files: [1, 2, 0]
            .into_iter()
            .map(|i| Incoming::File(row.files[i].path.clone()))
            .collect(),
        ..Default::default()
    };
    db.update_checked(&row, &reorder)?;
    let row = latest(&db)?;
    assert_eq!(row.files[0].name, "Диаграмма.png");
    assert_eq!(fs::read(&row.files[0].path)?, [1]);
    assert_eq!(db.article_images(id)?, [(0, B.into()), (2, A.into())]);
    assert!(db.sources(id)?.is_empty());
    let replace = Draft {
        body: row.body.clone(),
        files: vec![
            Incoming::Png(vec![7]),
            Incoming::File(row.files[2].path.clone()),
        ],
        ..Default::default()
    };
    db.update_checked(&row, &replace)?;
    assert_eq!(db.article_images(id)?, [(1, A.into())]);
    assert_eq!(fs::read(&latest(&db)?.files[1].path)?, [0]);
    db.change_shelf(&[id], ShelfAction::Trash, 1)?;
    assert_eq!(db.article_images(id)?.len(), 1);
    db.change_shelf(&[id], ShelfAction::Purge, 2)?;
    assert!(db.article_images(id)?.is_empty());
    Ok(())
}

#[test]
fn merge_disambiguates_repeated_tokens_without_modifying_archived_originals() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    let first = import(&mut db, &[A])?;
    let second = import(&mut db, &[B, A])?;
    let merged = db
        .plan_merge(&[first, second], "Обзор", vec![])?
        .stage(&AtomicBool::new(false))?
        .commit(&mut db, None)?;
    let row = latest(&db)?;
    let images = db.article_images(merged)?;
    assert_eq!(row.id, merged);
    assert_eq!(row.files.len(), 3);
    assert_eq!(images.len(), 3);
    assert_eq!(images[0], (0, A.into()));
    assert_eq!(images[1], (1, B.into()));
    assert_ne!(images[2].1, A);
    assert_eq!(
        markers(&row.body)
            .map(|(_, token)| token)
            .collect::<Vec<_>>(),
        [A, B, images[2].1.as_str()]
    );
    assert_eq!(fs::read(&row.files[2].path)?, [1]);
    assert!(db.sources(merged)?.is_empty());
    db.undo_merge(&[first, second], merged, 1)?;
    assert_eq!(db.article_images(second)?, [(0, B.into()), (1, A.into())]);
    assert_eq!(latest(&db)?.body, draft(&[B, A]).body);
    assert_eq!(db.sources(first)?.capture, source());
    Ok(())
}

#[test]
fn old_libraries_upgrade_and_keep_images_on_relocation_and_restore() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(&dir.path().join("profile"))?;
    let mut db = Store::open_profile(&profile)?;
    // A literal marker in a note predating the feature cannot bind a file.
    let old = db.insert(&draft(&[A]))?;
    db.db.execute_batch("DROP TABLE article_images;")?;
    drop(db);
    let mut db = Store::open_profile(&profile)?;
    assert!(db.article_images(old)?.is_empty());
    let id = import(&mut db, &[A])?;
    let target = dir.path().join("moved");
    fs::create_dir(&target)?;
    db.move_to(&profile, &target)?;
    drop(db);
    let mut db = Store::open_profile(&profile)?;
    assert_eq!(db.article_images(id)?, [(0, A.into())]);
    let backup = backup::create(db.root(), &dir.path().join("backups"), false)?;
    db.change_shelf(&[id], ShelfAction::Trash, 1)?;
    db.change_shelf(&[id], ShelfAction::Purge, 2)?;
    backup::restore(&profile, db.root(), &backup.path, dir.path())?;
    let restored = Store::open_profile(&profile)?;
    assert_eq!(restored.article_images(id)?, [(0, A.into())]);
    assert_eq!(fs::read(&latest(&restored)?.files[0].path)?, [0]);
    assert_eq!(restored.sources(id)?.capture, source());
    Ok(())
}

#[test]
fn inline_file_and_screenshot_bindings_follow_ordinary_edits_and_removals() -> Result<()> {
    let home = tempfile::tempdir()?;
    let source = home.path().join("данные.log");
    fs::write(&source, "example")?;
    let mut db = Store::open(home.path())?;
    let mut draft = Draft {
        body: format!("Текст\n\n[данные.log](stash-file:{A})\n\nПосле"),
        files: vec![Incoming::File(source)],
        inline: vec![(0, A.to_owned())],
        ..Default::default()
    };
    let id = db.insert(&draft)?;
    let old = db.editor_entry(id)?;
    db.rename_file(id, 0, &old.files[0].path, "отчёт.log")?;
    let old = db.editor_entry(id)?;
    draft.files = vec![
        Incoming::File(old.files[0].path.clone()),
        Incoming::Png(vec![1]),
    ];
    draft.body.push_str(&format!("\n\n![Фото](stash-file:{B})"));
    draft.inline.push((1, B.to_owned()));
    db.update_checked(&old, &draft)?;
    drop(db);
    let mut db = Store::open(home.path())?;
    assert_eq!(db.article_images(id)?, draft.inline);
    let old = db.editor_entry(id)?;
    assert_eq!(old.files[0].name, "отчёт.log");
    assert_eq!(old.body, draft.body);
    assert_eq!(fs::read(&old.files[0].path)?, b"example");
    let updated = Draft {
        body: format!("Только картинка\n\n![Фото](stash-file:{B})"),
        files: vec![Incoming::File(old.files[1].path.clone())],
        inline: vec![(0, B.to_owned())],
        ..Default::default()
    };
    db.update_checked(&old, &updated)?;
    assert_eq!(db.article_images(id)?, updated.inline);
    assert_eq!(fs::read(&db.editor_entry(id)?.files[0].path)?, [1]);
    Ok(())
}

#[test]
fn invalid_or_unbound_file_markers_cannot_claim_another_file() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    let mut draft = Draft {
        body: format!("Вложение\n\n[a.log](stash-file:{A})"),
        files: vec![Incoming::Png(vec![1]), Incoming::Png(vec![2])],
        ..Default::default()
    };
    for bindings in [
        vec![(0, A), (0, B)],
        vec![(0, A), (1, A)],
        vec![(2, A)],
        vec![(1, "../file.txt")],
    ] {
        draft.inline = bindings
            .into_iter()
            .map(|(i, t)| (i, t.to_owned()))
            .collect();
        assert!(db.insert(&draft).is_err());
    }
    let invalid_text = format!("[a](stash-file:{A} \"title\")\n\n`[a](stash-file:{A})`\n\n[b](file:///private)\n\nПример [a](stash-file:{A})");
    assert_eq!(inline_attachments(&invalid_text).count(), 0);
    assert!(db.search("", false, 1)?.is_empty());
    Ok(())
}
