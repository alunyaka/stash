use super::*;

#[test]
fn insertion_uses_unicode_caret_and_keeps_the_rest_of_the_note() {
    let ctx = Context::default();
    let id = Id::new("draft");
    let mut draft = Draft {
        body: "До🙂После".into(),
        ..Draft::default()
    };
    let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(3))));
    state.store(&ctx, id);
    insert_inline(
        &ctx,
        id,
        &mut draft,
        vec![
            Incoming::File("private/тест [2] #tag.log".into()),
            Incoming::Png(vec![1]),
        ],
    )
    .unwrap();
    assert!(draft.body.starts_with("До🙂\n\n"));
    assert!(draft.body.ends_with("\n\nПосле"));
    assert!(!draft.body.contains("private"));
    assert!(stash::tags::inline(&draft.body).is_empty());
    assert_eq!(draft.files.len(), 2);
    assert_eq!(draft.inline.len(), 2);
    assert_ne!(draft.inline[0].1, draft.inline[1].1);
    let placed = cards(&ctx, &draft.body, &draft.inline);
    assert_eq!(placed.len(), 2);
    assert!(draft.body[placed[0].bytes.clone()].starts_with(r"[тест \[2\] \#tag.log](stash-file:"));
    assert!(draft.body[placed[1].bytes.clone()].starts_with("![Снимок-2.png](stash-file:"));
    let cursor = || {
        TextEdit::load_state(&ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap()
            .primary
            .index
    };
    assert_eq!(cursor(), draft.body.chars().count() - 5);
    assert!(!has_footer(&ctx, &draft));

    // Removing the first file keeps the visual position of the other file
    // and the caret in the paragraph that follows.
    let second = draft.inline[1].1.clone();
    let mut previews = thumbnails::Previews::default();
    remove(&ctx, id, &mut draft, 0, &mut previews);
    assert_eq!(cursor(), draft.body.chars().count() - 5);
    assert_eq!(draft.inline, [(0, second)]);
    assert!(!has_footer(&ctx, &draft));
    assert!(!draft.body.contains("тест"));
    let span = cards(&ctx, &draft.body, &draft.inline)[0].bytes.clone();
    draft.body.replace_range(span, "");
    assert!(has_footer(&ctx, &draft));
    assert_eq!(draft.files.len(), 1);
    remove(&ctx, id, &mut draft, 0, &mut previews);
    assert!(draft.inline.is_empty());
    assert!(draft.files.is_empty());
}

#[test]
fn text_free_captures_stay_in_files_and_legacy_attachments_remain_accessible() {
    let ctx = Context::default();
    let id = Id::new("draft");
    let mut draft = Draft::default();
    insert_inline(&ctx, id, &mut draft, vec![Incoming::Png(vec![0])]).unwrap();
    assert!(draft.body.is_empty() && draft.inline.is_empty() && has_footer(&ctx, &draft));
    assert_eq!(unplaced(&ctx, &draft, &[], false), (vec![0], false));
    assert_eq!(unplaced(&ctx, &draft, &[], true), (vec![], true));
    draft.body.push_str("Обычная заметка");
    insert_inline(&ctx, id, &mut draft, vec![Incoming::File("one.log".into())]).unwrap();
    assert_eq!(placed(&ctx, &draft), HashSet::from([1]));
    assert_eq!(unplaced(&ctx, &draft, &[], false), (vec![0], false));
    assert!(has_footer(&ctx, &draft));
    remove(
        &ctx,
        id,
        &mut draft,
        0,
        &mut thumbnails::Previews::default(),
    );
    assert!(!has_footer(&ctx, &draft));
    assert_eq!(placed(&ctx, &draft), HashSet::from([0]));
}

#[test]
fn editor_shows_local_cards_in_reserved_rows_without_rewriting_source() {
    let ctx = Context::default();
    crate::ui::setup(&ctx);
    let id = Id::new("draft");
    let mut draft = Draft {
        body: "До".into(),
        ..Default::default()
    };
    insert_inline(
        &ctx,
        id,
        &mut draft,
        vec![Incoming::File("данные.log".into()), Incoming::Png(vec![1])],
    )
    .unwrap();
    draft.body.push_str("После");
    let body = draft.body.clone();
    let mut previews = thumbnails::Previews::default();
    let output = ctx.run(Default::default(), |ctx| {
        CentralPanel::default().show(ctx, |ui| {
            editor(
                ui,
                id,
                &mut draft,
                None,
                &mut previews,
                &[],
                suggest::Body {
                    height: 400.,
                    font: FontId::proportional(16.),
                    hint: "",
                    previous: None,
                    auto: false,
                },
            );
        });
    });
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    let note = labels.iter().find(|s| s.galley.text() == body).unwrap();
    let log = labels
        .iter()
        .find(|s| s.galley.text() == "данные.log")
        .unwrap();
    let screenshot = labels
        .iter()
        .find(|s| s.galley.text() == "Снимок-2.png")
        .unwrap();
    let [first, _, file, _, image, _, last] = note.galley.rows.as_slice() else {
        panic!("Invalid row count")
    };
    assert!(file.rect.height() >= 51. && image.rect.height() >= 95.);
    assert!(note.pos.y + first.rect.bottom() < log.pos.y);
    assert!(log.pos.y < screenshot.pos.y);
    assert!(screenshot.pos.y < note.pos.y + last.rect.top());
    assert_eq!(draft.body, body);
}

#[test]
fn backspace_at_a_card_removes_whole_placement_without_losing_the_file() {
    let ctx = Context::default();
    crate::ui::setup(&ctx);
    let id = Id::new("draft");
    let mut draft = Draft {
        body: "До\n\nПосле".into(),
        ..Default::default()
    };
    let move_cursor = |index| {
        let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(index))));
        state.store(&ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
    };
    move_cursor(2);
    insert_inline(
        &ctx,
        id,
        &mut draft,
        vec![Incoming::File("файл.log".into())],
    )
    .unwrap();
    let card = cards(&ctx, &draft.body, &draft.inline);
    assert_eq!(&draft.body[card[0].bytes.end..], "\n\nПосле");
    let mut previews = thumbnails::Previews::default();
    let mut draw = |draft: &mut Draft, events| {
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    editor(
                        ui,
                        id,
                        draft,
                        None,
                        &mut previews,
                        &[],
                        suggest::Body {
                            height: 220.,
                            font: FontId::proportional(16.),
                            hint: "",
                            previous: None,
                            auto: false,
                        },
                    );
                });
            },
        );
    };
    draw(&mut draft, vec![]);
    move_cursor(card[0].chars.end);
    draw(
        &mut draft,
        vec![Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(draft.body.trim().replace('\n', ""), "ДоПосле");
    assert!(has_footer(&ctx, &draft));
    assert_eq!(draft.files.len(), 1);
    assert_eq!(unplaced(&ctx, &draft, &[], false), (vec![], true));
}

#[test]
fn examples_in_code_remain_literal_and_receive_no_attachment_urls() {
    let ctx = Context::default();
    let id = Id::new("draft");
    let body = "~~~python\nprint('ok')\n~~~";
    let mut draft = Draft {
        body: body.into(),
        ..Default::default()
    };
    let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(13))));
    state.store(&ctx, id);
    insert_inline(&ctx, id, &mut draft, vec![Incoming::Png(vec![0])]).unwrap();
    assert_eq!(draft.body, body);
    assert!(draft.inline.is_empty());
    assert!(has_footer(&ctx, &draft));
}
