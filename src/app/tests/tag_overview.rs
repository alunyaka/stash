use super::*;
use stash::store::links::Target;

const BODY: &str = "# Журнал\n- [ ] Проверить отчёт\n- [x] Сверить цифры";

fn overview() -> (Session, i64, i64) {
    let mut s = Session::new();
    resize_main_window(&mut s, 1120., 730.);
    let files = [
        ("one.txt", "Первое вложение"),
        ("two.txt", "Второе вложение"),
    ]
    .map(|(name, body)| {
        let path = s.dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        Incoming::File(path)
    });
    let (note, snippet) = {
        let mut db = s.app.db.lock().unwrap();
        let note = db
            .insert(&Draft {
                body: BODY.into(),
                tags: vec!["проект".into()],
                files: files.into(),
                ..Default::default()
            })
            .unwrap();
        let snippet = db
            .insert(&Draft {
                body: "print(42)".into(),
                snippet_title: "Ответ".into(),
                tags: vec!["проект/код".into(), "snippets/python".into()],
                ..Default::default()
            })
            .unwrap();
        db.insert(&Draft {
            body: "За пределами тега".into(),
            ..Default::default()
        })
        .unwrap();
        (note, snippet)
    };
    s.app.changed();
    finish_sidebar_animation(&mut s);
    let pos = tag_pos(&s, "проект");
    click_with(&mut s, pos, egui::PointerButton::Primary, Modifiers::ALT);
    assert!(s.app.page == Page::Tag);
    (s, note, snippet)
}

fn back_to_tag(s: &mut Session) {
    s.key(Modifiers::ALT, Key::ArrowLeft);
    s.frame(RawInput::default());
    assert!(s.app.page == Page::Tag);
    assert_eq!(s.app.query, "#проект");
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn overview_opens_each_object_then_alt_left_returns_to_the_tag() {
    let (mut s, note, snippet) = overview();
    for target in [
        Target::Note(note),
        Target::Task(note, BODY.find("[x]").unwrap()),
        Target::Snippet(snippet),
        Target::File(note, 1),
    ] {
        let pos = widget_pos(&s, ("tag-object", target));
        click(&mut s, pos, egui::PointerButton::Primary);
        match target {
            Target::Note(id) | Target::Snippet(id) => {
                assert!(s.app.page == Page::Detail);
                assert_eq!(s.app.rows[s.app.selected].id, id);
            }
            Target::Task(_, _) => {
                assert!(s.app.page == Page::Tasks);
                assert!(painted_text(&mut s, "Сверить цифры").is_some());
                assert!(painted_text(&mut s, "Проверить отчёт").is_none());
            }
            Target::File(_, _) => {
                assert!(s.app.page == Page::Files);
                wait_for_file_text(&mut s, "Второе вложение");
            }
        }
        back_to_tag(&mut s);
    }
}

#[test]
fn section_headings_keep_the_tag_when_drilling_down() {
    let (mut s, note, snippet) = overview();
    for section in 0..4usize {
        let pos = widget_pos(&s, ("tag-section", section));
        click(&mut s, pos, egui::PointerButton::Primary);
        match section {
            0 | 2 => {
                assert!(s.app.page == Page::List);
                assert_eq!(s.app.query, "#проект");
                assert_eq!(s.app.rows.len(), 1);
                assert_eq!(s.app.rows[0].id, if section == 0 { note } else { snippet });
            }
            1 => {
                assert!(s.app.page == Page::Tasks);
                assert_eq!(s.app.tasks.tag, "проект");
                assert!(painted_text(&mut s, "Проверить отчёт").is_some());
            }
            _ => {
                assert!(s.app.page == Page::Files);
                assert_eq!(s.app.file_browser.query, "#проект");
                assert_eq!(s.app.file_browser.items.len(), 2);
            }
        }
        back_to_tag(&mut s);
    }
}

#[test]
fn nested_toggle_and_local_search_filter_all_sections_without_changing_the_tag() {
    let (mut s, note, snippet) = overview();
    let item = |target| egui::Id::new(("tag-object", target));
    let code = item(Target::Snippet(snippet));
    assert!(s.ctx.read_response(code).is_some());
    click_label(&mut s, "Включать вложенные теги");
    assert!(!s.app.include_nested);
    assert!(s.ctx.read_response(code).is_none());
    click_label(&mut s, "Включать вложенные теги");
    assert!(s.app.include_nested);
    assert!(s.ctx.read_response(code).is_some());
    s.key(CTRL, Key::F);
    s.event(Event::Text("ОТВЕТ".into()));
    s.frame(RawInput::default());
    assert_eq!(s.app.query, "#проект");
    assert!(s.ctx.read_response(code).is_some());
    for object in [
        Target::Note(note),
        Target::Task(note, BODY.find("[ ]").unwrap()),
        Target::File(note, 0),
    ] {
        assert!(s.ctx.read_response(item(object)).is_none());
    }
    let pos = s.ctx.read_response(code).unwrap().rect.center();
    click(&mut s, pos, egui::PointerButton::Primary);
    back_to_tag(&mut s);
    assert!(s.ctx.read_response(item(Target::Note(note))).is_none());
}

#[test]
fn clicking_the_task_circle_updates_only_that_checkbox_in_place() {
    let (mut s, note, _) = overview();
    let task = Target::Task(note, BODY.find("[ ]").unwrap());
    let circle = egui::Id::new(("tag-object", task)).with("done");
    for expected in [true, false] {
        let pos = s.ctx.read_response(circle).unwrap().rect.center();
        click(&mut s, pos, egui::PointerButton::Primary);
        assert!(s.app.page == Page::Tag);
        let tasks = s.app.tasks.for_entry(note);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].done, expected);
        assert!(tasks[1].done);
        assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
    }
}
