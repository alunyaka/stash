use super::*;
use crate::store::Draft;

#[test]
fn ocr_completion_does_not_change_the_note_being_previewed() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let mut finder = Finder {
        visible: true,
        query: "отчёт".into(),
        ..Default::default()
    };
    finder.update_results(&db, &[]);
    finder.image_indexed();
    assert!(finder.dirty);
    for body in ["отчёт 1", "отчёт 2"] {
        db.insert(&Draft {
            body: body.into(),
            ..Default::default()
        })
        .unwrap();
    }
    finder.update_results(&db, &[]);
    finder.step(1);
    finder.preview = true;
    finder.image_indexed();
    assert!(!finder.dirty && finder.preview);
    assert_eq!(finder.results[finder.selected].body, "отчёт 1");
}

#[test]
fn only_shift_enter_requests_paste() {
    assert_eq!(enter_action(Modifiers::NONE), Some(Action::Open));
    assert_eq!(enter_action(Modifiers::CTRL), Some(Action::Copy));
    assert_eq!(enter_action(Modifiers::SHIFT), Some(Action::Paste));
    assert_eq!(enter_action(Modifiers::ALT | Modifiers::SHIFT), None);
    assert_eq!(enter_action(Modifiers::CTRL | Modifiers::SHIFT), None);
}

#[test]
fn empty_finder_is_private_and_tag_completion_preserves_the_query() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let id = db
        .insert(&Draft {
            body: "Протокол совещания #Отдел/ИТ".into(),
            ..Draft::default()
        })
        .unwrap();
    let tags = db.catalog().unwrap().tags;
    let ctx = Context::default();
    let mut finder = Finder {
        visible: true,
        ..Default::default()
    };
    finder.update_results(&db, &tags);
    assert_eq!(finder.len(), 0);
    assert_eq!(finder.height(), BAR);
    finder.query = "совещ #от".into();
    finder.update_results(&db, &tags);
    assert_eq!(finder.tags, tags);
    assert_eq!(finder.tags[0].0, "Отдел");
    finder.step(1);
    finder.complete(&ctx);
    assert_eq!(finder.query, "совещ");
    assert_eq!(finder.filters, ["Отдел/ИТ"]);
    assert_eq!(finder.search_text(), "#Отдел/ИТ совещ");
    finder.update_results(&db, &tags);
    assert_eq!(finder.results[0].id, id);
    finder.dismiss(&ctx);
    assert!(!finder.visible() && finder.query.is_empty() && finder.len() == 0);
}

#[test]
fn finder_can_mix_source_conditions_with_tag_completion() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let note = Draft {
        body: "Протокол #Отдел".into(),
        ..Draft::default()
    };
    let id = db
        .insert_captured(
            &note,
            &crate::store::CaptureSource {
                app: "Google Chrome".into(),
                title: "Заголовок #От".into(),
                url: "https://docs.example.org/a".into(),
            },
        )
        .unwrap();
    db.insert(&note).unwrap();
    let tags = db.catalog().unwrap().tags;
    let mut finder = Finder {
        query: r#"source:"Заголовок #От"#.into(),
        ..Default::default()
    };
    finder.update_results(&db, &tags);
    assert!(finder.tags.is_empty());
    finder.query = r#"site:example.org app:"Google Chrome" про #от"#.into();
    finder.update_results(&db, &tags);
    assert_eq!(finder.tags, [("Отдел".to_owned(), 1)]);
    finder.complete(&Context::default());
    finder.update_results(&db, &tags);
    assert_eq!(finder.results.len(), 1);
    assert_eq!(finder.results[0].id, id);
}

