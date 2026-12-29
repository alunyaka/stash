use super::*;
use crate::store::{tasks::TaskDraft, Draft, Incoming, ShelfAction};
use Target::*;

fn note(body: &str) -> Draft {
    Draft {
        body: body.to_owned(),
        ..Draft::default()
    }
}

#[test]
fn literal_code_escaped_text_and_link_labels() {
    let source = "Я [[ Место #проект ]] и [[Место|ещё]] #верно\n\n`[[код]]` \\[[не ссылка]] ![[вставка]]\n\n~~~md\n[[код]]\n~~~\n\n    [[код]]\n\n[[незакрытая";
    let links = spans(source);
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].1, "Место #проект");
    assert_eq!(&source[links[0].0.clone()], "[[ Место #проект ]]");
    assert_eq!(links[1].1, "Место");
    assert_eq!(crate::tags::inline(source), ["верно"]);
    assert!(!crate::tags::protected_at(
        source,
        source.find("Место").unwrap()
    ));
    assert!(crate::tags::protected_at(
        source,
        source.find("код").unwrap()
    ));
    assert_eq!(
        snippet_labels("a[[x]] = 42\n    # [[Пример]]\n")
            .map(|(_, label)| label)
            .collect::<Vec<_>>(),
        ["Пример"]
    );
}

#[test]
fn link_to_all_kinds_from_prose_and_task_in_one_note() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(temp.path())?;
    let dest = store.insert(&note("# **Отчёт** #проект\nОбычная заметка"))?;
    let path = temp.path().join("run.LOG");
    std::fs::write(&path, "[[Отчёт]]")?;
    let file = store.insert(&Draft {
        files: vec![Incoming::File(path)],
        ..Draft::default()
    })?;
    let code = store.insert(&Draft {
        tags: vec!["snippets/python".into()],
        snippet_title: "Сборка".into(),
        ..note("# [[Отчёт]]\na[[run.LOG]]")
    })?;
    let task = store.create_task(&TaskDraft {
        title: "Проверить".into(),
        ..Default::default()
    })?;
    let src = store.insert(&note("Журнал\n\n[[ОТЧЁТ]] [[Проверить]] [[Сборка]] [[run.log]] [[Отчёт]]\n\n- [ ] Здесь [[Отчёт]] #нет\n\n`[[Сборка]]`"))?;
    let marker = store
        .tasks()?
        .into_iter()
        .find(|t| t.entry_id == src)
        .unwrap()
        .marker;
    let links = store.links()?;
    assert_eq!(links.items().len(), 6);
    let list = |items: Vec<&Item>| items.into_iter().map(|t| t.target).collect::<Vec<_>>();
    assert_eq!(
        list(links.outgoing(Note(src))),
        [Note(dest), Task(task, 2), Snippet(code), File(file, 0)]
    );
    assert_eq!(
        list(links.backlinks(Note(dest))),
        [Note(src), Task(src, marker), Snippet(code)]
    );
    assert!(links.outgoing(File(file, 0)).is_empty());
    assert_eq!(list(links.backlinks(File(file, 0))), [Note(src)]);
    for item in links.items() {
        assert_eq!(links.resolve(&item.label).unwrap().target, item.target);
        let markup = format!("[[{}]]", item.label);
        assert_eq!(spans(&markup)[0].1, item.label);
    }
    Ok(())
}

#[test]
fn duplicates_rename_and_tombstones_do_not_steal_a_reference() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut db = Store::open(temp.path())?;
    let first = db.insert(&note("Одинаковые"))?;
    let second = db.insert(&note("Одинаковые"))?;
    let links = db.links()?;
    assert!(links.resolve("одинаковые").is_none());
    let a = links.get(Note(first)).unwrap();
    let b = links.get(Note(second)).unwrap();
    assert_ne!(a.label, b.label);
    let src = db.insert(&note(&format!("Источник\n[[{}]] [[{}]]", a.label, b.label)))?;
    assert_eq!(db.links()?.outgoing(Note(src)).len(), 2);
    db.update(first, &note("# Новое имя"))?;
    drop(db);
    let mut db = Store::open(temp.path())?;
    assert_eq!(db.links()?.resolve(&a.label).unwrap().title, "Новое имя");
    db.change_shelf(&[first], ShelfAction::Archive, 1)?;
    assert!(db.links()?.resolve(&a.label).is_none());
    db.change_shelf(&[first], ShelfAction::Unarchive, 2)?;
    assert_eq!(db.links()?.resolve(&a.label).unwrap().target, Note(first));
    db.change_shelf(&[src], ShelfAction::Trash, 3)?;
    assert!(db.links()?.backlinks(Note(first)).is_empty());
    db.change_shelf(&[src], ShelfAction::Restore, 4)?;
    assert_eq!(db.links()?.backlinks(Note(first)).len(), 1);
    db.delete(first)?;
    db.insert(&note(&a.label))?;
    assert!(db.links()?.resolve(&a.label).is_none());
    db.update(src, &note("Источник"))?;
    assert!(db.links()?.resolve(&a.label).is_some());
    Ok(())
}

