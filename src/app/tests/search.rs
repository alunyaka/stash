use super::*;

fn wait_for_search(s: &mut Session, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while painted_text(s, text).is_none() {
        assert!(Instant::now() < deadline, "Missing search result: {text}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn global_search_keyboard_opens_one_match_and_returns_to_the_query() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1150., 780.);
    let mut ids = Vec::new();
    for body in ["Ранняя запись", "Поздняя запись"] {
        ids.push(
            s.app
                .db
                .lock()
                .unwrap()
                .insert(&Draft {
                    body: body.into(),
                    ..Default::default()
                })
                .unwrap(),
        );
    }
    s.app.changed();
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    assert!(s.app.page == Page::Search);
    s.event(Event::Text("type:note запись".into()));
    assert_eq!(s.app.library_search.query, "type:note запись");
    wait_for_search(&mut s, "Ранняя запись");
    s.key(Modifiers::NONE, Key::ArrowDown);
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].id, ids[0]);
    s.key(Modifiers::ALT, Key::ArrowLeft);
    assert!(s.app.page == Page::Search);
    assert_eq!(s.app.library_search.query, "type:note запись");
}

#[test]
fn global_search_jumps_to_the_matching_file_line_past_the_preview() {
    let mut s = Session::new();
    resize_main_window(&mut s, 970., 660.);
    let file = s.dir.path().join("service.log");
    let filler = "INFO продолжение\r\n".repeat(22000);
    std::fs::write(&file, format!("{filler}WARN неисправность\n")).unwrap();
    open_file_library(&mut s, vec![Incoming::File(file)]);
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    s.event(Event::Text("ext:log неисправность".into()));
    wait_for_search(&mut s, "Строка 22001");
    s.key(Modifiers::NONE, Key::Enter);
    wait_for_file_text(&mut s, "WARN неисправность");
}

#[test]
fn save_a_pinned_collection_and_rerun_it_from_the_sidebar() {
    let mut s = Session::new();
    resize_main_window(&mut s, 970., 660.);
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    s.event(Event::Text("type:note важное".into()));
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .saved_searches()
        .unwrap()
        .recent
        .is_empty());
    click_label(&mut s, "Сохранить");
    s.frame(RawInput::default());
    assert!(s
        .ctx
        .memory(|m| m.has_focus(egui::Id::new("collection-name"))));
    s.event(Event::Text("Моя работа".into()));
    s.key(Modifiers::NONE, Key::Enter);
    let data = s.app.db.lock().unwrap().saved_searches().unwrap();
    assert_eq!(data.collections[0].name, "Моя работа");
    assert!(data.collections[0].pinned);
    assert_eq!(data.collections[0].query, "type:note важное");
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "Событие очень важное".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.app.open_notes();
    s.frame(RawInput::default());
    click_label(&mut s, "Моя работа");
    assert!(s.app.page == Page::Search);
    wait_for_search(&mut s, "Событие очень важное");
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.page == Page::Detail);
    let data = s.app.db.lock().unwrap().saved_searches().unwrap();
    assert_eq!(data.recent, ["type:note важное"]);
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    click_label(&mut s, "Подборки");
    click_label(&mut s, "Очистить историю");
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .saved_searches()
        .unwrap()
        .recent
        .is_empty());
}

#[test]
fn enter_before_debounce_opens_the_first_match_of_the_current_query() {
    let mut s = Session::new();
    insert_note(&mut s, "Строка для мгновенного перехода", vec![]);
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    s.event(Event::Paste("type:note перехода".into()));
    s.key(Modifiers::NONE, Key::Enter);
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.app.page == Page::Search {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
        s.frame(RawInput::default());
    }
    assert!(s.app.page == Page::Detail);
    assert_eq!(
        s.app.rows[s.app.selected].body,
        "Строка для мгновенного перехода"
    );
}

#[test]
fn quick_filters_wrap_as_whole_buttons_in_the_smallest_window() {
    let mut s = Session::new();
    resize_main_window(&mut s, 680., 420.);
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    for label in [
        "Важные",
        "Без тегов",
        "Закреплённые",
        "Просроченные задачи",
        "Логи за неделю",
        "Сниппеты YARA",
        "Изображения",
        "Неразрешённые ссылки",
    ] {
        let text = painted_text(&mut s, label).unwrap_or_else(|| panic!("Missing: {label}"));
        assert_eq!(text.galley.rows.len(), 1, "{label}");
        assert!(text.pos.x + text.galley.size().x < 680., "clipped {label}");
    }
}
