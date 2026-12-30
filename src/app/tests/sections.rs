use super::*;

#[test]
fn find_in_preview_traverses_the_whole_file_and_leaves_library_search_alone() {
    let mut s = Session::new();
    let file = s.dir.path().join("verbose.log");
    let filler = "INFO продолжение\r\n".repeat(20000);
    let source = format!("ERROR Ошибка первая\r\n{filler}ERROR ОШИБКА последняя\r\n");
    assert!(source.len() > 512 * 1024);
    std::fs::write(&file, &source).unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(file)]);
    s.key(CTRL, Key::F);
    s.event(Event::Text("verbose".into()));
    open_highlighted_file(&mut s, id, 0, "Ошибка первая");
    s.key(CTRL, Key::F);
    let focused = |s: &Session| s.ctx.memory(|m| m.has_focus(egui::Id::new("file-find")));
    assert!(focused(&s));
    s.event(Event::Text("ошибка".into()));
    wait_for_file_text(&mut s, "1 / 2");
    assert_eq!(s.app.file_browser.query, "verbose");
    for (mods, key, expected, count) in [
        (Modifiers::NONE, Key::Enter, "ОШИБКА последняя", "2 / 2"),
        (Modifiers::NONE, Key::F3, "Ошибка первая", "1 / 2"),
        (Modifiers::SHIFT, Key::Enter, "ОШИБКА последняя", "2 / 2"),
        (Modifiers::SHIFT, Key::F3, "Ошибка первая", "1 / 2"),
    ] {
        s.key(mods, key);
        wait_for_file_text(&mut s, expected);
        wait_for_file_text(&mut s, count);
        assert!(focused(&s));
    }
    s.key(CTRL, Key::F);
    s.event(Event::Text("которойнет".into()));
    wait_for_file_text(&mut s, "Не найдено");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!focused(&s));
    assert!(s.app.file_browser.preview.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.file_browser.preview.is_none());
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.file_browser.query, "verbose");
    assert_eq!(
        std::fs::read_to_string(&s.app.file_browser.items[0].file.path).unwrap(),
        source
    );
}