#[test]
fn manual_edges_are_independent_of_inline_mentions_and_checked() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut db = Store::open(temp.path())?;
    let a = Note(db.insert(&note("А\n[[Б]]"))?);
    let b = Note(db.insert(&note("Б"))?);
    db.set_link(a, b, true)?;
    db.set_link(a, b, true)?;
    assert!(db.links()?.manual(a, b));
    assert_eq!(db.links()?.outgoing(a).len(), 1);
    assert_eq!(db.links()?.backlinks(b).len(), 1);
    db.set_link(a, b, false)?;
    assert!(!db.links()?.manual(a, b));
    assert_eq!(db.links()?.outgoing(a).len(), 1);
    db.set_link(b, a, true)?;
    db.update(a.entry(), &note("Новая"))?;
    assert!(db.links()?.outgoing(a).is_empty());
    assert!(db.links()?.manual(b, a));
    assert!(db.set_link(b, b, true).is_err());
    assert!(db.set_link(b, Task(a.entry(), 2), true).is_err());
    assert!(db.set_link(b, File(a.entry(), 0), true).is_err());
    assert!(db.set_link(b, Snippet(a.entry()), true).is_err());
    db.change_shelf(&[b.entry()], ShelfAction::Trash, 2)?;
    assert!(db.set_link(a, b, true).is_err());
    assert!(db.links()?.backlinks(a).is_empty());
    db.change_shelf(&[b.entry()], ShelfAction::Restore, 3)?;
    assert!(db.links()?.manual(b, a));
    db.delete(b.entry())?;
    assert!(db.links()?.backlinks(a).is_empty());
    Ok(())
}

#[test]
fn files_survive_reordering_and_rename_never_follow_replacement() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut db = Store::open(temp.path())?;
    let first = temp.path().join("a.log");
    let second = temp.path().join("b.log");
    std::fs::write(&first, "a")?;
    std::fs::write(&second, "b")?;
    let id = db.insert(&Draft {
        files: vec![Incoming::File(first), Incoming::File(second.clone())],
        ..note("Журнал")
    })?;
    let src = Note(db.insert(&note("Связи\n[[a.log]] [[b.log]]"))?);
    let file = |n| File(id, n);
    assert_eq!(db.links()?.outgoing(src).len(), 2);
    db.set_link(file(0), file(1), true)?;
    let paths = db.file_library("", false, None, 10)?;
    db.rename_file(id, 1, &paths[1].file.path, "renamed.log")?;
    assert_eq!(db.links()?.resolve("b.log").unwrap().title, "renamed.log");
    db.update(
        id,
        &Draft {
            files: paths
                .into_iter()
                .rev()
                .map(|i| Incoming::File(i.file.path))
                .collect(),
            ..note("Журнал")
        },
    )?;
    let links = db.links()?;
    assert_eq!(links.resolve("b.log").unwrap().target, file(0));
    assert!(links.manual(file(1), file(0)));
    db.update(
        id,
        &Draft {
            files: vec![Incoming::File(second)],
            ..note("Журнал")
        },
    )?;
    let links = db.links()?;
    assert!(links.outgoing(src).is_empty());
    assert!(links.resolve("b.log").is_none());
    assert!(links.backlinks(file(0)).is_empty());
    Ok(())
}