#[test]
fn template_finder_prompts_only_on_opt_in_and_never_mutates_the_snippet() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let code = " ".repeat(1600) + "\n{{host}}::{{host}}:{{port}}\n";
    let id = db
        .insert(&Draft {
            body: code.clone(),
            snippet_title: "Сервер".into(),
            tags: vec!["snippets/text".into()],
            ..Default::default()
        })
        .unwrap();
    let ctx = Context::default();
    setup(&ctx);
    let mut thumbs = Thumbnails::default();
    let mut finder = Finder::default();
    let mut draw = |finder: &mut Finder, events| {
        if !finder.visible {
            finder.visible = true;
            finder.query = "Сервер".into();
            finder.update_results(&db, &[]);
        }
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, EXPANDED))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            finder.draw(ctx, &db, &[], &mut thumbs, false);
        })
        .platform_output
        .commands
        .into_iter()
        .find_map(|cmd| {
            if let OutputCommand::CopyText(text) = cmd {
                Some(text)
            } else {
                None
            }
        })
    };
    let key = |key, modifiers| {
        [true, false]
            .into_iter()
            .map(|pressed| Event::Key {
                key,
                modifiers,
                pressed,
                physical_key: Some(key),
                repeat: false,
            })
            .collect()
    };
    assert_eq!(
        draw(&mut finder, key(Key::Enter, Modifiers::CTRL)),
        Some(code.clone())
    );
    db.set_template(id, true).unwrap();
    assert!(draw(&mut finder, key(Key::Enter, Modifiers::SHIFT)).is_none());
    assert_eq!(
        finder.form.as_ref().unwrap().destination,
        Destination::Paste
    );
    assert!(draw(&mut finder, key(Key::Escape, Modifiers::NONE)).is_none());
    assert!(finder.visible && finder.form.is_none() && finder.query == "Сервер");
    assert!(draw(&mut finder, key(Key::Enter, Modifiers::CTRL)).is_none());
    draw(&mut finder, vec![Event::Text("old-value".into())]);
    finder.invalidate();
    assert!(draw(&mut finder, key(Key::Enter, Modifiers::NONE)).is_none());
    assert!(finder.visible && finder.form.is_none());
    draw(&mut finder, vec![]);
    assert!(draw(&mut finder, key(Key::Enter, Modifiers::CTRL)).is_none());
    assert!(draw(&mut finder, key(Key::Enter, Modifiers::NONE)).is_none());
    assert!(finder.form.is_some());
    draw(&mut finder, vec![Event::Text("host1".into())]);
    draw(&mut finder, key(Key::Tab, Modifiers::NONE));
    draw(&mut finder, vec![Event::Text("8080".into())]);
    assert_eq!(
        draw(&mut finder, key(Key::Enter, Modifiers::NONE)),
        Some(
            code.replace("{{host}}", "host1")
                .replace("{{port}}", "8080")
        )
    );
    assert!(!finder.visible);
    assert_eq!(db.search("", false, 1).unwrap()[0].body, code);
}

#[test]
fn named_snippets_show_their_name_but_copy_only_the_original_code() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let title = "Пример приветствия";
    let code = "  rule Hello {\n    condition: true\n}\n";
    db.insert(&Draft {
        snippet_title: title.into(),
        tags: vec!["snippets/yara".into()],
        body: code.into(),
        ..Draft::default()
    })
    .unwrap();
    let mut finder = Finder {
        visible: true,
        query: "привет".into(),
        ..Default::default()
    };
    finder.update_results(&db, &[]);
    let result = &mut finder.results[0];
    assert_eq!(
        markdown::entry_summary(result),
        (title.into(), "rule Hello { condition: true }".into())
    );
    let saved = std::mem::take(&mut result.snippet_title);
    assert_eq!(
        markdown::entry_summary(result),
        ("rule Hello {".into(), "condition: true }".into())
    );
    result.snippet_title = saved;
    let ctx = Context::default();
    setup(&ctx);
    let mut thumbs = Thumbnails::default();
    let mut draw = |finder: &mut Finder, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, EXPANDED))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            finder.draw(ctx, &db, &[], &mut thumbs, false);
        })
    };
    for preview in [false, true] {
        finder.preview = preview;
        let output = draw(&mut finder, vec![]);
        assert!(output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(label) if label.galley.text() == title)));
    }
    let copied = draw(
        &mut finder,
        vec![Event::Key {
            key: Key::Enter,
            modifiers: Modifiers::CTRL,
            physical_key: None,
            pressed: true,
            repeat: false,
        }],
    );
    assert!(copied
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if text == code)));
}