#[test]
fn opening_sections_resets_implicit_filters_but_keeps_explicit_ctrl_clicks() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1150., 780.);
    let file = s.dir.path().join("report.txt");
    std::fs::write(&file, "sample").unwrap();
    for (body, tags, attach) in [
        (
            "Встреча\n- [ ] Вложенная задача @p2",
            vec!["проект/план"],
            true,
        ),
        ("- [ ] Без срока", vec!["проект", "tasks"], false),
        ("- [ ] Посторонняя", vec!["личное", "tasks"], false),
        ("print(5)", vec!["snippets/python", "проект"], false),
        ("print(6)", vec!["snippets/python", "личное"], false),
        ("", vec!["личное"], true),
    ] {
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                body: body.into(),
                tags: tags.into_iter().map(String::from).collect(),
                files: if attach {
                    vec![Incoming::File(file.clone())]
                } else {
                    vec![]
                },
                ..Default::default()
            })
            .unwrap();
    }
    s.app.changed();
    finish_sidebar_animation(&mut s);
    assert_eq!(s.app.catalog.notes, 1);
    assert_eq!(s.app.catalog.snippets, 2);
    assert_eq!(s.app.catalog.files, 2);
    assert_eq!(s.app.rows.len(), 4);
    assert_eq!(s.app.tasks.open_count(), 3);
    click_label(&mut s, "проект");
    assert!(s.app.page == Page::Tag);
    click_label(&mut s, "Задачи");
    click_label(&mut s, "Входящие");
    assert!(s.app.tasks.tag.is_empty());
    assert!(s.app.page == Page::Tasks);
    assert!(painted_text(&mut s, "Посторонняя").is_some());
    click_label(&mut s, "Заметки");
    click_label(&mut s, "проект");
    let section = widget_pos(&s, ("tag-section", 1_usize));
    click(&mut s, section, egui::PointerButton::Primary);
    assert_eq!(s.app.tasks.tag, "проект");
    assert!(painted_text(&mut s, "Без срока").is_some());
    assert!(painted_text(&mut s, "Вложенная задача").is_some());
    assert!(painted_text(&mut s, "Посторонняя").is_none());
    click_label(&mut s, "Заметки");
    click_label(&mut s, "Сниппеты");
    assert_eq!(s.app.filter, Filter::Snippets);
    assert_eq!(s.app.query, "#snippets");
    assert_eq!(s.app.rows.len(), 2);
    let project = tag_pos(&s, "проект");
    click_with(&mut s, project, egui::PointerButton::Primary, CTRL);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, "print(5)");
    click_label(&mut s, "Файлы");
    assert!(s.app.page == Page::Files);
    assert!(s.app.file_browser.query.is_empty());
    assert_eq!(s.app.file_browser.items.len(), 2);
    let pos = tag_pos(&s, "личное");
    click_with(&mut s, pos, egui::PointerButton::Primary, CTRL);
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.file_browser.query, "#личное");
    assert_eq!(s.app.file_browser.items.len(), 1);
    assert_eq!(s.app.file_browser.items[0].title, "");
    click_label(&mut s, "Заметки");
    assert_eq!(s.app.filter, Filter::All);
    assert!(s.app.query.is_empty());
    assert_eq!(s.app.rows.len(), 4);
    let pos = tag_pos(&s, "личное");
    click_with(&mut s, pos, egui::PointerButton::Primary, CTRL);
    assert_eq!(s.app.query, "#личное");
    assert_eq!(s.app.rows.len(), 2);
    click_label(&mut s, "Файлы");
    assert!(s.app.file_browser.query.is_empty());
    assert_eq!(s.app.file_browser.items.len(), 2);
    click_label(&mut s, "проект");
    click_label(&mut s, "Python");
    assert_eq!(s.app.query, "#snippets/python");
    assert_eq!(s.app.rows.len(), 2);
}

#[test]
fn quick_note_settings_apply_or_cancel() {
    let mut s = Session::new();
    assert_eq!(s.app.quick_minutes, 30);
    for (label, action, expected) in [
        ("1 час", "Отмена", 30),
        ("1 час", "Применить", 60),
        ("Не запоминать", "Применить", 0),
    ] {
        s.app.open_settings();
        finish_sidebar_animation(&mut s);
        click_label(
            &mut s,
            &format!("{}  Быстрая запись", egui_phosphor::regular::NOTE_PENCIL),
        );
        finish_sidebar_animation(&mut s);
        click_label(&mut s, label);
        click_label(&mut s, action);
        assert_eq!(s.app.quick_minutes, expected);
        assert_eq!(s.app.location.quick_minutes(), expected);
    }
}

#[test]
fn local_checkboxes_and_plain_attachments_stay_in_notes_until_explicit_promotion() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.app.draft.files.push(Incoming::Png(vec![1, 2, 3]));
    s.key(CTRL, Key::Enter);
    s.finish_import();
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.catalog.notes, 0);
    assert_eq!(s.app.catalog.files, 1);
    s.key(CTRL, Key::N);
    s.app.draft.body = "- [ ] Купить хлеб".into();
    s.key(CTRL, Key::Enter);
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.tasks.open_count(), 0);
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(s.app.filter, Filter::All);
    let id = s.app.rows[0].id;
    s.app.convert_entry(id, stash::store::EntryKind::Task);
    assert!(s.app.page == Page::Tasks);
    assert_eq!(s.app.tasks.open_count(), 1);
    assert_eq!(
        s.app.tasks.first_for_entry(id).unwrap().title,
        "Купить хлеб"
    );
    s.app.open_notes();
    assert_eq!(s.app.rows.len(), 1);
}

