use super::*;
use crate::store::links::Target;

fn note(body: &str, files: Vec<Incoming>) -> Draft {
    Draft {
        body: body.into(),
        files,
        ..Draft::default()
    }
}

#[test]
fn editor_appends_only_new_slots_and_preserves_every_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    let log = dir.path().join("a.log");
    fs::write(&log, "timeout")?;
    let id = store.insert(&note(
        "Обзор",
        vec![Incoming::File(log), Incoming::Png(vec![1])],
    ))?;
    let ocr = store.next_image()?.unwrap();
    store.save_ocr(&ocr, Ok("СнимокДня".into()))?;
    store.set_image_width(id, 1, &ocr.path, Some(40))?;
    store.rename_file(id, 1, &ocr.path, "Схема.png")?;
    let original = store.search("", false, 1)?.remove(0);
    store.set_file_bookmark(Target::File(id, 0), &original.files[0].path, 1, true)?;
    let next = dir.path().join("events.log");
    fs::write(&next, "updates")?;
    let mut files: Vec<_> = original
        .files
        .iter()
        .map(|f| Incoming::File(f.path.clone()))
        .collect();
    files.extend([Incoming::File(next), Incoming::Png(vec![2])]);
    let draft = Arc::new(note("Дополнение", files));
    let plan = store.plan_import(SaveTo::Edit(id), draft)?;
    let staged = plan.stage(&AtomicBool::new(false))?;
    assert_eq!(staged.staged.files.len(), 2);
    assert_eq!(staged.staged.files[1].name, "Снимок-4.png");
    assert_eq!(staged.commit(&mut store, Some(&original))?, id);
    let entry = store
        .search("СнимокДня timeout updates", false, 1)?
        .remove(0);
    assert_eq!(entry.files.len(), 4);
    assert_eq!(entry.files[..2], original.files);
    assert_eq!(store.ocr_results(id)?[&1].as_deref(), Ok("СнимокДня"));
    assert_eq!(store.next_image()?.unwrap().position, 3);
    assert!(store.file_bookmarks(Target::File(id, 0))?.contains(&1));
    assert_eq!(fs::read(&entry.files[3].path)?, [2]);
    assert_eq!(fs::read_dir(&store.attachments)?.count(), 1);
    Ok(())
}

#[test]
fn stale_editor_cannot_remove_a_quick_attachment_or_overwrite_new_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut other = Store::open(dir.path())?;
    let id = store.insert(&note("Старая", vec![]))?;
    let old = store.search("", false, 1)?.remove(0);
    let plain = note("С другой машины", vec![]);
    other.append_quick(id, &note("Новая строка", vec![]))?;
    assert!(store.update_checked(&old, &plain).is_err());
    let latest = store.search("", false, 1)?.remove(0);
    other.append_quick(id, &note("", vec![Incoming::Png(vec![1])]))?;
    assert!(store.update_checked(&latest, &plain).is_err());
    let entry = store.search("", false, 1)?.remove(0);
    assert_eq!(entry.body, "Старая\nНовая строка");
    assert_eq!(fs::read(&entry.files[0].path)?, [1]);
    let draft = Arc::new(note(
        "Изменение",
        vec![
            Incoming::File(entry.files[0].path.clone()),
            Incoming::Png(vec![9]),
        ],
    ));
    let staged = store
        .plan_import(SaveTo::Edit(id), draft)?
        .stage(&AtomicBool::new(false))?;
    assert!(store.db.is_autocommit());
    other.append_quick(id, &note("", vec![Incoming::Png(vec![2])]))?;
    assert!(staged.commit(&mut store, Some(&entry)).is_err());
    let updated = store.search("", false, 1)?.remove(0);
    assert_eq!(updated.files[0], entry.files[0]);
    assert_eq!(fs::read(&updated.files[1].path)?, [2]);
    assert_eq!(fs::read_dir(&store.attachments)?.count(), 1);
    Ok(())
}

#[test]
fn staged_quick_capture_reads_latest_text_and_discards_cancelled_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    let id = store.insert(&note("А", vec![]))?;
    let input = Arc::new(note("Конец", vec![Incoming::Png(vec![2])]));
    let plan = store.plan_import(SaveTo::Append(id), input.clone())?;
    assert!(plan.stage(&AtomicBool::new(true)).is_err());
    assert_eq!(fs::read_dir(&store.attachments)?.count(), 0);
    let staged = store
        .plan_import(SaveTo::Append(id), input.clone())?
        .stage(&AtomicBool::new(false))?;
    drop(staged);
    assert_eq!(fs::read_dir(&store.attachments)?.count(), 0);
    let staged = store
        .plan_import(SaveTo::Append(id), input)?
        .stage(&AtomicBool::new(false))?;
    assert!(store.db.is_autocommit());
    store.update(id, &note("Новое начало", vec![]))?;
    staged.commit(&mut store, None)?;
    let row = store.search("", false, 1)?.remove(0);
    assert_eq!(row.body, "Новое начало\nКонец");
    assert_eq!(fs::read(&row.files[0].path)?, [2]);
    Ok(())
}

#[test]
fn partial_publish_never_leaves_an_unreferenced_slot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    store.insert(&note("А", vec![Incoming::Png(vec![0])]))?;
    let entry = store.search("", false, 1)?.remove(0);
    let folder = entry.files[0].path.parent().unwrap();
    let conflict = folder.join("2.png");
    fs::write(&conflict, [3])?;
    let draft = note(
        "Б",
        vec![
            Incoming::File(entry.files[0].path.clone()),
            Incoming::Png(vec![1]),
            Incoming::Png(vec![2]),
        ],
    );
    assert!(store.update_checked(&entry, &draft).is_err());
    assert!(!folder.join("1.png").exists());
    assert_eq!(fs::read(&conflict)?, [3]);
    assert_eq!(fs::read_dir(&store.attachments)?.count(), 1);
    let actual = store.search("", false, 1)?.remove(0);
    assert_eq!(actual.body, "А");
    assert_eq!(actual.files, entry.files);
    Ok(())
}
