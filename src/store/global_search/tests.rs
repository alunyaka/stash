use super::*;
use crate::store::{Draft, Incoming, ShelfAction};
use std::fs;

pub(super) fn search(store: &Store, q: &str) -> Result<Vec<Hit>> {
    let mut result = Vec::new();
    run(
        store.root(),
        &store.links()?,
        q,
        Local::now().naive_local(),
        &AtomicBool::new(false),
        |update| {
            match update {
                Update::Initial { hits, .. } => result = hits,
                Update::Scanned { hit, .. } => result.extend(hit),
            }
            true
        },
    )?;
    Ok(result)
}

#[test]
fn filters_objects_instead_of_returning_all_sibling_tasks_and_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let log = dir.path().join("Ошибка.LOG");
    fs::write(&log, "Этап один\nЭтап два")?;
    let src = db.insert(&Draft {
        body: "Первая запись [[Нет цели]]\n- [ ] Первый #work/logs @due(2020-03-01)\n- [x] Второй #workshop @due(2020-03-01)".into(),
        tags: vec!["общее".into()],
        starred: true,
        files: vec![Incoming::File(log)],
        ..Draft::default()
    })?;
    let snip = db.insert(&Draft {
        body: "rule sample {condition: false}".into(),
        snippet_title: "Пустая сигнатура".into(),
        tags: vec!["snippets/yara".into(), "общее".into()],
        ..Draft::default()
    })?;
    db.set_note_pin(src, Some("work"), true)?;
    assert_eq!(search(&db, "is:pinned #work")?.len(), 1);
    assert_eq!(search(&db, "is:pinned #общее")?.len(), 0);
    assert_eq!(search(&db, "is:pinned")?.len(), 1);
    assert_eq!(search(&db, "#общее")?.len(), 5);
    assert_eq!(search(&db, "type:task #work")?.len(), 1);
    assert_eq!(search(&db, "type:task #work is:done")?.len(), 0);
    assert_eq!(search(&db, "type:task is:starred overdue")?.len(), 1);
    assert_eq!(
        search(&db, "lang:YARA сигнатура false")?[0].target,
        Target::Snippet(snip)
    );
    assert_eq!(
        search(&db, "ext:.log ошибка этап")?[0].target,
        Target::File(src, 0)
    );
    assert_eq!(
        search(&db, "type:note is:broken")?[0].target,
        Target::Note(src)
    );
    assert!(search(&db, "no:tags")?.is_empty());
    assert_eq!(search(&db, "date:today type:file type:snippet")?.len(), 2);
    assert!(search(&db, "before:today")?.is_empty());
    assert!(search(&db, "after:1d")?.len() >= 5);
    assert!(search(&db, "after:12.33.55").is_err());
    db.change_shelf(&[src], ShelfAction::Archive, 0)?;
    db.change_shelf(&[snip], ShelfAction::Trash, 0)?;
    assert!(search(&db, "*")?.is_empty());
    Ok(())
}

#[test]
fn searches_past_the_index_and_across_pages_retaining_real_line_numbers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let path = dir.path().join("app.log");
    let header = "раз\r\nдва\rтри\n";
    let filler = "x".repeat(12 * 48 * 1024 - header.len() - 3);
    fs::write(&path, format!("{header}{filler}Connection refused!\nпозже"))?;
    let binary = dir.path().join("binary");
    fs::write(&binary, b"\x00Connection refused!")?;
    let id = db.insert(&Draft {
        files: vec![Incoming::File(binary), Incoming::File(path)],
        ..Draft::default()
    })?;
    let hits = search(&db, r#""connection refused" ПОЗЖЕ"#)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, Target::File(id, 1));
    assert_eq!(hits[0].line, Some(4));
    assert!(hits[0].detail.contains("Connection refused!"));
    let links = db.links()?;
    let cancel = AtomicBool::new(false);
    run(
        dir.path(),
        &links,
        "connection",
        Local::now().naive_local(),
        &cancel,
        |update| {
            assert!(matches!(update, Update::Initial { files: 2, .. }));
            cancel.store(true, Ordering::Relaxed);
            true
        },
    )?;
    Ok(())
}

#[test]
fn unrecognized_colons_and_quoted_operators_are_literal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    store.insert(&Draft {
        body: r#"Дата 10:30 C:\App\run.log https://example.net is:done"#.into(),
        ..Draft::default()
    })?;
    assert_eq!(
        search(
            &store,
            r#"10:30 C:\App\run.log https://example.net "is:done""#
        )?
        .len(),
        1
    );
    Ok(())
}
