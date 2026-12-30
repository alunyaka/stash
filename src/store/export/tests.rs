use super::*;
use crate::store::{tasks, valid_file_name, Draft, Incoming, ShelfAction};
use Target::*;

fn note(body: &str) -> Draft {
    Draft {
        body: body.into(),
        ..Draft::default()
    }
}

fn page(dir: &Path, section: &str, id: i64) -> Result<String> {
    let path = fs::read_dir(dir.join(section))?
        .filter_map(|entry| entry.ok())
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{id} "))
        })
        .context("Missing page")?
        .path();
    Ok(fs::read_to_string(path)?)
}

#[test]
fn export_preserves_source_but_makes_markdown_links_portable() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    let doc = store.insert(&note("# Отчёт\n\n## Проверка журнала\nОбычная заметка"))?;
    let task = store.insert(&note("- [ ] Проверить @due(2026-03-05T12:15) @p1"))?;
    let code = "  # [[Отчёт]]\nprint('```')\n";
    let snippet = store.insert(&Draft {
        snippet_title: "Декодер".into(),
        tags: vec!["snippets/python".into()],
        ..note(code)
    })?;
    let log = home.path().join("run.LOG");
    let bytes = "лог\n".repeat(90_000);
    fs::write(&log, &bytes)?;
    let file = store.insert(&Draft {
        files: vec![Incoming::File(log), Incoming::Png(vec![0, 255, 42])],
        ..Draft::default()
    })?;
    let body="# Оглавление\n[[Отчёт#Проверка журнала|прочитать]] [[Проверить]] [[Декодер]] [[run.LOG:25]] [[Неизвестно]]\n\n`[[Декодер]]`";
    let src = store.insert(&Draft {
        starred: true,
        tags: vec!["Работа/Сегодня".into()],
        ..note(body)
    })?;
    store.set_link(File(file, 0), Note(doc), true)?;
    let links = store.links()?;
    let progress = Progress::default();
    let dir = run(home.path(), out.path(), &links, false, &progress)?;
    assert_eq!(progress.counts(), (5, 2));
    let index = fs::read_to_string(dir.join("index.md"))?;
    assert!(index.contains("## Сниппеты"));
    assert!(index.contains("## Задачи"));
    assert!(index.contains("## Файлы"));
    assert!(!index.contains(&home.path().display().to_string()));
    assert!(!dir.join("stash.sqlite3").exists());
    let source = page(&dir, "notes", src)?;
    assert!(source.contains(&format!(
        "[прочитать](../notes/{doc}%20{}.md#{})",
        markdown::url("Отчёт"),
        markdown::url("проверка-журнала")
    )));
    assert!(source.contains(&format!("[Проверить](../tasks/{task}%20")));
    assert!(source.contains("#task-2)"));
    assert!(source.contains(&format!("[Декодер](../snippets/{snippet}%20")));
    assert!(source.contains(&format!(
        "[run.LOG:25](../attachments/{file}-1%20run.LOG#L25)"
    )));
    assert!(source.contains("[[Неизвестно]]"));
    assert!(source.contains("`[[Декодер]]`"));
    assert!(source.contains("#Работа/Сегодня"));
    let checklist = page(&dir, "tasks", task)?;
    assert!(checklist.contains("id=\"task-2\""));
    let parsed = tasks::parse(task, &checklist, &[]);
    assert_eq!(parsed[0].priority, 1);
    assert_eq!(parsed[0].due.unwrap().to_string(), "2026-03-05");
    let fenced = page(&dir, "snippets", snippet)?;
    assert!(fenced.contains(&format!("# Декодер\n\n````python\n{code}````")));
    assert!(fenced.contains("[Отчёт](../notes/"));
    let attached = page(&dir, "files", file)?;
    assert!(attached.contains("!["));
    assert!(attached.contains("## Связи"));
    assert_eq!(
        fs::read_to_string(dir.join(format!("attachments/{file}-1 run.LOG")))?,
        bytes
    );
    assert_eq!(store.search("Оглавление", false, 10)?[0].body, body);
    Ok(())
}

#[test]
fn export_disambiguates_hostile_names_without_overwriting_files() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    let file = home.path().join("plain.log");
    fs::write(&file, b"data")?;
    let names = [
        "../../CON.log",
        "AUX.log",
        "C:\\Windows\\path:secret.log",
        "foo](/other).log",
        "dup.log",
        "DUP.log",
        "... .log",
    ];
    let entry = store.insert(&Draft {
        files: vec![Incoming::File(file); names.len()],
        ..note("# ../../../../../CON")
    })?;
    for (pos, name) in names.iter().enumerate() {
        store.db.execute(
            "UPDATE files SET name=? WHERE entry_id=? AND position=?",
            (name, entry, pos),
        )?;
    }
    let dup = store.insert(&note("# ../../../../../CON"))?;
    let long = store.insert(&note(&format!("# {}", "Среда".repeat(80))))?;
    let sentinel = out.path().join("index.md");
    fs::write(&sentinel, "Мои файлы")?;
    let links = store.links()?;
    let export = || run(home.path(), out.path(), &links, false, &Progress::default());
    let a = export()?;
    let b = export()?;
    assert_ne!(a, b);
    assert!(fs::read_to_string(sentinel)? == "Мои файлы");
    assert_eq!(fs::read_dir(out.path())?.count(), 3);
    for id in [entry, dup, long] {
        assert!(page(&a, "notes", id)?.starts_with('#'));
    }
    let pages = fs::read_dir(a.join("notes"))?.collect::<std::io::Result<Vec<_>>>()?;
    let files = fs::read_dir(a.join("attachments"))?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), names.len());
    for name in pages.iter().chain(&files) {
        valid_file_name(&name.file_name().to_string_lossy())?;
    }
    for file in files {
        assert_eq!(fs::read(file.path())?, b"data");
    }
    Ok(())
}

