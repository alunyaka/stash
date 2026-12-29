use super::*;
use egui::{OutputCommand, PointerButton};
use stash::store::links::Target;

fn select(s: &mut Session, text: &str, from: usize, to: usize) -> egui::Pos2 {
    let shape = s
        .frame(RawInput::default())
        .shapes
        .into_iter()
        .filter_map(|item| match item.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t),
            _ => None,
        })
        .max_by_key(|t| t.pos.x as i32)
        .expect("reader text");
    let at = |i| {
        shape.pos
            + shape
                .galley
                .pos_from_ccursor(egui::text::CCursor::new(i))
                .center()
                .to_vec2()
    };
    let start = at(from);
    let end = at(to);
    drag_to(s, start, end, false);
    at(from + 1)
}

#[test]
fn log_selection_is_unicode_safe_and_uses_physical_line_numbers() {
    let mut s = Session::new();
    let path = s.dir.path().join("trace.log");
    let body = "INFO старт\nERROR привет\nWARN конец.";
    std::fs::write(&path, body.replace('\n', "\r\n")).unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(path)]);
    open_highlighted_file(&mut s, id, 0, "INFO старт");
    let pos = select(&mut s, body, 12, body.chars().count() - 1);
    let selection = "RROR привет\nWARN конец";
    assert_eq!(
        ui::fragments::read_selection(&s.ctx).as_deref(),
        Some(selection)
    );
    let out = s.event(Event::Copy);
    assert!(out
        .platform_output
        .commands
        .contains(&OutputCommand::CopyText(selection.into())));
    click(&mut s, pos, PointerButton::Secondary);
    let copy = label_pos(&mut s, "Скопировать ссылку на строку 2", 0.);
    press_at(&mut s, copy);
    let out = s.event(primary_button(copy, false));
    assert!(out
        .platform_output
        .commands
        .contains(&OutputCommand::CopyText("[[trace.log:2]]".into())));
    click(&mut s, pos, PointerButton::Secondary);
    click_label(&mut s, "Новая заметка…");
    assert!(s.app.fragment.is_some());
    click_label(&mut s, "Добавить ссылку [[trace.log:2]]");
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.fragment.is_none() && s.app.page == Page::Files);
    let rows = s
        .app
        .db
        .lock()
        .unwrap()
        .search("привет", false, 10)
        .unwrap();
    let note = rows.iter().find(|r| r.id != id).unwrap();
    assert_eq!(
        note.body,
        format!("{selection}\n\nИсточник — [[trace.log:2]]")
    );
    assert!(s
        .app
        .links
        .backlinks(Target::File(id, 0))
        .iter()
        .any(|i| i.target == Target::Note(note.id)));
}

#[test]
fn reader_menu_cancels_then_appends_without_clobbering_either_note() {
    let mut s = Session::new();
    insert_note(&mut s, "Дневник", vec![]);
    let destination = s.app.rows[0].id;
    let body = "Проверь **сервер** завтра.";
    insert_note(&mut s, body, vec![]);
    let source = s.app.rows.iter().find(|r| r.id != destination).unwrap().id;
    s.app.open_target(Target::Note(source));
    s.frame(RawInput::default());
    let pos = select(&mut s, "Проверь сервер завтра.", 8, 14);
    assert_eq!(
        ui::fragments::read_selection(&s.ctx).as_deref(),
        Some("сервер")
    );
    click(&mut s, pos, PointerButton::Secondary);
    click_label(&mut s, "Новая задача…");
    assert!(s.app.fragment.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.fragment.is_none());
    assert_eq!(s.app.rows.len(), 2);
    let pos = select(&mut s, "Проверь сервер завтра.", 8, 14);
    click(&mut s, pos, PointerButton::Secondary);
    click_label(&mut s, "Дописать в заметку…");
    s.event(Event::Text("дневник".into()));
    s.app
        .db
        .lock()
        .unwrap()
        .append_quick(
            destination,
            &Draft {
                body: "Дополнение".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.fragment.is_none());
    let rows = s.app.db.lock().unwrap().search("", false, 10).unwrap();
    assert_eq!(
        rows.iter().find(|r| r.id == destination).unwrap().body,
        "Дневник\nДополнение\nсервер"
    );
    assert_eq!(rows.iter().find(|r| r.id == source).unwrap().body, body);
}

#[test]
fn reverse_drag_across_paragraphs_uses_display_order_and_clears_on_navigation() {
    let mut s = Session::new();
    insert_note(&mut s, "Другая запись", vec![]);
    let other = s.app.rows[0].id;
    insert_note(
        &mut s,
        "Начало текста.\n\nВторой абзац.\n\nПоследняя строка.",
        vec![],
    );
    let source = s.app.rows.iter().find(|r| r.id != other).unwrap().id;
    s.app.open_target(Target::Note(source));
    s.frame(RawInput::default());
    let at = |s: &mut Session, text: &str, offset| {
        let t = s
            .frame(RawInput::default())
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some(t),
                _ => None,
            })
            .max_by_key(|t| t.pos.x as i32)
            .unwrap();
        t.pos
            + t.galley
                .pos_from_ccursor(egui::text::CCursor::new(offset))
                .center()
                .to_vec2()
    };
    let from = at(&mut s, "Последняя строка.", 9);
    let to = at(&mut s, "Начало текста.", 7);
    drag_to(&mut s, from, to, false);
    assert_eq!(
        ui::fragments::read_selection(&s.ctx).as_deref(),
        Some("текста.\nВторой абзац.\nПоследняя")
    );
    s.app.open_target(Target::Note(other));
    s.frame(RawInput::default());
    assert!(ui::fragments::read_selection(&s.ctx).is_none());
}

