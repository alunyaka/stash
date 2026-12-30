use super::*;
use stash::store::links::Target;

// Use the actual glyph position rather than a hard-coded point. The reader
// and sidebar use independently configurable fonts.
fn hit_text(s: &mut Session, text: &str, word: &str, min_x: f32) {
    let pos = s
        .frame(RawInput::default())
        .shapes
        .into_iter()
        .find_map(|s| {
            let egui::Shape::Text(t) = s.shape else {
                return None;
            };
            if t.pos.x < min_x || !t.galley.text().contains(text) {
                return None;
            }
            let byte = t.galley.text().find(word)?;
            let n = t.galley.text()[..byte].chars().count();
            let cursor = egui::text::CCursor::new(n + 1);
            let point = t.galley.pos_from_ccursor(cursor).center() + t.pos.to_vec2();
            Some(point)
        })
        .unwrap_or_else(|| panic!("Not painted: {text}"));
    click(s, pos, egui::PointerButton::Primary);
}

#[test]
fn clickable_alias_and_backlinks_between_note_file_task_and_snippet() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1240., 780.);
    let path = s.dir.path().join("input.csv");
    std::fs::write(&path, "1,2,3").unwrap();
    let (parent, snippet, source) = {
        let mut db = s.app.db.lock().unwrap();
        let parent = db
            .insert(&Draft {
                body: "# Таблица\n- [ ] Проверить [[Данные]] @p2".into(),
                files: vec![Incoming::File(path)],
                ..Default::default()
            })
            .unwrap();
        let snippet = db
            .insert(&Draft {
                body: "print(5)".into(),
                tags: vec!["snippets/python".into()],
                snippet_title: "Код проверки".into(),
                ..Default::default()
            })
            .unwrap();
        let source = db
            .insert(&Draft {
                body: "# Данные\n\nСм. [[input.csv|таблицу]] и [[Код проверки]].\n\n#тест".into(),
                ..Default::default()
            })
            .unwrap();
        (parent, snippet, source)
    };
    s.app.changed();
    s.app.open_target(Target::Note(source));
    finish_sidebar_animation(&mut s);
    assert_eq!(s.app.links.backlinks(Target::Note(source)).len(), 1);
    hit_text(&mut s, "См. таблицу", "таблицу", 515.);
    assert!(s.app.page == Page::Files);
    wait_for_file_text(&mut s, "1,2,3");
    assert!(painted_text(&mut s, "Обратные ссылки").is_some());
    hit_text(&mut s, "Данные", "Данные", 520.);
    assert!(s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].id, source);
    hit_text(&mut s, "См. таблицу", "Код проверки", 515.);
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.rows[s.app.selected].id, snippet);
    s.key(Modifiers::ALT, Key::ArrowLeft);
    s.frame(RawInput::default());
    s.key(Modifiers::ALT, Key::ArrowRight);
    assert_eq!(s.app.rows[s.app.selected].id, snippet);
    s.key(Modifiers::ALT, Key::ArrowLeft);
    s.frame(RawInput::default());
    hit_text(&mut s, "Проверить «Данные»", "Проверить", 515.);
    assert!(s.app.page == Page::Tasks);
    assert!(s.app.tasks.for_entry(parent)[0]
        .title
        .contains("[[Данные]]"));
    finish_sidebar_animation(&mut s);
    hit_text(&mut s, "Данные", "Данные", 266.);
    assert!(s.app.page == Page::Detail);
    assert!(!s.app.tasks.editing());
    assert_eq!(s.app.rows[s.app.selected].id, source);
    hit_text(&mut s, "#тест", "#тест", 515.);
    assert!(s.app.page == Page::Tag);
    assert_eq!(s.app.query, "#тест");
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn adding_a_manual_link_does_not_change_the_source() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1160., 720.);
    insert_note(&mut s, "Целевая запись", vec![]);
    let dest = s.app.rows[0].id;
    insert_note(&mut s, "Исходный текст", vec![]);
    let from = s.app.rows[0].id;
    s.app.open_target(Target::Note(from));
    finish_sidebar_animation(&mut s);
    click_label(&mut s, egui_phosphor::regular::LINK);
    assert!(s.app.link_dialog.is_some());
    s.frame(RawInput::default());
    s.event(Event::Text("целевая".to_owned()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.links.manual(Target::Note(from), Target::Note(dest)));
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.link_dialog.is_none());
    assert_eq!(s.app.rows[s.app.selected].body, "Исходный текст");
    hit_text(&mut s, "Целевая запись", "Целевая", 600.);
    assert_eq!(s.app.rows[s.app.selected].id, dest);
    assert!(painted_text(&mut s, "Обратные ссылки").is_some());
    assert!(s.app.errors.is_empty());
}

#[test]
fn binary_file_link_only_shows_metadata_and_backlinks() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1100., 675.);
    let path = s.dir.path().join("archive.zip");
    std::fs::write(&path, [0, 1, 2, 3]).unwrap();
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            files: vec![Incoming::File(path)],
            ..Default::default()
        })
        .unwrap();
    insert_note(&mut s, "Материалы\n[[archive.zip]]", vec![]);
    s.app.open_target(Target::File(id, 0));
    s.frame(RawInput::default());
    assert!(s.app.file_browser.preview.as_ref().unwrap().binary);
    assert!(painted_text(&mut s, "Обратные ссылки").is_some());
    assert!(painted_text(&mut s, "нет предпросмотра").is_some());
    assert!(s.app.link_dialog.is_none());
    assert!(s.app.errors.is_empty());
}

#[test]
fn clicking_missing_link_creates_once_and_preserves_a_draft() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1240., 780.);
    insert_note(
        &mut s,
        "Документы\n\nОткрыть [[Новая страница|здесь]]",
        vec![],
    );
    let from = s.app.rows[0].id;
    s.app.draft.body = "Черновик".into();
    finish_sidebar_animation(&mut s);
    assert!(s.app.links.unresolved(Target::Note(from)));
    hit_text(&mut s, "Открыть здесь", "здесь", 515.);
    assert_eq!(s.app.rows[s.app.selected].body, "# Новая страница");
    assert_eq!(s.app.draft.body, "Черновик");
    assert!(!s.app.links.unresolved(Target::Note(from)));
    assert!(painted_text(&mut s, "Обратные ссылки").is_some());
    s.key(Modifiers::ALT, Key::ArrowLeft);
    assert_eq!(s.app.rows[s.app.selected].id, from);
    s.app.create_linked_note(None, "Новая страница");
    assert_eq!(s.app.rows.len(), 2);
}