#[test]
fn task_identity_across_edit_and_movement() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut db = Store::open(temp.path())?;
    let id = db.insert(&note("# План\n\n- [ ] Первый\n- [ ] Второй"))?;
    let src = Note(db.insert(&note("Ссылки\n[[Первый]] [[Второй]]"))?);
    let a = db.links()?.resolve("Первый").unwrap().target;
    let b = db.links()?.resolve("Второй").unwrap().target;
    db.set_link(a, b, true)?;
    db.update(id, &note("Длинный заголовок\n\n- [ ] Второй\n- [ ] Первый"))?;
    let current = db.tasks()?;
    let b = Task(id, current[0].marker);
    let a = Task(id, current[1].marker);
    let links = db.links()?;
    assert_eq!(links.resolve("Первый").unwrap().target, a);
    assert!(links.manual(a, b));
    let task = &current[0];
    db.edit_task(
        task,
        &TaskDraft {
            title: "Новый текст".into(),
            ..TaskDraft::from(task)
        },
    )?;
    db.set_task_done(&db.tasks()?[1], true)?;
    let links = db.links()?;
    let a = links.resolve("Первый").unwrap().target;
    assert_eq!(links.resolve("Второй").unwrap().title, "Новый текст");
    assert!(links.manual(a, b));
    assert_eq!(links.outgoing(src).len(), 2);
    db.update(id, &note("Длинный заголовок\n\n- [x] Первый"))?;
    assert!(db.links()?.resolve("Второй").is_none());
    assert_eq!(db.links()?.outgoing(src).len(), 1);
    Ok(())
}

#[test]
fn link_only_captures_keep_a_distinct_title() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let target = Note(db.insert(&note("Цель"))?);
    let note_id = db.insert(&note("[[Цель]]"))?;
    let task_id = db.insert(&note("- [ ] [[Цель]]"))?;
    let links = db.links()?;
    assert_eq!(links.resolve("Цель").unwrap().target, target);
    assert_eq!(links.backlinks(target).len(), 2);
    assert_eq!(links.outgoing(Note(note_id))[0].target, target);
    assert_eq!(links.outgoing(Task(task_id, 2))[0].target, target);
    Ok(())
}

#[test]
fn identical_task_links_stay_on_the_right_sibling() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&note("- [ ] то же\n- [ ] то же"))?;
    let parent = Note(db.insert(&note("Ссылки"))?);
    let first = Task(id, 2);
    db.set_link(parent, first, true)?;
    db.set_task_done(&db.tasks()?[0], true)?;
    assert!(db.links()?.manual(parent, first));
    let task = &db.tasks()?[0];
    db.edit_task(
        task,
        &TaskDraft {
            title: "Правка".into(),
            ..TaskDraft::from(task)
        },
    )?;
    assert_eq!(db.links()?.outgoing(parent)[0].title, "Правка");
    Ok(())
}

#[test]
fn old_library_and_forward_references_without_rewriting_markdown() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let body = "Заголовок\n\n[[Новая|отчёт]]";
    let src = Note(db.insert(&note(body))?);
    db.db
        .execute_batch("DROP TABLE wiki_names; DROP TABLE wiki_edges; DROP TABLE wiki_nodes;")?;
    drop(db);
    let mut db = Store::open(dir.path())?;
    assert!(db.links()?.outgoing(src).is_empty());
    let dest = db.insert(&note("Новая"))?;
    assert_eq!(db.links()?.outgoing(src)[0].target, Note(dest));
    db.update(
        dest,
        &Draft {
            snippet_title: "Код".into(),
            tags: vec!["snippets/python".into()],
            ..note("print(1)")
        },
    )?;
    assert_eq!(db.links()?.outgoing(src)[0].target, Snippet(dest));
    db.insert(&note("Новая"))?;
    assert_eq!(db.links()?.resolve("Новая").unwrap().target, Snippet(dest));
    assert_eq!(db.search("заголовок", false, 10)?[0].body, body);
    assert!(!db.db.prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}

#[test]
fn completions_are_single_parseable_tokens() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    for title in [
        "сложное [имя] | часть",
        "файл & \"кавычки\"",
        "Мой [[проект]] / ссылки",
        "тест #проект",
        "Пример *a* = foo(1) & `text`",
        "https://example.test/a?b&c",
        "путь C:\\Users\\",
        "красный <html>",
        "Одинаково",
        "Одинаково",
        "Одинаково · Сниппет 9",
    ] {
        db.insert(&Draft {
            snippet_title: title.into(),
            tags: vec!["snippets".into()],
            ..note("print(1)")
        })?;
    }
    let links = db.links()?;
    for item in links.items() {
        let markup = format!("[[{}]]", item.label);
        assert_eq!(
            spans(&markup),
            [(0..markup.len(), item.label.as_str())],
            "{markup}"
        );
        assert_eq!(links.resolve(&item.label).unwrap().target, item.target);
        assert!(crate::tags::inline(&markup).is_empty());
    }
    Ok(())
}

