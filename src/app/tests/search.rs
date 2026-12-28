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
