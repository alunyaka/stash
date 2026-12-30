use super::*;
use chrono::{Local, NaiveTime};
use egui::PointerButton::Primary;
use stash::recurrence::Repeat;

fn first(s: &Session) -> stash::store::tasks::Task {
    s.app.db.lock().unwrap().tasks().unwrap().remove(0)
}

fn body(s: &Session) -> String {
    let id = first(s).entry_id;
    s.app.db.lock().unwrap().editor_entry(id).unwrap().body
}

fn open_first(s: &mut Session) {
    s.app.open_tasks();
    s.app.tasks.reset_filters();
    let task = first(s);
    s.frame(Default::default());
    let pos = widget_pos(s, ("planner-row", task.entry_id, task.marker));
    click(s, pos, Primary);
    s.key(Modifiers::NONE, Key::Enter);
    s.frame(Default::default());
    assert_eq!(
        s.app.tasks.current_target(),
        Some(stash::store::links::Target::Task(
            task.entry_id,
            task.marker
        ))
    );
}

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
    open_first(&mut s);
    choose(&mut s, "P4");
    assert!(s.ctx.memory(|m| m.any_popup_open()));
    assert!(!s.app.modal_open());
    choose(&mut s, "Высокий приоритет");
    assert!(!s.ctx.memory(|m| m.any_popup_open()));
    assert_eq!(body(&s), format!("{title} @p2{suffix}"));
    choose(&mut s, "Когда");
    choose(&mut s, "Завтра");
    let tomorrow = Local::now().date_naive().succ_opt().unwrap();
    assert_eq!(body(&s), format!("{title} @due({tomorrow}) @p2{suffix}"));
    choose(&mut s, "Завтра");
    let clock = egui::Id::new("task-property-popup").with("clock");
    s.frame(Default::default());
    let point = s.ctx.read_response(clock).unwrap().rect.center();
    click(&mut s, point, Primary);
    s.event(Event::Text("17:15".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(!s.app.modal_open() && !s.app.editing());
    assert_eq!(s.app.next_reminder, tomorrow.and_hms_opt(17, 15, 0));
    choose(&mut s, egui_phosphor::regular::REPEAT);
    choose(&mut s, "Каждый день");
    assert_eq!(
        body(&s),
        format!("{title} @due({tomorrow}T17:15) @repeat(mo,tu,we,th,fr,sa,su) @p2{suffix}")
    );
    choose(&mut s, egui_phosphor::regular::REPEAT);
    choose(&mut s, "Сб");
    choose(&mut s, "Вс");
    s.key(Modifiers::NONE, Key::Escape);
    let task = s.app.db.lock().unwrap().tasks().unwrap().remove(0);
    assert_eq!(task.repeat, Some(Repeat::Weekly(31)));
    assert_eq!(task.time, NaiveTime::from_hms_opt(17, 15, 0));
    assert!(s.app.page == Page::Tasks);
    choose(&mut s, "17:15");
    choose(&mut s, "Очистить");
    assert_eq!(body(&s), format!("{title} @p2{suffix}"));
    assert!(s.app.next_reminder.is_none());
    assert!(s.app.errors.is_empty());
}

#[test]
fn attached_calendar_keeps_the_task_form_and_escape_closes_one_layer() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1130., 680.);
    s.app.open_tasks();
    s.app.tasks.new_task(&s.ctx);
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
    insert_note(
        &mut s,
        "Проект\n- [ ] Пункт списка @p2\n- [x] Второй",
        vec![],
    );
    resize_main_window(&mut s, 1070., 620.);
    open_first(&mut s);
    choose(&mut s, "P2");
    choose(&mut s, "Срочный приоритет");
    assert!(s.app.page == Page::Tasks && !s.app.tasks.editing());
    assert_eq!(body(&s), "Проект\n- [ ] Пункт списка @p1\n- [x] Второй");
    s.key(CTRL, Key::Z);
    assert_eq!(body(&s), "Проект\n- [ ] Пункт списка @p2\n- [x] Второй");
    choose(&mut s, egui_phosphor::regular::REPEAT);
    click_label(&mut s, "Заметки");
    assert!(!s.ctx.memory(|m| m.any_popup_open()));
}