#[test]
fn failed_note_edit_rolls_back_relocated_nodes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&note("Список\n\n- [ ] Дело"))?;
    let src = Note(db.insert(&note("Текст\n[[Дело]]"))?);
    let task = db.links()?.resolve("Дело").unwrap().target;
    db.set_link(task, src, true)?;
    db.db.execute_batch("CREATE TRIGGER stop_edit BEFORE UPDATE ON entries BEGIN SELECT RAISE(ABORT,'stop edit'); END;")?;
    assert!(db.update(id, &note("Список")).is_err());
    let links = db.links()?;
    assert!(links.manual(task, src));
    assert_eq!(links.outgoing(src)[0].target, task);
    Ok(())
}

#[test]
fn active_missing_and_excerpts_follow_creation_archive_and_restore() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let src = db.insert(&note("Обсуждение\nПроверить [[Доклад]]. Следующий шаг."))?;
    let links = db.links()?;
    assert!(links.unresolved(Note(src)));
    assert!(links.can_create("Доклад"));
    let dest = db.insert(&note("# Доклад\nГотово"))?;
    let links = db.links()?;
    assert!(!links.unresolved(Note(src)));
    assert_eq!(
        links.excerpt(Note(src), Note(dest)),
        Some("Проверить [[Доклад]].")
    );
    assert!(links.preview(Note(dest)).unwrap().contains("Готово"));
    db.change_shelf(&[dest], ShelfAction::Archive, 42)?;
    let links = db.links()?;
    assert!(links.unresolved(Note(src)));
    assert!(!links.can_create("Доклад"));
    Ok(())
}

#[test]
fn anchors_bind_targets_and_respect_literal_names() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    let id = store.insert(&note("# Отчёт\n\n## Итоги"))?;
    let literal = store.insert(&note("# Место#1"))?;
    let path = dir.path().join("test.log");
    std::fs::write(&path, "1\n2\n3")?;
    let file = store.insert(&Draft {
        files: vec![Incoming::File(path)],
        ..Default::default()
    })?;
    let from = store.insert(&note(
        "Ссылки\n[[Отчёт#Итоги|сюда]] [[test.log:3]] [[Место#1]]",
    ))?;
    let links = store.links()?;
    assert_eq!(links.outgoing(Note(from)).len(), 3);
    assert_eq!(links.destination("test.log:3").unwrap().1, Anchor::Line(3));
    assert_eq!(links.resolve("test.log:3").unwrap().target, File(file, 0));
    assert!(links.resolve("test.log:0").is_none());
    assert_eq!(links.destination("Место#1").unwrap().1, Anchor::Top);
    assert_eq!(links.resolve("Место#1").unwrap().target, Note(literal));
    store.update(id, &note("# Обзор\n\n## Итоги"))?;
    let links = store.links()?;
    let (item, anchor) = links.destination("Отчёт#Итоги").unwrap();
    assert_eq!(item.target, Note(id));
    assert_eq!(anchor, Anchor::Heading("Итоги".into()));
    Ok(())
}

#[test]
fn snippet_source_tracks_file_identity_without_changing_the_code() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let path = dir.path().join("trace.log");
    std::fs::write(&path, "1\n2\n3\n")?;
    let source = db.insert(&Draft {
        files: vec![Incoming::File(path)],
        ..Default::default()
    })?;
    let mut code = note("2\n3");
    code.tags.push("snippets/text".into());
    let file = File(source, 0);
    assert!(db
        .insert_linked_snippet(&code, File(source, 1), Some(2))
        .is_err());
    let id = db.insert_linked_snippet(&code, file, Some(2))?;
    let snippet = Snippet(id);
    drop(db);
    let db = Store::open(dir.path())?;
    let links = db.links()?;
    assert_eq!(links.source_line(snippet, file), Some(2));
    assert_eq!(links.backlinks(file)[0].target, snippet);
    let snippets = db.search_filtered("", crate::store::Filter::Snippets, 10, true)?;
    assert_eq!(snippets.len(), 1);
    assert_eq!(snippets[0].body, "2\n3");
    db.set_link(snippet, file, false)?;
    db.set_link(snippet, file, true)?;
    assert_eq!(db.links()?.source_line(snippet, file), None);
    Ok(())
}