#[test]
fn editor_selection_keeps_unsaved_changes_and_the_copy_is_a_separate_note() {
    let mut s = Session::new();
    insert_note(&mut s, "Было", vec![]);
    let id = s.app.rows[0].id;
    s.key(CTRL, Key::E);
    s.key(CTRL, Key::A);
    let body = "Проверь сервер завтра.";
    s.event(Event::Text(body.into()));
    s.frame(RawInput::default());
    assert_eq!(s.app.active_draft().body, body);
    let pos = select(&mut s, body, 8, 14);
    click(&mut s, pos, PointerButton::Secondary);
    click_label(&mut s, "Новая заметка…");
    assert!(s.app.fragment.is_some());
    s.key(CTRL, Key::Enter);
    assert!(s.app.fragment.is_none() && s.app.editing());
    assert_eq!(s.app.active_draft().body, body);
    let rows = s.app.db.lock().unwrap().search("", false, 10).unwrap();
    assert_eq!(rows.iter().find(|r| r.id == id).unwrap().body, "Было");
    assert_eq!(rows.iter().find(|r| r.id != id).unwrap().body, "сервер");
}

#[test]
fn log_transform_uses_the_same_range_from_palette_and_context_menu() {
    let mut s = Session::new();
    let path = s.dir.path().join("trace.log");
    let body = "INFO start\nYWJj\nWARN end";
    std::fs::write(&path, body).unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(path)]);
    open_highlighted_file(&mut s, id, 0, "INFO start");
    for context in [false, true] {
        let pos = select(&mut s, body, 11, 15);
        assert_eq!(
            ui::fragments::read_selection(&s.ctx).as_deref(),
            Some("YWJj")
        );
        if context {
            click(&mut s, pos, PointerButton::Secondary);
            click_label(&mut s, "Преобразовать текст…");
        } else {
            s.key(CTRL, Key::K);
            s.event(Event::Text("Кодировать в Base64".into()));
            s.key(Modifiers::NONE, Key::Enter);
        }
        assert!(s.app.transform.is_some());
        await_transform(&mut s);
        assert_eq!(
            s.app
                .transform
                .as_ref()
                .unwrap()
                .result()
                .unwrap()
                .as_deref()
                .unwrap(),
            "WVdKag=="
        );
        s.key(Modifiers::NONE, Key::Escape);
        s.frame(RawInput::default());
        assert!(s.app.transform.is_none());
    }
}

#[test]
fn linked_snippet_from_a_log_keeps_the_anchor_out_of_the_code() {
    let mut s = Session::new();
    let path = s.dir.path().join("trace.log");
    let body = "INFO start\ncode\nWARN end";
    std::fs::write(&path, body).unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(path)]);
    open_highlighted_file(&mut s, id, 0, "INFO start");
    let pos = select(&mut s, body, 11, 15);
    click(&mut s, pos, PointerButton::Secondary);
    click_label(&mut s, "Новый сниппет…");
    click_label(&mut s, "Связать с источником без изменения кода");
    s.key(Modifiers::NONE, Key::Enter);
    let code = s
        .app
        .db
        .lock()
        .unwrap()
        .search_filtered("", Filter::Snippets, 2, true)
        .unwrap()
        .remove(0);
    assert_eq!(code.body, "code");
    assert_eq!(
        s.app
            .links
            .source_line(Target::Snippet(code.id), Target::File(id, 0)),
        Some(2)
    );
}