#[test]
fn live_description_flushes_before_a_date_click_and_bad_time_never_replaces_the_task() {
    let mut s = Session::new();
    insert_note(&mut s, "- [ ] Проверить\n\nОписание", vec!["tasks".into()]);
    resize_main_window(&mut s, 1240., 725.);
    open_first(&mut s);
    choose(&mut s, "Описание");
    s.frame(Default::default());
    s.key(CTRL, Key::End);
    s.event(Event::Text("!".into()));
    choose(&mut s, "Когда");
    assert!(!s.app.editing() && !s.app.modal_open());
    assert!(s.ctx.memory(|m| m.any_popup_open()));
    let clock = egui::Id::new("task-property-popup").with("clock");
    s.frame(Default::default());
    let point = s.ctx.read_response(clock).unwrap().rect.center();
    click(&mut s, point, Primary);
    assert!(
        s.ctx.memory(|m| m.has_focus(clock)),
        "No clock at {:?} now {:?}",
        point,
        s.ctx.read_response(clock).map(|r| r.rect)
    );
    s.event(Event::Text("12:78".into()));
    choose(&mut s, "Завтра");
    assert!(painted_text(&mut s, "Укажите время в формате").is_some());
    assert_eq!(body(&s), "- [ ] Проверить\n\nОписание!");
    s.key(CTRL, Key::A);
    s.event(Event::Text("12:30".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(!s.app.modal_open() && !s.ctx.memory(|m| m.any_popup_open()));
    let tomorrow = Local::now().date_naive().succ_opt().unwrap();
    assert_eq!(
        body(&s),
        format!("- [ ] Проверить @due({tomorrow}T12:30)\n\nОписание!")
    );
    assert_eq!(s.app.next_reminder, tomorrow.and_hms_opt(12, 30, 0));
}

#[test]
fn independent_deadline_and_evening_do_not_promote_local_checklists() {
    let mut s = Session::new();
    insert_note(
        &mut s,
        "- [ ] Приёмка\nПроверить сборку\n- [ ] Проверить лог",
        vec!["tasks".into()],
    );
    resize_main_window(&mut s, 1150., 730.);
    open_first(&mut s);
    choose(&mut s, "Срок");
    choose(&mut s, "Завтра");
    let today = Local::now().date_naive();
    assert_eq!(first(&s).deadline, today.succ_opt());
    assert_eq!(first(&s).due, None);
    choose(&mut s, "Когда");
    choose(&mut s, "Этим вечером");
    let task = first(&s);
    assert_eq!(task.slot, stash::store::tasks::Slot::Evening);
    assert_eq!(task.due, Some(today));
    assert_eq!(task.deadline, today.succ_opt());
    let local = s.app.db.lock().unwrap().tasks().unwrap().remove(1);
    let pt = widget_pos(&s, ("planner-local-check", local.entry_id, local.marker));
    click(&mut s, pt, Primary);
    assert!(body(&s).ends_with("- [x] Проверить лог"));
    assert_eq!(s.app.tasks.open_count(), 1);
    assert!(s.app.errors.is_empty());
}

#[test]
fn projects_receive_inline_tasks_and_keep_their_own_section_and_progress() {
    let mut s = Session::new();
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .add_place("План релиза", true, None)
        .unwrap();
    s.app.changed();
    s.app.go_place(id);
    resize_main_window(&mut s, 1150., 730.);
    choose(&mut s, "Добавить раздел");
    s.frame(Default::default());
    s.event(Event::Text("Интерфейс".into()));
    s.key(Modifiers::NONE, Key::Enter);
    s.frame(Default::default());
    assert_eq!(s.app.planner.sections.len(), 1);
    let section = s.app.planner.sections[0].id;
    s.key(CTRL, Key::N);
    s.frame(Default::default());
    s.event(Event::Text("Исправить отступы".into()));
    s.key(Modifiers::NONE, Key::Enter);
    s.frame(Default::default());
    let task = first(&s);
    assert_eq!(task.title, "Исправить отступы");
    assert_eq!(task.slot, stash::store::tasks::Slot::Anytime);
    assert_eq!(s.app.planner.progress(id), (0, 1));
    choose(
        &mut s,
        &format!("План релиза  {}", egui_phosphor::regular::CARET_DOWN),
    );
    choose(&mut s, "Интерфейс");
    let location = s.app.planner.location(task.entry_id).unwrap();
    assert_eq!(location.section, Some(section));
    s.frame(Default::default());
    s.frame(Default::default());
    // A full-width card must fit the same column as its section heading,
    // with planning, priority and repeat controls on one line.
    resize_main_window(&mut s, 1350., 843.);
    let frame = s.frame(Default::default());
    let label = |text: &str| {
        frame
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.pos.x > 250. && t.galley.text() == text => {
                    Some(t.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Not found {text}"))
    };
    let add = s
        .ctx
        .read_response(egui::Id::new("planner-add"))
        .unwrap()
        .rect;
    assert!(
        (label("В любое время").center().y - label("P4").center().y).abs() < 6.,
        "{:?} vs {:?}",
        label("В любое время"),
        label("P4")
    );
    let card = frame
        .shapes
        .iter()
        .flat_map(|item| match &item.shape {
            // Frames with a drop shadow paint the shadow and the face together.
            egui::Shape::Vec(parts) => parts.as_slice(),
            shape => std::slice::from_ref(shape),
        })
        .find_map(|shape| match shape {
            egui::Shape::Rect(r)
                if r.rect.width() > 700.
                    && r.rect.height() > 100.
                    && r.rect.contains(label("Исправить отступы").center())
                    && r.rect.width() < 800. =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .expect("expanded task");
    assert!(
        card.width() < 775. && card.bottom() < add.top(),
        "card {card:?}, button {add:?}"
    );
    assert!((card.left() - label("Интерфейс").left()).abs() < 10.);
    let pos = widget_pos(&s, ("planner-check", task.entry_id, task.marker));
    click(&mut s, pos, Primary);
    assert!(
        first(&s).done,
        "check at {:?}, now {:?}, errors {:?}",
        pos,
        s.ctx
            .read_response(egui::Id::new(("planner-check", task.entry_id, task.marker)))
            .map(|r| r.rect),
        s.app.errors
    );
    assert_eq!(s.app.planner.progress(id), (1, 1));
    // The exact percentage is now shown when hovering over the progress ring.
    assert!(painted_text(&mut s, "Исправить отступы").is_none());
    choose(&mut s, "Показать выполненные");
    assert!(painted_text(&mut s, "Исправить отступы").is_some());
    choose(&mut s, "Скрыть выполненные");
    assert!(painted_text(&mut s, "Исправить отступы").is_none());
    assert!(s.app.errors.is_empty());
}

#[test]
fn following_a_wiki_link_back_and_forward_restores_the_project_and_card() {
    use stash::store::{links::Target, planner::Location, tasks::Slot};
    let mut s = Session::new();
    insert_note(&mut s, "План работ", vec![]);
    let note = s.app.rows[0].id;
    insert_note(
        &mut s,
        "- [ ] Согласовать\n\nОткрыть [[План работ]]",
        vec!["tasks".into()],
    );
    let task = first(&s);
    let target = Target::Task(task.entry_id, task.marker);
    let place = {
        let mut db = s.app.db.lock().unwrap();
        let place = db.add_place("Разработка", true, None).unwrap();
        db.assign_task(
            task.entry_id,
            Some(Location {
                place,
                section: None,
            }),
        )
        .unwrap();
        place
    };
    s.app.changed();
    s.app.go_place(place);
    resize_main_window(&mut s, 1150., 730.);
    assert_eq!(
        s.app.tasks.first_for_entry(task.entry_id).unwrap().slot,
        Slot::Anytime
    );
    let row = widget_pos(&s, ("planner-row", task.entry_id, task.marker));
    click(&mut s, row, Primary);
    click(&mut s, row, Primary);
    assert_eq!(s.app.current_target(), Some(target));
    choose(&mut s, "План работ");
    assert_eq!(s.app.current_target(), Some(Target::Note(note)));
    s.app.previous_link();
    s.frame(Default::default());
    assert_eq!(s.app.tasks.place(), Some(place));
    assert_eq!(s.app.current_target(), Some(target));
    assert!(s
        .ctx
        .read_response(egui::Id::new(("planner-title", task.entry_id, task.marker)))
        .is_some());
    s.app.next_link();
    assert_eq!(s.app.current_target(), Some(Target::Note(note)));
    assert!(s.app.errors.is_empty());
}

#[test]
fn editing_a_title_inline_preserves_tags_and_saves_only_on_confirmation() {
    let mut s = Session::new();
    insert_note(
        &mut s,
        "- [ ] Встреча #проект @p2\nОбсудить план",
        vec!["tasks".into()],
    );
    resize_main_window(&mut s, 1030., 670.);
    open_first(&mut s);
    choose(&mut s, "Встреча");
    s.frame(Default::default());
    s.key(CTRL, Key::A);
    s.event(Event::Text("Не сохранять".into()));
    s.key(Modifiers::NONE, Key::Escape);
    assert_eq!(first(&s).title, "Встреча");
    choose(&mut s, "Встреча");
    s.frame(Default::default());
    s.key(CTRL, Key::A);
    s.event(Event::Text("Встреча отдела".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(body(&s), "- [ ] Встреча отдела #проект @p2\nОбсудить план");
    assert!(s.app.errors.is_empty());
}

#[test]
fn when_popover_on_the_bottom_toolbar_schedules_without_expanding_the_row() {
    use stash::store::tasks::Slot;

    let mut s = Session::new();
    insert_note(&mut s, "- [ ] Прочитать статью", vec!["tasks".into()]);
    s.app.open_tasks();
    s.app.tasks.reset_filters();
    resize_main_window(&mut s, 920., 560.);
    let task = first(&s);
    let row = widget_pos(&s, ("planner-row", task.entry_id, task.marker));
    let title = egui::Id::new(("planner-title", task.entry_id, task.marker));
    click(&mut s, row, Primary);
    let today = Some(Local::now().date_naive());
    for (label, slot, day) in [
        ("Этим вечером", Slot::Evening, today),
        ("Сегодня", Slot::Inbox, today),
        ("Когда-нибудь", Slot::Someday, None),
        ("В любое время", Slot::Anytime, None),
        ("Входящие", Slot::Inbox, None),
    ] {
        let button = widget_pos(&s, "planner-when");
        click(&mut s, button, Primary);
        assert!(s.ctx.memory(|m| m.any_popup_open()));
        assert!(!s.app.modal_open() && s.ctx.read_response(title).is_none());
        let clear = label_pos(&mut s, "Очистить", 0.);
        assert!(clear.y < button.y && s.ctx.screen_rect().contains(clear));
        if day.is_none() && slot != Slot::Someday {
            choose(&mut s, egui_phosphor::regular::CARET_UP);
        }
        choose(&mut s, label);
        assert!(!s.ctx.memory(|m| m.any_popup_open()));
        let updated = first(&s);
        assert_eq!((updated.slot, updated.due), (slot, day));
    }
    assert!(s.ctx.read_response(title).is_none());
    assert!(s.app.errors.is_empty());
}

#[test]
fn keyboard_selection_moves_then_opens_in_place_and_the_toolbar_can_file_the_task() {
    let mut s = Session::new();
    insert_note(&mut s, "- [ ] Второй", vec!["tasks".into()]);
    let task = first(&s);
    insert_note(&mut s, "- [ ] Первый", vec!["tasks".into()]);
    let place = s
        .app
        .db
        .lock()
        .unwrap()
        .add_place("Документация", true, None)
        .unwrap();
    s.app.changed();
    s.app.open_tasks();
    s.app.tasks.reset_filters();
    resize_main_window(&mut s, 900., 610.);
    let title = egui::Id::new(("planner-title", task.entry_id, task.marker));
    let target = Some(stash::store::links::Target::Task(
        task.entry_id,
        task.marker,
    ));
    s.key(Modifiers::NONE, Key::ArrowDown);
    s.key(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(s.app.tasks.current_target(), target);
    assert!(s.ctx.read_response(title).is_none());
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.ctx.read_response(title).is_some());
    s.key(Modifiers::NONE, Key::Escape);
    s.frame(Default::default());
    assert!(s.ctx.read_response(title).is_none());
    assert_eq!(s.app.tasks.current_target(), target);
    let button = widget_pos(&s, "planner-move");
    click(&mut s, button, Primary);
    choose(&mut s, "Документация");
    assert_eq!(s.app.planner.location(task.entry_id).unwrap().place, place);
    assert!(s.ctx.read_response(title).is_none());
    assert!(s.app.errors.is_empty());
}