#[test]
fn dragging_to_tasks_moves_the_note_without_promoting_an_unrelated_checklist() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1440., 900.);
    insert_note(
        &mut s,
        "print('Hello')",
        vec!["snippets/python".into(), "общий".into()],
    );
    insert_note(&mut s, "Заметка\n- [ ] Вложенная", vec!["общий".into()]);
    insert_note(
        &mut s,
        "Проверить импорт логов\nНе хватает 12 строк.",
        vec!["общий".into()],
    );
    finish_sidebar_animation(&mut s);
    let id = s.app.rows[0].id;
    let note_id = s.app.rows[1].id;
    let card = card_pos(&s, 0, "open");
    drag_to_tag(&mut s, card, "tasks");
    s.frame(RawInput::default());
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(s.app.rows[0].id, note_id);
    assert_eq!(s.app.tasks.open_count(), 1);
    assert_eq!(
        s.app.tasks.first_for_entry(id).unwrap().title,
        "Проверить импорт логов"
    );
    assert!(s.app.tasks.for_entry(note_id).is_empty());
    click_label(&mut s, "общий");
    for done in [true, false] {
        let circle =
            egui::Id::new(("tag-object", stash::store::links::Target::Task(id, 2))).with("done");
        let pos = s.ctx.read_response(circle).unwrap().rect.center();
        click(&mut s, pos, egui::PointerButton::Primary);
        assert_eq!(s.app.tasks.first_for_entry(id).unwrap().done, done);
        let list = s.app.db.lock().unwrap().search("", false, 3).unwrap();
        assert!(list[0].body.ends_with("Не хватает 12 строк."));
        assert!(list[1].body.ends_with("- [ ] Вложенная"));
    }
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn sidebar_add_tag_focuses_the_tag_field_in_an_empty_library() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    let add = widget_pos(&s, "sidebar-add-tag");
    click(&mut s, add, egui::PointerButton::Primary);
    s.event(Event::Text("проект".into()));
    assert!(s.app.page == Page::Compose);
    assert_eq!(s.app.draft_tags, "проект");
    assert!(s.app.draft.body.is_empty());
}

#[test]
fn task_link_opens_the_planner_and_inline_edits_preserve_tags_and_other_notes() {
    use stash::store::links::Target;
    let mut s = Session::new();
    resize_main_window(&mut s, 1200., 800.);
    insert_note(
        &mut s,
        "- [ ] Проверить отчёт @due(2038-04-18T09:30) @p2",
        vec!["отчёт".into(), "tasks".into()],
    );
    let id = s.app.db.lock().unwrap().tasks().unwrap()[0].entry_id;
    insert_note(&mut s, "Встреча\n- [ ] Согласовать заказ", vec![]);
    let list_id = s.app.rows[0].id;
    let target = Target::Task(id, 2);
    s.app.open_target(target);
    finish_sidebar_animation(&mut s);
    assert!(s.app.page == Page::Tasks);
    assert_eq!(s.app.current_target(), Some(target));
    let pos = widget_pos(&s, ("planner-title", id, 2_usize));
    click(&mut s, pos, egui::PointerButton::Primary);
    s.key(CTRL, Key::A);
    s.event(Event::Text("Сверить итоги".into()));
    s.key(Modifiers::NONE, Key::Enter);
    let task = s.app.tasks.first_for_entry(id).unwrap();
    assert_eq!(task.title, "Сверить итоги");
    assert_eq!(task.priority, 2);
    assert!(task
        .inherited_tags
        .iter()
        .chain(&task.tags)
        .any(|t| t == "отчёт"));
    assert!(s.app.next_reminder.is_some());
    assert!(s.app.tasks.for_entry(list_id).is_empty());
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn create_in_shared_tag_and_convert_while_keeping_the_same_entry() {
    use stash::store::links::Target;
    let mut s = Session::new();
    insert_note(&mut s, "План", vec!["проект".into()]);
    s.app.tag_clicked(&s.ctx, "#проект".into());
    s.key(CTRL, Key::N);
    assert_eq!(s.app.draft_tags, "проект");
    s.app.draft.body = "print(42)".into();
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.query, "#проект");
    assert_eq!(s.app.rows.len(), 2);
    let id = s.app.rows[s.app.selected].id;
    s.app.open_tab(id);
    s.app.detail_tags = "проект #snippets/python".into();
    s.app.update_tags();
    assert_eq!(s.app.current_target(), Some(Target::Snippet(id)));
    assert_eq!(s.app.query, "#проект");
    for (kind, target) in [
        (stash::store::EntryKind::Task, Target::Task(id, 2)),
        (stash::store::EntryKind::Snippet, Target::Snippet(id)),
        (stash::store::EntryKind::Note, Target::Note(id)),
    ] {
        s.app.convert_entry(id, kind);
        s.frame(RawInput::default());
        assert_eq!(s.app.current_target(), Some(target));
        let entries = s
            .app
            .db
            .lock()
            .unwrap()
            .search("#проект", false, 3)
            .unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, id);
        assert_eq!(
            entries[0].body,
            if kind == stash::store::EntryKind::Task {
                "- [ ] print(42)"
            } else {
                "print(42)"
            }
        );
        assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
    }
}

