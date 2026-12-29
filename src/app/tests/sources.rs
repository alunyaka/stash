use super::*;
use crate::store::CaptureSource;

fn sources_tab(s: &mut Session) {
    s.key(CTRL, Key::Num0);
    s.frame(RawInput::default());
    click_label(s, "Источники");
    s.frame(RawInput::default());
    assert!(painted_text(s, "Сохранение источника").is_some());
}

fn captured(s: &mut Session) -> i64 {
    let source = CaptureSource {
        app: "Test Browser".into(),
        title: "Окно со статьёй".into(),
        url: "https://example.test/article".into(),
    };
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert_captured(
            &Draft {
                body: "Содержимое".into(),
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
fn settings_apply_privacy_choices_only_after_confirmation() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    assert_eq!(s.app.source_prefs, SourcePrefs::default());
    assert!(!s.app.quick.record_paths);
    sources_tab(&mut s);
    click_label(&mut s, "Приложение и заголовок окна");
    click_label(&mut s, "Отмена");
    assert_eq!(s.app.source_prefs, SourcePrefs::default());
    assert!(!s.dir.path().join("sources.txt").exists());
    sources_tab(&mut s);
    click_label(&mut s, "Адрес страницы");
    click_label(&mut s, "Исходные пути импортированных файлов");
    click_label(&mut s, "Применить");
    let prefs = SourcePrefs {
        window: false,
        url: true,
        files: true,
    };
    assert_eq!(s.app.source_prefs, prefs);
    assert_eq!(s.app.location.source_prefs(), prefs);
    assert!(s.app.quick.record_paths);
    sources_tab(&mut s);
    click_label(&mut s, "Отключить всё");
    click_label(&mut s, "Применить");
    assert_eq!(s.app.source_prefs, SourcePrefs::default());
    assert!(!s.app.quick.record_paths);
    assert_eq!(s.app.location.source_prefs(), SourcePrefs::default());
}

#[test]
fn source_details_and_confirmed_removal_do_not_edit_note() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    let id = captured(&mut s);
    click_label(&mut s, "Источник  ·  Test Browser");
    assert!(s.app.sources.open() && s.app.modal_open());
    assert!(painted_text(&mut s, "Окно со статьёй").is_some());
    assert!(painted_text(&mut s, "https://example.test/article").is_some());
    s.key(CTRL, Key::E);
    assert!(!s.app.editing());
    click_label(&mut s, "Забыть источник…");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.sources.open());
    assert!(!s.app.db.lock().unwrap().sources(id).unwrap().is_empty());
    click_label(&mut s, "Источник  ·  Test Browser");
    click_label(&mut s, "Забыть источник…");
    click_label(&mut s, "Удалить сведения");
    assert!(!s.app.sources.open());
    assert!(s.app.db.lock().unwrap().sources(id).unwrap().is_empty());
    assert!(painted_text(&mut s, "Test Browser").is_none());
    assert_eq!(s.app.rows[s.app.selected].body, "Содержимое");
}

#[test]
fn clear_sources_is_separate_from_disabling_collection() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    let id = captured(&mut s);
    sources_tab(&mut s);
    click_label(&mut s, "Очистить сведения об источниках…");
    click_label(&mut s, "Оставить");
    assert!(!s.app.db.lock().unwrap().sources(id).unwrap().is_empty());
    click_label(&mut s, "Очистить сведения об источниках…");
    click_label(&mut s, "Удалить все источники");
    assert!(s.app.db.lock().unwrap().sources(id).unwrap().is_empty());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(painted_text(&mut s, "Test Browser").is_none());
    assert_eq!(s.app.rows.len(), 1);
}

#[test]
fn editor_import_uses_setting_and_source_can_be_forgotten_in_files() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    let path = s.dir.path().join("тест.log");
    std::fs::write(&path, "INFO загрузка завершена").unwrap();
    s.app.open_settings();
    s.app.settings.source_prefs.files = true;
    assert!(s.app.save_source_prefs());
    s.app.settings = Default::default();
    s.key(CTRL, Key::N);
    s.app.draft.body = "Файлы для теста".into();
    s.app.draft.files = vec![Incoming::File(path.clone())];
    s.key(CTRL, Key::Enter);
    s.finish_import();
    let id = s.app.rows[0].id;
    let original = path.display().to_string();
    assert_eq!(
        s.app
            .db
            .lock()
            .unwrap()
            .file_source(id, 0)
            .unwrap()
            .as_deref(),
        Some(original.as_str())
    );
    std::fs::remove_file(&path).unwrap();
    s.app.open_files();
    s.frame(RawInput::default());
    open_highlighted_file(&mut s, id, 0, "INFO загрузка завершена");
    click_label(&mut s, "Источник  ·  Исходный путь");
    assert!(painted_text(&mut s, &original).is_some());
    click_label(&mut s, "Забыть источник…");
    click_label(&mut s, "Удалить сведения");
    assert!(!s.app.sources.open());
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .file_source(id, 0)
        .unwrap()
        .is_none());
    assert!(painted_text(&mut s, "INFO загрузка завершена").is_some());
}
