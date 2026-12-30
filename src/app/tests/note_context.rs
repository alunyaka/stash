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