#[test]
fn unassigning_a_task_in_live_editor_does_not_resurrect_it_after_next_save() {
    let mut s = Session::new();
    insert_note(
        &mut s,
        "- [ ] Проверить почту @due(2038-10-20T21:00)",
        vec![],
    );
    let id = s.app.db.lock().unwrap().tasks().unwrap()[0].entry_id;
    s.app.open_target(stash::store::links::Target::Task(id, 2));
    s.app.convert_entry(id, stash::store::EntryKind::Note);
    s.app.edit_selected();
    assert_eq!(s.app.active_draft().body, "Проверить почту");
    s.app.active_draft().body.push_str(" позже");
    s.app.live.edited();
    s.app.flush_live(&s.ctx);
    s.app.leave_editor(&s.ctx);
    assert_eq!(s.app.rows[0].body, "Проверить почту позже");
    assert!(s.app.tasks.for_entry(id).is_empty());
    assert!(s.app.next_reminder.is_none());
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn all_entries_search_for_a_snippet_language_is_not_sticky() {
    let mut s = Session::new();
    insert_note(&mut s, "Обычная запись", vec![]);
    insert_note(&mut s, "print(42)", vec!["snippets/python".into()]);
    s.app.query = "#snippets/python".into();
    s.app.filter_changed();
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.snippet_scope(), Some("snippets/python"));
    s.app.query.clear();
    s.app.filter_changed();
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(s.app.snippet_scope(), None);
}

#[test]
fn create_inside_a_filtered_snippet_search_drops_only_unmatched_terms() {
    for live in [false, true] {
        let mut s = Session::new();
        insert_note(
            &mut s,
            "print('earlier')",
            vec!["snippets/python".into(), "проект".into()],
        );
        s.app.toggle_tag("#snippets/python".into());
        s.app.query.push_str(" #проект earlier");
        s.app.filter_changed();
        let first = s.app.rows[0].id;
        s.key(CTRL, Key::N);
        assert_eq!(s.app.draft_tags, "snippets/python проект");
        s.app.draft.body = "print(15)".into();
        if live {
            s.app.live.edited();
            s.app.flush_live(&s.ctx);
            assert_eq!(
                s.app.edit.as_ref().unwrap().original.id,
                s.app.rows[s.app.selected].id
            );
        } else {
            s.key(CTRL, Key::Enter);
        }
        assert_eq!(s.app.query, "#snippets/python #проект");
        assert_ne!(s.app.rows[s.app.selected].id, first);
        assert_eq!(s.app.rows[s.app.selected].body, "print(15)");
        assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
    }
}

