use super::*;

#[test]
fn markdown_export_keeps_the_open_draft_and_pauses_a_storage_move() {
    let mut s = Session::new();
    resize_main_window(&mut s, 970., 720.);
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "Материал".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.key(CTRL, Key::N);
    s.event(Event::Text("Черновик".into()));
    s.app.open_settings();
    for _ in 0..3 {
        s.frame(RawInput::default());
    }
    click_label(&mut s, "Хранилище");
    assert!(painted_text(&mut s, "Экспорт в Markdown").is_some());
    let old = s.app.storage_path().to_owned();
    let out = tempfile::tempdir().unwrap();
    s.app.start_markdown_export(out.path().to_owned());
    assert!(s.app.moving());
    s.app.settings.destination = Some(out.path().to_owned());
    s.app.start_move();
    assert!(s.app.move_job.is_none());
    s.app.settings.destination = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.app.moving() {
        s.frame(RawInput::default());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(s.app.settings.error.is_none());
    assert!(s.app.settings.open);
    for _ in 0..3 {
        s.frame(RawInput::default());
    }
    assert!(painted_text(&mut s, "Экспорт завершён").is_some());
    assert_eq!(s.app.storage_path(), old);
    assert_eq!(s.app.draft.body, "Черновик");
    let folder = out
        .path()
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let index = std::fs::read_to_string(folder.join("index.md")).unwrap();
    assert!(index.contains("Материал") && !index.contains("Черновик"));
}