#[test]
fn keyboard_picks_result_by_id_and_copy_leaves_library_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let body = |n| format!("Задача {n}\n{}\nКонец {n}", "текст ".repeat(240));
    for n in 1..=8 {
        db.insert(&Draft {
            body: body(n),
            ..Draft::default()
        })
        .unwrap();
    }
    let ctx = Context::default();
    setup(&ctx);
    let mut finder = Finder {
        visible: true,
        dirty: true,
        query: "зад".into(),
        ..Default::default()
    };
    let mut thumbs = Thumbnails::default();
    let mut key = |finder: &mut Finder, key, modifiers, blocked| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, EXPANDED))),
            events: [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key,
                    pressed,
                    modifiers,
                    repeat: false,
                    physical_key: Some(key),
                })
                .collect(),
            modifiers,
            ..Default::default()
        };
        let mut chosen = None;
        let output = ctx.run(input, |ctx| {
            chosen = finder.draw(ctx, &db, &[], &mut thumbs, blocked);
        });
        (chosen, output)
    };
    key(&mut finder, Key::ArrowUp, Modifiers::NONE, false);
    assert_eq!(finder.selected, 7);
    assert_eq!(finder.height(), EXPANDED);
    assert!(finder.results.iter().all(|row| !row.has_full_body()));
    let (result, _) = key(&mut finder, Key::Tab, Modifiers::NONE, false);
    assert!(finder.preview && result.is_none() && finder.visible());
    assert_eq!(finder.query, "зад");
    assert_eq!(finder.results[7].body, body(1));
    key(&mut finder, Key::ArrowDown, Modifiers::NONE, false);
    assert!(finder.preview && finder.selected == 0);
    assert_eq!(finder.results[0].body, body(8));
    assert!(finder.results[1..].iter().all(|row| !row.has_full_body()));
    key(&mut finder, Key::Tab, Modifiers::NONE, false);
    assert!(!finder.preview && finder.visible());
    assert!(finder.results.iter().all(|row| !row.has_full_body()));
    key(&mut finder, Key::ArrowUp, Modifiers::NONE, false);
    key(&mut finder, Key::Tab, Modifiers::NONE, false);
    key(&mut finder, Key::Escape, Modifiers::NONE, false);
    assert!(!finder.preview && finder.visible() && finder.selected == 7);
    let (ignored, _) = key(
        &mut finder,
        Key::Enter,
        Modifiers::CTRL | Modifiers::SHIFT,
        false,
    );
    assert!(ignored.is_none() && finder.visible());
    let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, false);
    assert!(result.is_none() && finder.visible() && finder.preview);
    assert_eq!(finder.result(finder.selected).unwrap().body, body(1));
    let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, false);
    assert_eq!(result, Some(FinderChoice::Entry("зад".to_owned(), 1)));
    assert!(!finder.visible());
    finder.visible = true;
    finder.query = "ext:log задача".to_owned();
    let (result, _) = key(
        &mut finder,
        Key::F,
        Modifiers::CTRL | Modifiers::SHIFT,
        false,
    );
    assert_eq!(result, Some(FinderChoice::Search("ext:log задача".into())));
    assert!(!finder.visible());
    finder.visible = true;
    finder.query = "задача".to_owned();
    finder.invalidate();
    let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, true);
    assert!(result.is_none() && finder.preview && finder.error.is_none());
    let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, true);
    assert!(result.is_none() && finder.visible() && finder.error.is_some());
    key(&mut finder, Key::Escape, Modifiers::NONE, true);
    assert!(finder.visible() && !finder.preview && finder.error.is_none());
    let (result, copied) = key(&mut finder, Key::Enter, Modifiers::CTRL, true);
    assert!(!finder.visible() && result.is_none());
    assert!(copied
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if *text == body(8))));
    // Direct copy without opening a preview must also read the entire note.
    finder.visible = true;
    finder.query = "задача".into();
    finder.invalidate();
    let (_, copied) = key(&mut finder, Key::Enter, Modifiers::CTRL, false);
    assert!(copied
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if *text == body(8))));
    // A stale search hit must never copy the abbreviated row as a fallback.
    finder.visible = true;
    finder.query = "задача".into();
    finder.update_results(&db, &[]);
    finder.results[0].id = i64::MAX;
    let (_, failed) = key(&mut finder, Key::Enter, Modifiers::CTRL, false);
    assert!(finder.visible() && finder.error.is_some());
    assert!(!failed
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd, OutputCommand::CopyText(_))));
}

#[test]
fn clear_works_after_going_back_to_a_tag_filter() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    db.insert(&Draft {
        body: "Позвонить".into(),
        tags: vec!["tasks".into()],
        ..Default::default()
    })?;
    let tags = db.catalog()?.with_snippets().tags;
    let ctx = Context::default();
    setup(&ctx);
    let mut finder = Finder {
        visible: true,
        ..Default::default()
    };
    let mut thumbs = Thumbnails::default();
    let mut frame = |f: &mut Finder, events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, f.height()))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            f.draw(ctx, &db, &tags, &mut thumbs, false);
        });
    };
    frame(&mut finder, vec![]);
    frame(&mut finder, vec![Event::Paste("#tasks".into())]);
    assert_eq!(finder.filters, ["tasks"]);
    for key in [Key::Enter, Key::Escape] {
        frame(
            &mut finder,
            vec![Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
                physical_key: None,
            }],
        );
        frame(&mut finder, vec![]);
    }
    assert!(!finder.preview && finder.len() == 1);
    let pos = pos2(WIDTH - 32., 37.);
    frame(&mut finder, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            &mut finder,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert!(finder.empty());
    assert!(finder.len() == 0 && finder.height() == BAR);
    Ok(())
}

