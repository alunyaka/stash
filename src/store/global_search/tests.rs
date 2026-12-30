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

#[test]
fn sites_match_http_hosts_and_their_subdomains_only() {
    use super::sources::same_site;
    for (input, expected) in [
        ("EXAMPLE.org.", "example.org"),
        (
            "https://Docs.Example.org:8443/path?q=1#section",
            "docs.example.org",
        ),
        ("HTTP://ПРИМЕР.РФ./справка", "xn--e1afmkfd.xn--p1ai"),
        ("localhost:8080", "localhost"),
        ("127.0.0.1:8080/log", "127.0.0.1"),
        ("[2001:0db8::1]:443", "[2001:db8::1]"),
    ] {
        assert_eq!(site_host(input).as_deref(), Some(expected), "{input}");
    }
    for raw in [
        "",
        "https://",
        "not a site",
        "ftp://example.org",
        "file:///C:/test",
        "https:///bad",
        "https://example.org@wrong.test",
        ".example.org",
        "example.org..",
        "*.example.org",
        "bad..domain",
        "bad:port",
    ] {
        assert!(site_host(raw).is_none(), "{raw}");
    }
    for url in [
        "https://example.org/",
        "http://docs.example.org.",
        "https://More.Docs.Example.ORG:8443/articles",
    ] {
        assert!(same_site(url, "example.org"), "{url}");
    }
    for url in [
        "http://notexample.org/",
        "https://example.org.evil/",
        "https://example.com/example.org",
        "https://elsewhere.org/?site=example.org",
        "file://example.org/",
        "example.org",
        "http://.example.org",
    ] {
        assert!(!same_site(url, "example.org"), "{url}");
    }
    assert!(same_site("https://пример.рф/", "xn--e1afmkfd.xn--p1ai"));
    assert!(same_site("http://[::1]:8080/x", "[::1]"));
}

