use super::*;

fn review(s: &mut Session) {
    s.app.select_filter(Filter::Untagged);
    s.frame(RawInput::default());
    s.key(CTRL, Key::R);
    assert!(s.app.reviewing());
}

#[test]
fn assign_repeat_undo_and_edit_search_safely() {
    let mut s = Session::new();
    for body in ["old", "middle", "new"] {
        insert_note(&mut s, body, vec![]);
    }
    review(&mut s);
    s.key(Modifiers::NONE, Key::T);
    assert!(s.app.review.dialog.is_some());
    s.event(Event::Text("#code/rust #logs".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(s.app.rows[s.app.selected].body, "middle");
    s.key(Modifiers::NONE, Key::R);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(
        s.app.db.lock().unwrap().search("middle", false, 1).unwrap()[0].tags,
        ["code/rust", "logs"]
    );
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.rows[s.app.selected].body, "middle");
    s.key(CTRL, Key::F);
    s.key(Modifiers::NONE, Key::A);
    s.event(Event::Text("old".into()));
    assert_eq!(s.app.query, "old");
    assert_eq!(s.app.rows.len(), 1);
    s.app.select_filter(Filter::Notes);
    assert!(!s.app.review.enabled);
}

#[test]
fn task_and_snippet_preserve_text_and_file() {
    let mut s = Session::new();
    let body = "# завтра в 10:00 звонок\r\nСохранить подробности";
    let path = s.dir.path().join("input.log");
    std::fs::write(&path, "test").unwrap();
    insert_note(&mut s, "fn main() {}", vec![]);
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: body.into(),
            files: vec![Incoming::File(path)],
            ..Default::default()
        })
        .unwrap();
    review(&mut s);
    s.key(Modifiers::NONE, Key::D);
    s.key(Modifiers::NONE, Key::Enter);
    let task = s
        .app
        .db
        .lock()
        .unwrap()
        .search("звонок", false, 5)
        .unwrap()
        .remove(0);
    assert_eq!(task.id, id);
    assert!(task.body.ends_with("\r\nСохранить подробности"));
    assert_eq!(task.files.len(), 1);
    let t = crate::store::tasks::parse(id, &task.body, &[]);
    assert_eq!(t.len(), 1);
    assert!(t[0].due.is_some() && t[0].time.is_some());
    assert_eq!(s.app.rows[s.app.selected].body, "fn main() {}");
    s.key(Modifiers::NONE, Key::S);
    s.app.review.dialog.as_mut().unwrap().syntax = "rust";
    s.key(Modifiers::NONE, Key::Enter);
    // The standalone task moved out of the notebook. The snippet still
    // needs a user tag because its type alone does not count.
    assert_eq!(s.app.rows.len(), 1);
    assert_ne!(s.app.rows[s.app.selected].id, id);
    assert!(s.app.tasks.first_for_entry(id).is_some());
    let code = s
        .app
        .db
        .lock()
        .unwrap()
        .search_filtered("", Filter::Snippets, 2, true)
        .unwrap()
        .remove(0);
    assert_eq!(code.syntax.as_deref(), Some("rust"));
    assert_eq!(code.body, "fn main() {}");
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.rows.len(), 1);
    assert!(s.app.rows.iter().all(|row| row.syntax.is_none()));
}

#[test]
fn merge_copies_files_archives_sources_and_undo_restores_both() {
    let mut s = Session::new();
    let file = s.dir.path().join("test.log");
    for i in 1..=2 {
        let body = format!("row{i} {}", "я".repeat(3000));
        std::fs::write(&file, format!("text-{i}")).unwrap();
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                body,
                files: vec![Incoming::File(file.clone())],
                starred: i == 1,
                ..Default::default()
            })
            .unwrap();
    }
    review(&mut s);
    s.app.click_note(1, Modifiers::SHIFT);
    s.key(Modifiers::NONE, Key::M);
    s.key(Modifiers::NONE, Key::Enter);
    s.finish_import();
    assert_eq!(s.app.rows.len(), 1);
    let merged = &s.app.rows[0];
    assert!(merged.starred);
    assert!(merged.body.contains(&format!(
        "row2 {}\n\n---\n\nrow1 {}",
        "я".repeat(3000),
        "я".repeat(3000)
    )));
    assert_eq!(merged.files.len(), 2);
    assert_eq!(
        std::fs::read_to_string(&merged.files[0].path).unwrap(),
        "text-2"
    );
    assert_eq!(
        std::fs::read_to_string(&merged.files[1].path).unwrap(),
        "text-1"
    );
    assert_eq!(
        s.app
            .db
            .lock()
            .unwrap()
            .search_filtered("", Filter::Archive, 5, true)
            .unwrap()
            .len(),
        2
    );
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(
        s.app
            .db
            .lock()
            .unwrap()
            .search_filtered("", Filter::Trash, 5, true)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_stale_source_cancels_the_entire_batch() {
    let mut s = Session::new();
    for body in ["a", "b"] {
        insert_note(&mut s, body, vec![]);
    }
    review(&mut s);
    let ids = s.app.rows.iter().map(|e| e.id).collect::<Vec<_>>();
    let mut db = s.app.db.lock().unwrap();
    let staged = db
        .plan_merge(&ids, "combined", vec![])
        .unwrap()
        .stage(&false.into())
        .unwrap();
    db.set_tags(ids[1], &["already".into()]).unwrap();
    assert!(staged.commit(&mut db, None).is_err());
    assert!(db.tag_untagged(&ids, &["new".into()]).is_err());
    assert_eq!(
        db.search_filtered("", Filter::Untagged, 5, true)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(db.search("", false, 5).unwrap().len(), 2);
}

#[test]
fn completion_does_not_submit_and_holding_archive_does_not_skip_entries() {
    let mut s = Session::new();
    insert_note(&mut s, "tagged", vec!["work/meeting".into()]);
    for body in ["old", "new"] {
        insert_note(&mut s, body, vec![]);
    }
    review(&mut s);
    s.key(Modifiers::NONE, Key::T);
    s.event(Event::Text("#work/mee".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s
        .app
        .review
        .dialog
        .as_ref()
        .unwrap()
        .tags
        .contains("work/meeting"));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.rows.len(), 1);
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.rows.len(), 2);
    let hold = Event::Key {
        key: Key::A,
        physical_key: Some(Key::A),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    s.event(hold.clone());
    s.event(hold);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, "old");
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.rows[s.app.selected].body, "new");
    s.key(Modifiers::NONE, Key::Delete);
    assert!(matches!(s.app.confirm, Some(Confirm::Delete(_, false))));
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.reviewing() && s.app.confirm.is_none());
}

#[test]
fn narrow_toolbar_wraps_actions_without_displacing_the_reader() {
    let mut s = Session::new();
    insert_note(&mut s, "Reader", vec![]);
    review(&mut s);
    for width in [1110., 800., 1500.] {
        let frame = || RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 690.),
            )),
            ..Default::default()
        };
        s.frame(frame());
        let output = s.frame(frame());
        let labels = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains(" · ") => Some(t),
                _ => None,
            })
            .collect::<Vec<_>>();
        for label in [
            "Теги · T",
            "Повторить · R",
            "Задача · D",
            "Сниппет · S",
            "Объединить · M",
            "Архив · A",
            "Корзина · Del",
        ] {
            let item = labels
                .iter()
                .find(|t| t.galley.text() == label)
                .unwrap_or_else(|| panic!("missing {label} at {width}"));
            assert!(
                item.pos.y < 130. && item.pos.x + item.galley.size().x < width,
                "{label} at {:?}, width {width}",
                item.pos
            );
        }
    }
}