#[test]
fn changing_language_keeps_the_selected_snippet_in_its_project() {
    let mut s = Session::new();
    insert_note(
        &mut s,
        "print(42)",
        vec!["snippets/python".into(), "проект".into()],
    );
    let id = s.app.rows[0].id;
    s.app.toggle_tag("#snippets/python".into());
    s.app.toggle_tag("#проект".into());
    s.app.detail_tags = "snippets/js проект".into();
    s.app.update_tags();
    assert_eq!(s.app.rows[s.app.selected].id, id);
    assert_eq!(s.app.rows[s.app.selected].syntax.as_deref(), Some("js"));
    assert_eq!(s.app.shared_tag(), Some("проект"));
    assert!(s.app.errors.is_empty());
}

#[test]
fn task_filter_reuses_results_and_reveals_a_distant_checkbox() {
    use stash::store::links::Target;
    let mut s = Session::new();
    resize_main_window(&mut s, 1250., 750.);
    let body = format!(
        "Список\n{}",
        (0..350)
            .map(|i| format!("- [ ] Строка {i} @p2\n"))
            .collect::<String>()
    );
    insert_note(&mut s, &body, vec![]);
    let id = s.app.rows[0].id;
    let marker = body.rfind("[ ]").unwrap();
    s.app.focus_mode = true;
    s.app.open_target(Target::Task(id, marker));
    finish_sidebar_animation(&mut s);
    assert!(!s.app.focus_mode);
    assert_eq!(s.app.current_target(), Some(Target::Task(id, marker)));
    assert!(s
        .ctx
        .read_response(egui::Id::new(("planner-title", id, marker)))
        .is_some());
    let first = body.find("[ ]").unwrap();
    assert!(s
        .ctx
        .read_response(egui::Id::new(("planner-row", id, first)))
        .is_none());
    s.key(CTRL, Key::F);
    s.event(Event::Text("Ничего".into()));
    s.frame(RawInput::default());
    assert_eq!(s.app.current_target(), None);
    s.key(CTRL, Key::A);
    s.event(Event::Text("Строка 249".into()));
    s.frame(RawInput::default());
    let desired = body.find("[ ] Строка 249").unwrap();
    assert!(s
        .ctx
        .read_response(egui::Id::new(("planner-title", id, desired)))
        .is_some());
    assert_eq!(s.app.current_target(), Some(Target::Task(id, desired)));
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn sidebar_counters_show_only_requested_totals_and_apply_on_confirmation() {
    use stash::location::TaskCounter;
    let mut s = Session::new();
    resize_main_window(&mut s, 1240., 850.);
    let badges = |s: &mut Session| {
        let right_edge = widget_pos(s, ("resize-panel", 0_usize)).x;
        s.frame(RawInput::default())
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.pos.x < right_edge => {
                    text.galley.text().parse::<usize>().ok()
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(badges(&mut s).is_empty());
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "Список\n- [ ] Вчера @due(2001-02-03)\n- [ ] Без срока\n- [x] Готово".into(),
            tags: vec!["работа".into()],
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    finish_sidebar_animation(&mut s);
    assert_eq!(badges(&mut s), [1]);

    let open = |s: &mut Session| {
        s.key(CTRL, Key::Num0);
        s.frame(RawInput::default());
        click_label(s, "Счётчики");
        for _ in 0..3 {
            s.frame(RawInput::default());
        }
    };
    open(&mut s);
    click_label(&mut s, "Скрыть");
    assert_eq!(s.app.settings.counters.tasks, TaskCounter::Hidden);
    click_label(&mut s, "Отмена");
    assert_eq!(badges(&mut s), [1]);

    open(&mut s);
    click_label(&mut s, "По разделам");
    click_label(&mut s, "Теги");
    click_label(&mut s, "Сниппеты и языки");
    click_label(&mut s, "Применить");
    assert_eq!(s.app.counters.tasks, TaskCounter::BySection);
    assert_eq!(s.app.location.sidebar_counters(), s.app.counters);
    assert_eq!(badges(&mut s), [1, 0, 1]);
    click_label(&mut s, "Задачи");
    // Today has both a total and a separate overdue badge. No tags or
    // snippet-language totals belong to the planner.
    assert_eq!(badges(&mut s), [1, 1]);

    open(&mut s);
    click_label(&mut s, "По умолчанию");
    click_label(&mut s, "Применить");
    assert_eq!(badges(&mut s), [1]);
    assert_eq!(
        s.app.location.sidebar_counters(),
        SidebarCounters::default()
    );
    s.app.counters.tasks = TaskCounter::Hidden;
    assert!(badges(&mut s).is_empty());
    click_label(&mut s, "Заметки");
    s.app.counters.files = true;
    s.app.counters.trash = true;
    assert_eq!(badges(&mut s), [0, 0]);
}

#[test]
fn files_with_exclusive_tags_also_open_in_the_shared_overview() {
    let mut s = Session::new();
    let id = open_file_library(&mut s, vec![Incoming::Png(vec![1]), Incoming::Png(vec![2])]);
    let item = s.app.file_browser.items[1].clone();
    s.app
        .db
        .lock()
        .unwrap()
        .set_file_tags(&item, "#вложения/фото")
        .unwrap();
    s.app.changed();
    s.app.open_notes();
    resize_main_window(&mut s, 1200., 780.);
    click_label(&mut s, "вложения");
    assert!(s.app.page == Page::Tag);
    let section = widget_pos(&s, ("tag-section", 2_usize));
    click(&mut s, section, egui::PointerButton::Primary);
    assert!(s.app.page == Page::Files);
    assert_eq!(s.app.file_browser.query, "#вложения");
    assert_eq!(s.app.file_browser.items.len(), 1);
    assert_eq!(s.app.file_browser.items[0].entry_id, id);
    assert_eq!(s.app.file_browser.items[0].position, item.position);
    s.app.open_notes();
    insert_note(&mut s, "Общий тег #вложения", vec![]);
    click_label(&mut s, "вложения");
    assert!(s.app.page == Page::Tag);
    let section = widget_pos(&s, ("tag-section", 0_usize));
    click(&mut s, section, egui::PointerButton::Primary);
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, "Общий тег #вложения");
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn planner_area_project_creation_collapse_rename_and_delete_preserve_the_task() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1210., 855.);
    click_label(&mut s, "Задачи");
    let pos = widget_pos(&s, "add-place");
    click(&mut s, pos, egui::PointerButton::Primary);
    click_label(&mut s, "Новая область");
    let submit = |s: &mut Session, name: &str| {
        s.frame(RawInput::default());
        assert!(s.ctx.memory(|m| m.has_focus(egui::Id::new("place-title"))));
        s.key(CTRL, Key::A);
        s.event(Event::Text(name.to_owned()));
        s.key(Modifiers::NONE, Key::Enter);
        s.frame(RawInput::default());
        assert!(!ui::planner::dialog_open(&s.ctx));
        assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
    };
    submit(&mut s, "Работа");
    let area = s.app.tasks.place().unwrap();
    let menu = |s: &mut Session, id: i64, action: &str| {
        let pos = widget_pos(s, ("place", id));
        click(s, pos, egui::PointerButton::Secondary);
        click_label(s, action);
    };
    menu(&mut s, area, "Новый проект");
    submit(&mut s, "Обновление");
    let project = s.app.tasks.place().unwrap();
    assert_ne!(area, project);
    assert_eq!(s.app.planner.place(project).unwrap().area, Some(area));
    for library in ["Заметки", "Файлы"] {
        click_label(&mut s, library);
        assert!(if library == "Файлы" {
            s.app.page == Page::Files
        } else {
            s.app.page == Page::List
        });
        assert!(painted_text(&mut s, "Обновление").is_none());
        click_label(&mut s, "Задачи");
        assert!(s.app.page == Page::Tasks);
        assert_eq!(s.app.tasks.place(), Some(project));
    }
    let fold = widget_pos(&s, ("area-closed", area));
    for visible in [false, true] {
        click(&mut s, fold, egui::PointerButton::Primary);
        assert_eq!(
            s.ctx
                .read_response(egui::Id::new(("place", project)))
                .is_some(),
            visible
        );
    }
    menu(&mut s, project, "Изменить");
    submit(&mut s, "Поставка");
    assert_eq!(s.app.planner.place(project).unwrap().title, "Поставка");
    let task = s
        .app
        .db
        .lock()
        .unwrap()
        .insert_at(
            &Draft {
                body: "Выставить счёт".into(),
                tags: vec!["tasks".into(), "согласование".into()],
                ..Default::default()
            },
            Some(stash::store::planner::Location {
                place: project,
                section: None,
            }),
        )
        .unwrap();
    s.app.changed();
    s.frame(RawInput::default());
    assert_eq!(s.app.planner.progress(project), (0, 1));
    click_label(&mut s, "согласование");
    assert_eq!(s.app.tasks.tag, "согласование");
    click_label(&mut s, "Сегодня");
    assert!(s.app.tasks.tag.is_empty());
    click_label(&mut s, "Поставка");
    assert_eq!(s.app.tasks.place(), Some(project));
    menu(&mut s, project, "Удалить");
    click_label(&mut s, "Удалить");
    assert!(s.app.planner.place(project).is_none());
    assert!(s.app.planner.location(task).is_none());
    assert_eq!(
        s.app.tasks.first_for_entry(task).unwrap().title,
        "Выставить счёт"
    );
    assert_eq!(s.app.tasks.place(), None);
}

#[test]
fn planner_keeps_navigation_on_a_compact_window_and_ctrl_n_starts_quick_entry() {
    let mut s = Session::new();
    resize_main_window(&mut s, 710., 610.);
    click_label(&mut s, egui_phosphor::regular::CHECK_CIRCLE);
    assert!(s.app.page == Page::Tasks);
    finish_sidebar_animation(&mut s);
    assert!(s.ctx.read_response(egui::Id::new("add-place")).is_some());
    let today = label_pos(&mut s, "Сегодня", 0.);
    let notes = label_pos(&mut s, "Заметки", 0.);
    assert!(today.y < notes.y);
    click(&mut s, today, egui::PointerButton::Primary);
    s.key(CTRL, Key::N);
    assert!(s.app.quick.visible());
    assert!(!s.app.tasks.editing());
}

#[test]
fn planner_keeps_the_library_and_list_creation_reachable_below_long_project_lists() {
    let mut s = Session::new();
    resize_main_window(&mut s, 680., 420.);
    s.app.return_to_planner();
    let footer = |s: &mut Session| {
        [
            label_pos(s, "Заметки", 0.),
            label_pos(s, "Файлы", 0.),
            label_pos(s, "Новый список", 0.),
        ]
    };
    let initial = footer(&mut s);
    assert_eq!(
        widget_pos(&s, "add-place").y,
        widget_pos(&s, "planner-add").y
    );
    assert!(initial[0].y < initial[1].y && initial[1].y < initial[2].y && initial[2].y < 420.);
    {
        let mut db = s.app.db.lock().unwrap();
        let area = db.add_place("Работа", false, None).unwrap();
        for i in 0..25 {
            db.add_place(&format!("Проект {i}"), true, Some(area))
                .unwrap();
        }
    }
    s.app.changed();
    assert_eq!(footer(&mut s), initial);
    click(&mut s, initial[1], egui::PointerButton::Primary);
    assert!(s.app.page == Page::Files);
    click_label(&mut s, egui_phosphor::regular::CHECK_CIRCLE);
    assert!(s.app.page == Page::Tasks);
    click(&mut s, initial[0], egui::PointerButton::Primary);
    assert!(s.app.page == Page::List);
}
