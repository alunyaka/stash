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

fn capture(s: &mut Session, text: &str, host: &str, app: &str) -> i64 {
    let source = crate::store::CaptureSource {
        app: app.into(),
        title: "Заголовок окна".into(),
        url: format!("https://{host}/private"),
    };
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert_captured(
            &Draft {
                body: text.into(),
                tags: vec!["работа".into()],
                ..Default::default()
            },
            &source,
        )
        .unwrap();
    s.app.changed();
    s.frame(RawInput::default());
    id
}

#[test]
fn source_picker_combines_filters_and_searches_without_recent_queries() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    capture(&mut s, "Не тот браузер", "docs.example.org", "Firefox");
    capture(&mut s, "Другой сайт", "example.org.test", "Google Chrome");
    let id = capture(&mut s, "Нужная запись", "docs.example.org", "Google Chrome");
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    s.event(Event::Text("#работа".into()));
    assert!(painted_text(&mut s, "docs.example.org").is_none());
    click_label(&mut s, "Источники");
    wait_for_search(&mut s, "docs.example.org");
    assert!(painted_text(&mut s, "private").is_none());
    click_label(&mut s, "docs.example.org");
    assert_eq!(s.app.library_search.query, "#работа site:docs.example.org");
    wait_for_search(&mut s, "Не тот браузер");
    assert!(painted_text(&mut s, "Другой сайт").is_none());
    click_label(&mut s, "Источники");
    // Switch as soon as the tabs appear, even if the worker is still loading.
    wait_for_search(&mut s, "Приложения");
    click_label(&mut s, "Приложения");
    wait_for_search(&mut s, "Google Chrome");
    s.event(Event::Text("chrome".into()));
    assert!(painted_text(&mut s, "Firefox").is_none());
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(
        s.app.library_search.query,
        r#"#работа site:docs.example.org app:"Google Chrome""#
    );
    wait_for_search(&mut s, "Нужная запись");
    assert!(painted_text(&mut s, "Не тот браузер").is_none());
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].id, id);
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
fn source_dialog_opens_a_matching_search_and_back_restores_the_original() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    capture(&mut s, "Этот сайт", "news.test", "Firefox");
    capture(&mut s, "Этот браузер", "another.test", "Google Chrome");
    let id = capture(&mut s, "Оригинал", "news.test", "Google Chrome");
    assert!(s.app.select_by_id(id));
    s.frame(RawInput::default());
    click_label(&mut s, "Источник  ·  Google Chrome");
    s.frame(RawInput::default());
    click_label(&mut s, "Все с этого сайта");
    assert!(!s.app.sources.open() && s.app.page == Page::Search);
    assert_eq!(s.app.library_search.query, "site:news.test");
    wait_for_search(&mut s, "Этот сайт");
    assert!(painted_text(&mut s, "Этот браузер").is_none());
    s.key(Modifiers::ALT, Key::ArrowLeft);
    assert!(s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].id, id);
    click_label(&mut s, "Источник  ·  Google Chrome");
    s.frame(RawInput::default());
    click_label(&mut s, "Все из этого приложения");
    assert_eq!(s.app.library_search.query, r#"app:"Google Chrome""#);
    wait_for_search(&mut s, "Этот браузер");
    assert!(painted_text(&mut s, "Этот сайт").is_none());
}

#[test]
fn clearing_sources_invalidates_filtered_rows_picker_and_previous_results() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    let id = capture(&mut s, "Строка для проверки", "test.example", "Firefox");
    s.app.query = "app:firefox".into();
    s.app.filter_changed();
    assert_eq!(s.app.rows[0].id, id);
    s.app.open_search("site:test.example".into());
    wait_for_search(&mut s, "Строка для проверки");
    click_label(&mut s, "Источники");
    wait_for_search(&mut s, "Найти сайт");
    s.key(CTRL, Key::Num0);
    s.frame(RawInput::default());
    let modal = painted_text(&mut s, "Сохранение источника");
    if modal.is_none() {
        let pos = s
            .frame(RawInput::default())
            .shapes
            .into_iter()
            .rev()
            .find_map(|s| match s.shape {
                egui::Shape::Text(t) if t.galley.text().ends_with("Источники") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        click(&mut s, pos, egui::PointerButton::Primary);
    }
    s.frame(RawInput::default());
    click_label(&mut s, "Очистить сведения об источниках…");
    click_label(&mut s, "Удалить все источники");
    s.key(Modifiers::NONE, Key::Escape);
    wait_for_search(&mut s, "Совпадений нет");
    assert!(s.app.rows.is_empty());
    assert!(painted_text(&mut s, "Строка для проверки").is_none());
    click_label(&mut s, "Источники");
    wait_for_search(&mut s, "пока нет записей");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.page == Page::Search);
    assert_eq!(s.app.library_search.query, "site:test.example");
}

#[test]
fn narrow_search_panel_keeps_source_picker_visible() {
    let mut s = Session::new();
    resize_main_window(&mut s, 680., 420.);
    capture(&mut s, "Материал для теста", "example.org", "Firefox");
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    s.event(Event::Text("type:note".into()));
    click_label(&mut s, "Источники");
    wait_for_search(&mut s, "example.org");
    for name in ["Сайты", "Приложения", "С любым источником", "example.org"]
    {
        let text = painted_text(&mut s, name).unwrap();
        assert!(
            text.pos.x + text.galley.size().x <= 680.,
            "{name} clipped horizontally"
        );
        assert!(
            text.pos.y + text.galley.size().y <= 420.,
            "{name} clipped vertically"
        );
    }
    click_label(&mut s, "С любым источником");
    wait_for_search(&mut s, "Материал для теста");
    assert_eq!(s.app.library_search.query, "type:note has:source");
}

#[test]
fn picker_enter_prefers_exact_domain_and_arrows_can_choose_a_subdomain() {
    let mut s = Session::new();
    resize_main_window(&mut s, 960., 640.);
    capture(&mut s, "Поддомен", "assets.example.org", "Chrome");
    capture(&mut s, "Главный сайт", "example.org", "Chrome");
    s.key(CTRL | Modifiers::SHIFT, Key::F);
    click_label(&mut s, "Источники");
    wait_for_search(&mut s, "assets.example.org");
    s.event(Event::Text("Example.org".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.library_search.query, "site:example.org");
    wait_for_search(&mut s, "Поддомен");
    wait_for_search(&mut s, "Главный сайт");
    click_label(&mut s, "Источники");
    wait_for_search(&mut s, "assets.example.org");
    s.event(Event::Text("example.org".into()));
    s.key(Modifiers::NONE, Key::ArrowDown);
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.library_search.query, "site:assets.example.org");
    wait_for_search(&mut s, "Поддомен");
    assert!(painted_text(&mut s, "Главный сайт").is_none());
}