#[test]
fn picker_preserves_literals_and_keeps_source_values_outside_incomplete_phrases() {
    let raw = r#"текст "app:fake" APP:"Google Chrome" #work app:older site:docs.org"#;
    let ranges: Vec<_> = source_ranges(raw).map(|range| &raw[range]).collect();
    assert_eq!(
        ranges,
        [r#"APP:"Google Chrome""#, "app:older", "site:docs.org"]
    );
    let next = with_source_filter(raw, "app", "Mozilla Firefox");
    assert_eq!(
        next,
        r#"текст "app:fake" #work site:docs.org app:"Mozilla Firefox""#
    );
    assert_eq!(
        with_source_filter(&next, "site", ""),
        r#"текст "app:fake" #work app:"Mozilla Firefox""#
    );
    assert_eq!(with_source_filter("", "has", "source"), "has:source");
    assert_eq!(
        with_source_filter(raw, "has", "source"),
        r#"текст "app:fake" #work has:source"#
    );
    let incomplete = with_source_filter(r#""audit"#, "app", "Google Chrome");
    assert!(uses_sources(&incomplete));
    let now = Local::now().date_naive();
    assert_eq!(Query::parse(&incomplete, now).unwrap().terms, ["audit"]);
    for raw in [
        r#""site:example.org""#,
        "has:broken",
        r#"C:\app:foo"#,
        "https://site:9000",
    ] {
        assert!(!uses_sources(raw), "{raw}");
    }
    for raw in [
        "app:",
        "SITE:",
        "site:bad..org",
        r#"source:"   ""#,
        r#"app:""#,
    ] {
        assert!(uses_sources(raw));
        assert!(Query::parse(raw, now).is_err());
    }
    assert!(Query::parse(&"has:source ".repeat(33), now).is_err());
}

#[test]
fn capture_sources_are_explicit_filters_combined_with_words_types_tags_and_dates() -> Result<()> {
    use crate::store::CaptureSource;
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let source = CaptureSource {
        app: "Google Chrome".into(),
        title: "Заголовок #скрыто 100%".into(),
        url: "https://docs.example.org/article".into(),
    };
    let id = db.insert_captured(
        &Draft {
            body: "Первая запись\n- [ ] Купить чай @p2".into(),
            tags: vec!["работа/отчёт".into()],
            ..Default::default()
        },
        &source,
    )?;
    let other = db.insert_captured(
        &Draft {
            body: "Вторая запись".into(),
            ..Default::default()
        },
        &CaptureSource {
            app: "Блокнот".into(),
            ..Default::default()
        },
    )?;
    db.insert(&Draft {
        body: "site:example.org app:chrome".into(),
        ..Default::default()
    })?;
    let q = r#"type:note after:today #работа SITE:https://example.org/path App:"google CHROME" "первая запись" source:"ЗАГОЛОВОК #скрыто""#;
    let hits = search(&db, q)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, Target::Note(id));
    assert!(hits[0].detail.contains("Первая запись"));
    assert_eq!(
        search(&db, "type:note app:chrome")?[0].detail,
        "Google Chrome · docs.example.org"
    );
    assert_eq!(
        search(&db, "type:note source:заголовок")?[0].detail,
        "Google Chrome · docs.example.org"
    );
    assert_eq!(
        search(&db, "type:note app:ЛОКНО")?[0].target,
        Target::Note(other)
    );
    assert_eq!(search(&db, "type:note has:source")?.len(), 2);
    assert_eq!(
        search(&db, "type:note source:ARTICLE source:chrome")?.len(),
        1
    );
    assert_eq!(search(&db, "type:note source:100%")?.len(), 1);
    assert_eq!(search(&db, r#"type:note "site:example.org""#)?.len(), 1);
    assert!(
        matches!(search(&db, "type:task app:chrome чай")?[0].target, Target::Task(entry, _) if entry == id)
    );
    for raw in [
        "скрыто",
        "article",
        "блокнот",
        "source:100_",
        "site:example.org article",
        "site:example.org app:блокнот",
        "site:example.org before:today",
        "site:example.org #скрыто",
        "source:' OR 1=1",
    ] {
        assert!(search(&db, raw)?.is_empty(), "{raw}");
    }
    db.change_shelf(&[id], ShelfAction::Archive, 1)?;
    db.change_shelf(&[other], ShelfAction::Trash, 2)?;
    assert!(search(&db, "has:source")?.is_empty());
    Ok(())
}

#[test]
fn paths_match_one_file_and_its_parent_without_scanning_siblings() -> Result<()> {
    use crate::store::{CaptureSource, SaveTo};
    use std::sync::Arc;
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert_captured(
        &Draft {
            body: "Материалы\n- [ ] Прочитать".into(),
            ..Default::default()
        },
        &CaptureSource {
            url: "https://example.org/".into(),
            ..Default::default()
        },
    )?;
    let mut files = vec![];
    for folder in ["Папка А", "Папка Б"] {
        let path = dir.path().join(folder).join("тест.log");
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, "Первая строка\nстрока с маркером")?;
        files.push(Incoming::File(path));
    }
    db.plan_import(
        SaveTo::Append(id),
        Arc::new(Draft {
            files,
            ..Default::default()
        }),
    )?
    .record_paths(true)
    .stage(&AtomicBool::new(false))?
    .commit(&mut db, None)?;
    fs::remove_dir_all(dir.path().join("Папка А"))?;
    fs::remove_dir_all(dir.path().join("Папка Б"))?;
    assert_eq!(search(&db, "type:note source:папка")?.len(), 1);
    let file_hits = search(&db, "type:file has:source")?;
    assert_eq!(file_hits.len(), 2);
    assert!(file_hits.iter().all(|hit| hit.detail == "Путь вложения"));
    assert_eq!(
        search(&db, "type:note source:папка")?[0].detail,
        "Путь вложения"
    );
    assert_eq!(
        search(&db, "type:note site:example.org")?[0].detail,
        "example.org"
    );
    assert!(search(&db, "type:file site:example.org")?.is_empty());
    assert!(search(&db, "type:task source:папка")?.is_empty());
    assert!(search(&db, r#"source:"Папка А" source:"Папка Б""#)?.is_empty());
    let q = r#"ext:log source:"ПАПКА Б" маркером"#;
    let hits = search(&db, q)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, Target::File(id, 1));
    assert_eq!(hits[0].line, Some(2));
    run(
        dir.path(),
        &db.links()?,
        q,
        Local::now().naive_local(),
        &AtomicBool::new(false),
        |update| {
            if let Update::Initial { files, .. } = update {
                assert_eq!(files, 1);
            }
            true
        },
    )?;
    db.forget_file_source(id, 1)?;
    assert!(search(&db, q)?.is_empty());
    db.forget_sources(id)?;
    assert!(search(&db, "has:source")?.is_empty());
    assert_eq!(search(&db, "type:file маркером")?.len(), 2);
    Ok(())
}

#[test]
fn task_filter_finds_parent_description_without_duplicating_local_checklist() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&Draft {
        body: "Релиз\nОтправить уведомление\n- [ ] Подзадача".into(),
        tags: vec!["tasks".into()],
        ..Default::default()
    })?;
    db.set_note_pin(id, None, true)?;
    assert_eq!(search(&db, "is:pinned")?.len(), 1);
    assert_eq!(search(&db, "#tasks no:tags")?.len(), 1);
    assert_eq!(
        search(&db, "#tasks Подзадача")?[0].target,
        Target::Task(id, 2)
    );
    assert_eq!(
        search(&db, "#tasks уведомление")?[0].target,
        Target::Task(id, 2)
    );
    assert_eq!(search(&db, "уведомление")?.len(), 1);
    assert!(search(&db, "type:note уведомление")?.is_empty());
    db.insert(&Draft {
        tags: vec!["snippets/python".into()],
        body: "print('hi')".into(),
        ..Default::default()
    })?;
    assert_eq!(search(&db, "no:tags #snippets")?.len(), 1);
    Ok(())
}

#[test]
fn file_tags_match_only_the_correct_attachment_in_global_search() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&Draft {
        body: "Фото #проект".into(),
        files: vec![Incoming::Png(vec![1]); 3],
        ..Default::default()
    })?;
    let item = db.file_library("", false, None, 3)?.remove(1);
    db.set_file_tags(&item, "#референсы/осень")?;
    for raw in [
        "#референсы",
        "type:image #осень",
        "#проект #референсы/осень",
        "type:file осень",
    ] {
        let hits = search(&db, raw)?;
        if raw == "type:image #осень" {
            assert!(hits.is_empty());
        } else {
            assert_eq!(hits.len(), 1, "{raw}");
            assert_eq!(hits[0].target, Target::File(id, 1));
        }
    }
    assert_eq!(search(&db, "type:file #проект")?.len(), 3);
    Ok(())
}
