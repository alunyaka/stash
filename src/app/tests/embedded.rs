use super::*;
use egui::PointerButton::Primary;
use stash::store::{embedded, links::Target};

#[test]
fn opens_today_and_ctrl_shift_t_makes_a_live_task_block() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let app = App::new(
        &cc,
        Store::open(dir.path()).unwrap(),
        Location::new(dir.path()).unwrap(),
    );
    assert!(app.page == Page::Tasks);
    let mut s = Session { app, ctx, dir };
    resize_main_window(&mut s, 1260., 850.);
    assert!(painted_text(&mut s, "Сегодня").is_some());
    s.app.open_notes();
    s.key(CTRL, Key::N);
    s.event(Event::Paste(
        "# План\n\n- [ ] Локальный пункт\n\nПозвонить завтра в 10:00".into(),
    ));
    s.key(CTRL | Modifiers::SHIFT, Key::T);
    let body = s.app.active_draft().body.clone();
    assert_eq!(
        embedded::blocks(&body).len(),
        1,
        "{body} {:?}",
        s.app.errors
    );
    let task = embedded::blocks(&body)[0].1;
    let block = s.app.tasks.first_for_entry(task).unwrap();
    assert!(block.time.is_some() && block.due.is_some());
    assert_eq!(block.title, "Позвонить");
    assert_eq!(s.app.tasks.open_count(), 1);
    let rendered = painted_text(&mut s, "Позвонить").unwrap();
    assert!(!rendered.galley.text().contains("stash-task:"));
    s.key(CTRL, Key::Enter);
    finish_sidebar_animation(&mut s);
    assert_eq!(s.app.rows.len(), 1);
    let note = s.app.rows[0].id;
    assert_eq!(s.app.links.task_parents(task), [note]);
    let center = label_pos(&mut s, "Позвонить", 480.);
    let title = painted_text(&mut s, "Позвонить").unwrap();
    click(&mut s, egui::pos2(title.pos.x - 16., center.y), Primary);
    assert!(
        s.app.tasks.first_for_entry(task).unwrap().done,
        "{:?}",
        s.app.errors
    );
    click(&mut s, center, Primary);
    assert!(s.app.page == Page::Tasks);
    assert_eq!(s.app.current_target(), Some(Target::Task(task, 2)));
    s.key(Modifiers::ALT, Key::ArrowLeft);
    assert_eq!(s.app.current_target(), Some(Target::Note(note)));
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn task_description_wiki_links_open_note_and_file_without_editing() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1270., 830.);
    let path = s.dir.path().join("отчёт.log");
    std::fs::write(&path, "2026 log text").unwrap();
    let (note, task) = {
        let mut db = s.app.db.lock().unwrap();
        let note = db
            .insert(&Draft {
                body: "# План встречи".into(),
                files: vec![Incoming::File(path)],
                ..Default::default()
            })
            .unwrap();
        let task = db
            .insert(&Draft {
                body: "Созвон\n\nСверить [[План встречи|повестку]] и [[отчёт.log|файл журнала]]."
                    .into(),
                tags: vec!["tasks".into()],
                ..Default::default()
            })
            .unwrap();
        (note, task)
    };
    s.app.changed();
    s.app.open_target(Target::Task(task, 2));
    finish_sidebar_animation(&mut s);
    click_label(&mut s, "повестку");
    assert_eq!(s.app.current_target(), Some(Target::Note(note)));
    s.key(Modifiers::ALT, Key::ArrowLeft);
    finish_sidebar_animation(&mut s);
    assert_eq!(
        s.app.links.resolve("отчёт.log").unwrap().target,
        Target::File(note, 0)
    );
    // Wrapped inline labels share the row origin. Hit the first visible
    // glyph rather than the bounding box (which includes preceding text).
    let text = painted_text(&mut s, "файл журнала").unwrap();
    let pos = text
        .galley
        .pos_from_ccursor(egui::text::CCursor::new(1))
        .center()
        + text.pos.to_vec2();
    click(&mut s, pos, Primary);
    assert!(
        s.app.page == Page::Files,
        "target={:?} errors={:?} pos={pos:?} dialog={:?}",
        s.app.current_target(),
        s.app.errors,
        s.app.modal_open()
    );
    wait_for_file_text(&mut s, "2026 log text");
    assert_eq!(s.app.current_target(), Some(Target::File(note, 0)));
    s.key(Modifiers::ALT, Key::ArrowLeft);
    assert_eq!(s.app.current_target(), Some(Target::Task(task, 2)));
    assert!(!s.app.tasks.editing());
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn slash_task_accepts_an_existing_task_and_unlinking_does_not_remove_it() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1260., 850.);
    insert_note(&mut s, "Согласовать отчёт", vec!["tasks".into()]);
    s.key(CTRL, Key::N);
    s.event(Event::Text("# Статус\n\n/task".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(
        s.app.task_insert.is_some(),
        "{:?} {}",
        s.app.errors,
        s.app.draft.body
    );
    finish_sidebar_animation(&mut s);
    click_label(&mut s, "Согласовать отчёт");
    assert!(s.app.task_insert.is_none());
    let body = s.app.active_draft().body.clone();
    let blocks = embedded::blocks(&body);
    assert_eq!(blocks.len(), 1, "{body} {:?}", s.app.errors);
    let task = blocks[0].1;
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.tasks.open_count(), 1);
    let parent = s.app.rows[0].id;
    assert_eq!(s.app.links.task_parents(task), [parent]);
    let start = body[..blocks[0].0.end].chars().count();
    s.app.begin_at(&s.ctx, start);
    s.frame(Default::default());
    s.key(Modifiers::NONE, Key::Backspace);
    assert!(!s.app.active_draft().body.contains("stash-task:"));
    s.app.leave_editor(&s.ctx);
    assert!(s.app.links.task_parents(task).is_empty());
    assert_eq!(s.app.tasks.open_count(), 1);
    assert_eq!(s.app.rows[0].body.trim(), "# Статус");
}
