use super::*;

fn notes() -> Session {
    let mut s = Session::new();
    insert_note(&mut s, "Первая #проект #клиент", vec![]);
    insert_note(&mut s, "Вторая #проект #клиент", vec![]);
    resize_main_window(&mut s, 1110., 690.);
    s
}

fn choose(s: &mut Session, id: i64, action: &str) {
    s.frame(RawInput::default());
    let row = widget_pos(s, ("open", id));
    click(s, row, egui::PointerButton::Secondary);
    assert!(s.app.note_menu.is_some(), "{action}");
    click_label(s, action);
    assert!(s.app.note_menu.is_none());
}

#[test]
fn right_click_affects_the_target_including_search_archive_and_trash() {
    let mut s = notes();
    s.app.query = "#проект #клиент".into();
    s.app.filter_changed();
    let open = s.app.rows[s.app.selected].id;
    let other = s.app.rows[1 - s.app.selected].id;
    choose(&mut s, other, "Добавить в важные");
    assert_eq!(s.app.rows[s.app.selected].id, open);
    for row in &s.app.rows {
        assert_eq!(row.starred, row.id == other);
    }
    choose(&mut s, other, "Убрать из важных");
    assert!(s.app.rows.iter().all(|row| !row.starred));
    choose(&mut s, other, "В архив");
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].id, open);
    s.app.select_filter(Filter::Archive);
    choose(&mut s, other, "Вернуть из архива");
    assert!(s.app.rows.is_empty());
    s.app.select_filter(Filter::All);
    choose(&mut s, other, "В корзину");
    let confirm = s.app.confirm.take().unwrap();
    assert!(matches!(&confirm, Confirm::Delete(ids, false) if ids == &[other]));
    s.app.confirm_action(&s.ctx, confirm);
    s.app.select_filter(Filter::Trash);
    finish_sidebar_animation(&mut s);
    choose(&mut s, other, "Удалить навсегда");
    assert!(matches!(s.app.confirm.take(), Some(Confirm::Delete(ids, true)) if ids == [other]));
    finish_sidebar_animation(&mut s);
    choose(&mut s, other, "Восстановить");
    assert!(s.app.rows.is_empty());
    s.app.select_filter(Filter::All);
    assert_eq!(s.app.rows.len(), 2);
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn right_click_on_selected_rows_confirms_the_batch_only_on_those_rows() {
    let mut s = notes();
    insert_note(&mut s, "Третья", vec![]);
    let ids: Vec<_> = s.app.rows.iter().map(|row| row.id).collect();
    s.app.selection = Some(ids[..2].iter().copied().collect());
    choose(&mut s, ids[1], "В корзину");
    assert!(
        matches!(s.app.confirm.take(), Some(Confirm::Delete(batch, false)) if batch == ids[..2])
    );
    choose(&mut s, ids[2], "В корзину");
    assert!(matches!(s.app.confirm.take(), Some(Confirm::Delete(one, false)) if one == [ids[2]]));
}

#[test]
fn right_clicking_another_row_finishes_inline_edits_before_archiving() {
    let mut s = notes();
    let original = &s.app.rows[s.app.selected];
    let (open, text) = (original.id, original.body.clone());
    let other = s.app.rows[1 - s.app.selected].id;
    s.app.navigate(Page::Detail);
    s.app.begin_at(&s.ctx, text.chars().count());
    s.frame(RawInput::default());
    s.event(Event::Text(" Правка".into()));
    choose(&mut s, other, "В архив");
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].id, open);
    assert_eq!(s.app.rows[0].body, format!("{text} Правка"));
}

#[test]
fn conversion_from_menu_uses_the_full_clicked_row_and_keeps_the_other_note_open() {
    let mut s = Session::new();
    let long = format!("# Выгрузка\n\n{}\n#проверка", "привет".repeat(1400));
    insert_note(&mut s, &long, vec!["Проект".into()]);
    let id = s.app.rows[0].id;
    insert_note(&mut s, "Открыта", vec![]);
    s.app.open_notes();
    resize_main_window(&mut s, 1190., 870.);
    let open = s.app.rows[s.app.selected].id;
    assert_ne!(open, id);
    choose(&mut s, id, "Преобразовать в сниппет");
    assert_eq!(s.app.rows[s.app.selected].id, open);
    let snippet = s.app.db.lock().unwrap().editor_entry(id).unwrap();
    assert_eq!(snippet.syntax.as_deref(), Some("auto"));
    assert_eq!(snippet.snippet_title, "Выгрузка");
    assert_eq!(snippet.body, long.split_once("\n\n").unwrap().1);
    assert_eq!(snippet.tags, ["Проект", "проверка", "snippets"]);
    s.app.undo_action();
    let original = s.app.db.lock().unwrap().editor_entry(id).unwrap();
    assert_eq!(original.body, long);
    assert_eq!(original.manual_tags(), ["Проект"]);
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}

#[test]
fn other_actions_converts_the_open_entry_from_every_type_and_refreshes_the_reader() {
    use stash::store::links::Target;
    let mut s = Session::new();
    insert_note(&mut s, "Проверить\nПодробности", vec!["проект".into()]);
    let id = s.app.rows[0].id;
    resize_main_window(&mut s, 1240., 850.);
    s.app.navigate(Page::Detail);
    for (action, target) in [
        ("Преобразовать в задачу", Target::Task(id, 2)),
        ("Преобразовать в сниппет", Target::Snippet(id)),
        ("Преобразовать в заметку", Target::Note(id)),
    ] {
        finish_sidebar_animation(&mut s);
        let dots = if s.app.page == Page::Tasks {
            s.frame(RawInput::default())
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t)
                        if t.galley.text() == egui_phosphor::regular::DOTS_THREE =>
                    {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .max_by(|a, b| a.y.total_cmp(&b.y))
                .expect("task menu")
        } else {
            label_pos(&mut s, egui_phosphor::regular::DOTS_THREE, 510.)
        };
        click(&mut s, dots, egui::PointerButton::Primary);
        click_label(&mut s, action);
        s.frame(RawInput::default());
        assert_eq!(s.app.current_target(), Some(target), "{:?}", s.app.errors);
        assert!(!s.ctx.memory(|m| m.any_popup_open()));
    }
    let entry = &s.app.rows[s.app.selected];
    assert_eq!(entry.body, "Проверить\nПодробности");
    assert_eq!(entry.tags, ["проект"]);
    assert!(s.app.tasks.for_entry(id).is_empty());
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}
