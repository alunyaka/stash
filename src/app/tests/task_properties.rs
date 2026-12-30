use super::*;
use chrono::{Local, NaiveTime};
use egui::PointerButton::Primary;
use stash::recurrence::Repeat;

// Use the topmost label. Some popups repeat the caption of the trigger,
// and task titles can appear in both the feed and the detail pane.
fn choose(s: &mut Session, label: &str) {
    s.frame(RawInput::default());
    let frame = s.frame(RawInput::default());
    let point = frame
        .shapes
        .iter()
        .rev()
        .find_map(|item| match &item.shape {
            egui::Shape::Text(t) if t.galley.text().ends_with(label) => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {label}"));
    assert!(s.ctx.screen_rect().contains(point), "{label} at {point}");
    click(s, point, Primary);
}

#[test]
fn task_properties_update_in_place_preserving_siblings_tags_and_reminders() {
    let mut s = Session::new();
    let suffix = "  \r\nОписание\r\n- [ ] Ещё пункт #проверка @p3";
    let title = "- [ ] Понять #проект причину";
    insert_note(&mut s, &format!("{title}{suffix}"), vec!["tasks".into()]);
    resize_main_window(&mut s, 1210., 720.);
    click_card(&mut s, 0, "open", Modifiers::NONE);
    choose(&mut s, "Обычный приоритет");
    assert!(s.ctx.memory(|m| m.any_popup_open()));
    assert!(!s.app.modal_open());
    choose(&mut s, "Высокий приоритет");
    assert!(!s.ctx.memory(|m| m.any_popup_open()));
    assert_eq!(s.app.rows[0].body, format!("{title} @p2{suffix}"));
    choose(&mut s, "Без срока");
    choose(&mut s, "Завтра");
    let tomorrow = Local::now().date_naive().succ_opt().unwrap();
    assert_eq!(
        s.app.rows[0].body,
        format!("{title} @due({tomorrow}) @p2{suffix}")
    );
    choose(&mut s, "Завтра");
    let clock = egui::Id::new("task-property-popup").with("clock");
    let point = s.ctx.read_response(clock).unwrap().rect.center();
    click(&mut s, point, Primary);
    s.event(Event::Text("17:15".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(!s.app.modal_open() && !s.app.editing());
    assert_eq!(s.app.next_reminder, tomorrow.and_hms_opt(17, 15, 0));
    choose(&mut s, "Без повтора");
    choose(&mut s, "Каждый день");
    assert_eq!(
        s.app.rows[0].body,
        format!("{title} @due({tomorrow}T17:15) @repeat(mo,tu,we,th,fr,sa,su) @p2{suffix}")
    );
    choose(&mut s, "Каждый день");
    choose(&mut s, "Сб");
    choose(&mut s, "Вс");
    s.key(Modifiers::NONE, Key::Escape);
    let task = s.app.db.lock().unwrap().tasks().unwrap().remove(0);
    assert_eq!(task.repeat, Some(Repeat::Weekly(31)));
    assert_eq!(task.time, NaiveTime::from_hms_opt(17, 15, 0));
    assert!(s.app.page == Page::Detail);
    choose(&mut s, "17:15");
    choose(&mut s, "Без срока");
    assert_eq!(s.app.rows[0].body, format!("{title} @p2{suffix}"));
    assert!(s.app.next_reminder.is_none());
    assert!(s.app.errors.is_empty());
}

#[test]
fn attached_calendar_keeps_the_task_form_and_escape_closes_one_layer() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1130., 680.);
    click_label(&mut s, "tasks");
    s.key(CTRL, Key::N);
    s.frame(Default::default());
    s.event(Event::Text("Написать письмо".into()));
    choose(&mut s, "Без срока");
    assert!(s.app.tasks.editing() && s.ctx.memory(|m| m.any_popup_open()));
    assert!(painted_text(&mut s, "Новая задача").is_some());
    assert!(painted_text(&mut s, "Написать письмо").is_some());
    assert!(painted_text(&mut s, "Завтра").is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.tasks.editing() && !s.ctx.memory(|m| m.any_popup_open()));
    choose(&mut s, "Без срока");
    choose(&mut s, "Завтра");
    assert!(s.app.tasks.editing() && !s.ctx.memory(|m| m.any_popup_open()));
    s.key(Modifiers::NONE, Key::Enter);
    let task = s.app.db.lock().unwrap().tasks().unwrap().remove(0);
    assert_eq!(task.due, Local::now().date_naive().succ_opt());
    assert_eq!(task.title, "Написать письмо");
}

#[test]
fn inline_task_and_standalone_task_use_the_same_popup_and_undo_path() {
    let mut s = Session::new();
    insert_note(&mut s, "Проект\n- [ ] Пункт списка\n- [x] Второй", vec![]);
    resize_main_window(&mut s, 1070., 620.);
    click_label(&mut s, "tasks");
    choose(&mut s, "Обычный приоритет");
    choose(&mut s, "Срочный приоритет");
    assert!(s.app.page == Page::Tasks && !s.app.tasks.editing());
    assert_eq!(
        s.app.rows[0].body,
        "Проект\n- [ ] Пункт списка @p1\n- [x] Второй"
    );
    s.key(CTRL, Key::Z);
    assert_eq!(
        s.app.rows[0].body,
        "Проект\n- [ ] Пункт списка\n- [x] Второй"
    );
    choose(&mut s, "Без повтора");
    click_label(&mut s, "Все записи");
    assert!(!s.ctx.memory(|m| m.any_popup_open()));
}

#[test]
fn live_description_flushes_before_a_date_click_and_bad_time_never_replaces_the_task() {
    let mut s = Session::new();
    insert_note(&mut s, "- [ ] Проверить\n\nОписание", vec!["tasks".into()]);
    resize_main_window(&mut s, 1240., 725.);
    click_card(&mut s, 0, "open", Modifiers::NONE);
    s.event(Event::Text("!".into()));
    assert!(s.app.editing());
    choose(&mut s, "Без срока");
    assert!(!s.app.editing() && !s.app.modal_open());
    assert!(s.ctx.memory(|m| m.any_popup_open()));
    let clock = egui::Id::new("task-property-popup").with("clock");
    let point = s.ctx.read_response(clock).unwrap().rect.center();
    click(&mut s, point, Primary);
    s.event(Event::Text("12:78".into()));
    choose(&mut s, "Завтра");
    assert!(painted_text(&mut s, "Укажите время в формате").is_some());
    assert_eq!(s.app.rows[0].body, "- [ ] Проверить\n\nОписание!");
    s.key(CTRL, Key::A);
    s.event(Event::Text("12:30".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(!s.app.modal_open() && !s.ctx.memory(|m| m.any_popup_open()));
    let tomorrow = Local::now().date_naive().succ_opt().unwrap();
    assert_eq!(
        s.app.rows[0].body,
        format!("- [ ] Проверить @due({tomorrow}T12:30)\n\nОписание!")
    );
    assert_eq!(s.app.next_reminder, tomorrow.and_hms_opt(12, 30, 0));
}