#[test]
fn archive_is_optional_trash_and_query_history_are_private() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    let archive = store.insert(&note("# Архивный материал"))?;
    let trash = store.insert(&note("# Удалённый материал"))?;
    store.change_shelf(&[archive], ShelfAction::Archive, 42)?;
    store.change_shelf(&[trash], ShelfAction::Trash, 42)?;
    store.remember_search("Личный запрос")?;
    let links = store.links()?;
    let only = run(home.path(), out.path(), &links, false, &Progress::default())?;
    assert!(!only.join("archive").exists());
    assert_eq!(fs::read_to_string(only.join("index.md"))?, "# Stash\n");
    let all = run(home.path(), out.path(), &links, true, &Progress::default())?;
    let index = fs::read_to_string(all.join("index.md"))?;
    assert!(index.contains("Архивный материал"));
    assert!(!index.contains("Удалённый материал") && !index.contains("Личный запрос"));
    assert_eq!(fs::read_dir(all.join("archive"))?.count(), 1);
    Ok(())
}

#[test]
fn cancelled_and_failed_exports_leave_no_partial_tree() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    store.insert(&Draft {
        files: vec![Incoming::Png(vec![1, 2, 3])],
        ..note("Тест")
    })?;
    let links = store.links()?;
    assert!(run(
        home.path(),
        &home.path().join("attachments"),
        &links,
        false,
        &Progress::default()
    )
    .is_err());
    let cancelled = Progress::default();
    cancelled.cancel();
    assert!(run(home.path(), out.path(), &links, false, &cancelled).is_err());
    let file = store.search("", false, 1)?.remove(0).files.remove(0);
    fs::write(file.path, [1])?;
    assert!(run(home.path(), out.path(), &links, false, &Progress::default()).is_err());
    assert_eq!(fs::read_dir(out.path())?.count(), 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn cannot_follow_a_symlink_in_place_of_an_attachment() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    store.insert(&Draft {
        files: vec![Incoming::Png(vec![7; 9])],
        ..Default::default()
    })?;
    let file = store.search("", false, 1)?.remove(0).files.remove(0);
    let secret = home.path().join("private");
    fs::write(&secret, b"123456789")?;
    fs::remove_file(&file.path)?;
    std::os::unix::fs::symlink(&secret, &file.path)?;
    assert!(run(
        home.path(),
        out.path(),
        &store.links()?,
        false,
        &Progress::default()
    )
    .is_err());
    assert_eq!(fs::read_dir(out.path())?.count(), 0);
    Ok(())
}

#[test]
fn article_export_preserves_inline_location_escaped_alt_text_and_code() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    let token = "0123456789abcdef0123456789abcdef";
    let marker = format!(r"![Схема \[1\]](stash-image:{token})");
    let body = format!("# Статья\n\n{marker}\n\nКонец.\n\n`{marker}`");
    let id = store
        .plan_article(
            std::sync::Arc::new(Draft {
                body: body.clone(),
                files: vec![Incoming::Png(vec![7])],
                ..Draft::default()
            }),
            Default::default(),
            vec![token.into()],
        )?
        .stage(&AtomicBool::new(false))?
        .commit(&mut store, None)?;
    let path = store.search("", false, 1)?[0].files[0].path.clone();
    store.rename_file(id, 0, &path, "test 1.png")?;
    for archive in [false, true] {
        if archive {
            store.change_shelf(&[id], ShelfAction::Archive, 1)?;
        }
        let dir = run(
            home.path(),
            out.path(),
            &store.links()?,
            archive,
            &Progress::default(),
        )?;
        let text = page(&dir, if archive { "archive" } else { "notes" }, id)?;
        assert!(
            text.contains(&format!(
                r"![Схема \[1\]](../attachments/{id}-1%20test%201.png)"
            )),
            "{text}"
        );
        assert_eq!(text.matches("stash-image:").count(), 1);
        assert!(text.contains(&format!("`{marker}`")));
        assert!(!text.contains("## Вложения"));
        assert_eq!(
            fs::read(dir.join(format!("attachments/{id}-1 test 1.png")))?,
            [7]
        );
    }
    Ok(())
}

#[test]
fn inline_attachment_export_resolves_both_file_and_image_links_once() -> Result<()> {
    let home = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    let log = home.path().join("session.log");
    fs::write(&log, b"content")?;
    let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let id = store.insert(&Draft {
        body: format!(
            "Начало\n\n[session.log](stash-file:{a})\n\nТекст\n\n![Фото](stash-file:{b})\n\nКонец"
        ),
        files: vec![Incoming::File(log), Incoming::Png(vec![0])],
        inline: vec![(0, a.into()), (1, b.into())],
        ..Default::default()
    })?;
    let entry = store.editor_entry(id)?;
    store.rename_file(id, 0, &entry.files[0].path, "new.log")?;
    store.rename_file(id, 1, &entry.files[1].path, "photo.png")?;
    let dir = run(
        home.path(),
        out.path(),
        &store.links()?,
        false,
        &Progress::default(),
    )?;
    let text = page(&dir, "notes", id)?;
    assert!(text.contains(&format!("Начало\n\n[session.log](../attachments/{id}-1%20new.log)\n\nТекст\n\n![Фото](../attachments/{id}-2%20photo.png)\n\nКонец")),"{text}");
    assert!(!text.contains("stash-file:"));
    assert!(!text.contains("## Вложения"));
    Ok(())
}