#[test]
fn tag_chips_combine_with_text_and_do_not_split_quoted_sources() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&Draft {
        body: "Проверить отчёт".into(),
        tags: vec!["tasks".into(), "Отдел/ИТ".into()],
        ..Default::default()
    })?;
    db.insert(&Draft {
        body: "Проверить адрес".into(),
        tags: vec!["Личное".into()],
        ..Default::default()
    })?;
    let catalog = db.catalog()?.with_snippets().tags;
    let ctx = Context::default();
    let mut f = Finder {
        query: "#Отдел".into(),
        ..Default::default()
    };
    f.take_tags(&ctx, &catalog);
    assert!(f.filters.is_empty(), "keep an editable parent path");
    f.query.push_str("/ит #ОТДЕЛ/ИТ отч #");
    f.take_tags(&ctx, &catalog);
    f.update_results(&db, &catalog);
    assert_eq!(f.filters, ["Отдел/ИТ"]);
    assert!(!f
        .tags
        .iter()
        .any(|(name, _)| name == "Личное" || name == "Отдел/ИТ"));
    assert_eq!(f.tags[0], ("tasks".into(), 1));
    f.complete(&ctx);
    f.update_results(&db, &catalog);
    assert_eq!(f.result(0).unwrap().id, id);
    assert_eq!(f.search_text(), "#Отдел/ИТ #tasks отч");
    assert_eq!(
        f.apply(&ctx, &db, Action::Advanced, false),
        Some(FinderChoice::Search(f.search_text()))
    );
    f.query = r#"source:"Моё окно #Личное" #от"#.to_owned();
    f.take_tags(&ctx, &catalog);
    f.cancel_prefix(&ctx);
    assert_eq!(f.query, r#"source:"Моё окно #Личное""#);
    assert_eq!(f.filters, ["Отдел/ИТ", "tasks"]);
    Ok(())
}

#[test]
fn file_hit_delivers_only_the_selected_attachment_and_opens_its_exact_slot() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let mut files = Vec::new();
    for name in ["unrelated.log", "import.log"] {
        let path = dir.path().join(name);
        std::fs::write(&path, "demo")?;
        files.push(crate::store::Incoming::File(path));
    }
    let body = format!("{}Проверить импорт логов", " ".repeat(2048));
    let id = db.insert(&Draft {
        body: body.clone(),
        files,
        ..Default::default()
    })?;
    let ctx = Context::default();
    let mut f = Finder {
        query: "лог".to_owned(),
        ..Default::default()
    };
    f.update_results(&db, &[]);
    assert_eq!(f.len(), 3);
    assert!(f.file_index(0).is_none());
    assert!(f.load_selection(&db));
    assert_eq!(f.content().unwrap().0, body);
    f.query = "import.log".to_owned();
    f.update_results(&db, &[]);
    assert_eq!(f.file_index(0), Some(1));
    assert_eq!(f.len(), 2);
    let (text, files) = f.content().unwrap();
    assert!(text.is_empty() && files.len() == 1 && files[0].name == "import.log");
    assert!(f.apply(&ctx, &db, Action::Open, false).is_none() && f.preview);
    assert!(
        !f.result(0).unwrap().has_full_body(),
        "don't read the parent to preview a file"
    );
    assert_eq!(
        f.apply(&ctx, &db, Action::Open, false),
        Some(FinderChoice::File(id, 1))
    );
    Ok(())
}

#[test]
fn finder_routes_a_file_label_to_its_exact_slot_without_sibling_or_parent_hits(
) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let id = db.insert(&Draft {
        body: "Встреча #команда".into(),
        files: vec![crate::store::Incoming::Png(vec![2]); 3],
        ..Default::default()
    })?;
    let file = db.file_library("", false, None, 3)?.remove(2);
    db.set_file_tags(&file, "#Логи/Пример")?;
    let tags = db.catalog()?.tags;
    let mut finder = Finder {
        visible: true,
        query: "встреч #ло".into(),
        ..Default::default()
    };
    finder.update_results(&db, &tags);
    assert_eq!(finder.tags[0].0, "Логи");
    let ctx = Context::default();
    finder.complete(&ctx);
    finder.update_results(&db, &tags);
    assert_eq!(finder.len(), 1);
    assert_eq!(finder.file_index(0), Some(2));
    assert!(finder.apply(&ctx, &db, Action::Open, false).is_none());
    assert_eq!(
        finder.apply(&ctx, &db, Action::Open, false),
        Some(FinderChoice::File(id, 2))
    );
    Ok(())
}
