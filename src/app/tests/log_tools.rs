use super::*;
use egui::PointerButton;
use egui_phosphor::regular as icon;
use stash::store::links::Target;

fn copy_button(s: &mut Session, label: &str) -> String {
    let pos = label_pos(s, label, 0.);
    press_at(s, pos);
    let output = s.event(primary_button(pos, false));
    output
        .platform_output
        .commands
        .into_iter()
        .find_map(|cmd| match cmd {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        })
        .expect("copy button should return text")
}

#[test]
fn gutter_click_toggles_a_persistent_bookmark_and_context_menu_copies_the_line_link() {
    let mut s = Session::new();
    let path = s.dir.path().join("trace.log");
    std::fs::write(&path, "INFO start\r\nERROR timeout\r\nWARN end").unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(path)]);
    let target = Target::File(id, 0);
    open_highlighted_file(&mut s, id, 0, "INFO start");
    let row = widget_pos(&s, ("file-row", id, 0usize));
    let number = label_pos(&mut s, "2", row.x);
    click(&mut s, number, PointerButton::Primary);
    assert_eq!(
        s.app
            .db
            .lock()
            .unwrap()
            .file_bookmarks(target)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2]
    );
    click(&mut s, number, PointerButton::Secondary);
    wait_for_file_text(&mut s, "Скопировать ссылку на строку");
    assert_eq!(
        copy_button(&mut s, "Скопировать ссылку на строку"),
        "[[trace.log:2]]"
    );
    click(&mut s, number, PointerButton::Primary);
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .file_bookmarks(target)
        .unwrap()
        .is_empty());
}

#[test]
fn json_and_compare_use_saved_attachments_without_changing_content() {
    let mut s = Session::new();
    let mut files = Vec::new();
    for (name, body) in [("before.json", r#"{"a":1}"#), ("after.json", r#"{"a":2}"#)] {
        let path = s.dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        files.push(Incoming::File(path));
    }
    let id = open_file_library(&mut s, files);
    open_highlighted_file(&mut s, id, 0, r#"{"a":1}"#);
    click_label(&mut s, icon::BRACKETS_CURLY);
    wait_for_file_text(&mut s, "Скопировать JSON");
    assert_eq!(copy_button(&mut s, "Скопировать JSON"), "{\n  \"a\": 1\n}");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.file_browser.dialog.is_none());
    assert!(s.app.file_browser.preview.is_some());
    click_label(&mut s, icon::GIT_DIFF);
    wait_for_file_text(&mut s, "Найти второй файл");
    s.event(Event::Text("after.json".into()));
    s.key(Modifiers::NONE, Key::Enter);
    wait_for_file_text(&mut s, "Только изменения");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.file_browser.dialog.is_none());
    assert_eq!(
        std::fs::read_to_string(&s.app.rows[0].files[0].path).unwrap(),
        r#"{"a":1}"#
    );
}

#[test]
fn go_to_and_filter_use_the_same_real_line_numbers_across_windows_pages() {
    let mut s = Session::new();
    let path = s.dir.path().join("trace.log");
    let filler = "INFO x\r\n".repeat(8999);
    std::fs::write(&path, format!("INFO start\r\n{filler}ERROR 42")).unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(path)]);
    open_highlighted_file(&mut s, id, 0, "INFO start");
    s.key(CTRL, Key::G);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.file_browser.preview.is_some());
    s.key(CTRL, Key::G);
    s.event(Event::Text("9001".into()));
    s.key(Modifiers::NONE, Key::Enter);
    wait_for_file_text(&mut s, "ERROR 42");
    s.key(CTRL, Key::F);
    click_label(&mut s, ".*");
    s.event(Event::Text(r"^error \d+$".into()));
    wait_for_file_text(&mut s, "1 / 1");
    click_label(&mut s, "+ Цвет");
    s.event(Event::Text("^info start$".into()));
    wait_for_file_text(&mut s, "1 / 1");
    click_label(&mut s, "Фильтр");
    wait_for_file_text(&mut s, "Номер строки открывает");
    wait_for_file_text(&mut s, "INFO start");
    let row = widget_pos(&s, ("file-row", id, 0usize));
    let line = label_pos(&mut s, "     1", row.x);
    click(&mut s, line, PointerButton::Primary);
    wait_for_file_text(&mut s, "INFO start\nINFO x");
    assert!(painted_text(&mut s, "Номер строки открывает").is_none());
}
