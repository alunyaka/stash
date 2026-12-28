use super::*;

#[test]
fn find_in_preview_traverses_the_whole_file_and_leaves_library_search_alone() {
    let mut s = Session::new();
    let file = s.dir.path().join("verbose.log");
    let filler = "INFO продолжение\r\n".repeat(20000);
    let source = format!("ERROR Ошибка первая\r\n{filler}ERROR ОШИБКА последняя\r\n");
    assert!(source.len() > 512 * 1024);
    std::fs::write(&file, &source).unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(file)]);
    s.key(CTRL, Key::F);
    s.event(Event::Text("verbose".into()));
    open_highlighted_file(&mut s, id, 0, "Ошибка первая");
    s.key(CTRL, Key::F);
    let focused = |s: &Session| s.ctx.memory(|m| m.has_focus(egui::Id::new("file-find")));
    assert!(focused(&s));
    s.event(Event::Text("ошибка".into()));
    wait_for_file_text(&mut s, "1 / 2");
    assert_eq!(s.app.file_browser.query, "verbose");
    for (mods, key, expected, count) in [
        (Modifiers::NONE, Key::Enter, "ОШИБКА последняя", "2 / 2"),
        (Modifiers::NONE, Key::F3, "Ошибка первая", "1 / 2"),
        (Modifiers::SHIFT, Key::Enter, "ОШИБКА последняя", "2 / 2"),
        (Modifiers::SHIFT, Key::F3, "Ошибка первая", "1 / 2"),
    ] {
        s.key(mods, key);
        wait_for_file_text(&mut s, expected);
        wait_for_file_text(&mut s, count);
        assert!(focused(&s));
    }
    s.key(CTRL, Key::F);
    s.event(Event::Text("которойнет".into()));
    wait_for_file_text(&mut s, "Не найдено");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!focused(&s));
    assert!(s.app.file_browser.preview.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.file_browser.preview.is_none());
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.file_browser.query, "verbose");
    assert_eq!(
        std::fs::read_to_string(&s.app.file_browser.items[0].file.path).unwrap(),
        source
    );
}

#[test]
fn common_tag_follows_notes_tasks_snippets_and_files() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1150., 780.);
    let file = s.dir.path().join("report.txt");
    std::fs::write(&file, "sample").unwrap();
    for (body, tags, attach) in [
        ("Встреча\n- [ ] Вложенная задача", vec!["проект/план"], true),
        ("- [ ] Без срока", vec!["проект"], false),
        ("- [ ] Посторонняя", vec!["личное"], false),
        ("print(5)", vec!["snippets/python", "проект"], false),
        ("print(6)", vec!["snippets/python", "личное"], false),
        ("", vec!["личное"], true),
    ] {
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                body: body.into(),
                tags: tags.into_iter().map(String::from).collect(),
                files: if attach {
                    vec![Incoming::File(file.clone())]
                } else {
                    vec![]
                },
                ..Default::default()
            })
            .unwrap();
    }
    s.app.changed();
    finish_sidebar_animation(&mut s);
    assert_eq!(s.app.catalog.notes, 1);
    assert_eq!(s.app.catalog.snippets, 2);
    assert_eq!(s.app.catalog.files, 2);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.tasks.open_count(), 3);
    click_label(&mut s, "проект");
    click_label(&mut s, "Беклог");
    assert_eq!(s.app.tasks.tag, "проект");
    assert!(s.app.page == Page::Tasks);
    assert!(painted_text(&mut s, "Без срока").is_some());
    assert!(painted_text(&mut s, "Вложенная задача").is_some());
    assert!(painted_text(&mut s, "Посторонняя").is_none());
    click_label(&mut s, "Сниппеты");
    assert_eq!(s.app.filter, Filter::Snippets);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, "print(5)");
    click_label(&mut s, "Файлы");
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.file_browser.query, "#проект");
    assert_eq!(s.app.file_browser.items.len(), 1);
    let pos = tag_pos(&s, "личное");
    click_with(&mut s, pos, egui::PointerButton::Primary, CTRL);
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.file_browser.query, "#личное");
    assert_eq!(s.app.file_browser.items.len(), 1);
    assert_eq!(s.app.file_browser.items[0].title, "");
    click_label(&mut s, "Заметки");
    assert_eq!(s.app.filter, Filter::Notes);
    assert_eq!(s.app.query, "#личное");
    assert!(s.app.rows.is_empty());
    let pos = tag_pos(&s, "личное");
    click_with(&mut s, pos, egui::PointerButton::Primary, CTRL);
    assert_eq!(s.app.rows.len(), 1);
}

#[test]
fn quick_note_settings_apply_or_cancel() {
    let mut s = Session::new();
    assert_eq!(s.app.quick_minutes, 30);
    for (label, action, expected) in [
        ("1 час", "Отмена", 30),
        ("1 час", "Применить", 60),
        ("Не запоминать", "Применить", 0),
    ] {
        s.app.open_settings();
        finish_sidebar_animation(&mut s);
        click_label(
            &mut s,
            &format!("{}  Быстрая запись", egui_phosphor::regular::NOTE_PENCIL),
        );
        finish_sidebar_animation(&mut s);
        click_label(&mut s, label);
        click_label(&mut s, action);
        assert_eq!(s.app.quick_minutes, expected);
        assert_eq!(s.app.location.quick_minutes(), expected);
    }
}

#[test]
fn main_editor_routes_plain_attachments_and_tasks_to_their_sections() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.app.draft.files.push(Incoming::Png(vec![1, 2, 3]));
    s.key(CTRL, Key::Enter);
    s.finish_import();
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.catalog.notes, 0);
    assert_eq!(s.app.catalog.files, 1);
    s.key(CTRL, Key::N);
    s.app.draft.body = "- [ ] Купить хлеб".into();
    s.key(CTRL, Key::Enter);
    assert!(s.app.page == Page::Tasks);
    assert_eq!(s.app.tasks.open_count(), 1);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.page == Page::List);
    assert!(s.app.rows.is_empty());
    assert_eq!(s.app.filter, Filter::Notes);
}
