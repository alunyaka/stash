use super::*;
use egui::PointerButton::Primary;

fn settle(s: &mut Session) {
    let now = Instant::now() + Duration::from_secs(1);
    s.app.autosave(&s.ctx, now);
    s.app.poll_live(&s.ctx, now);
    let limit = Instant::now() + Duration::from_secs(5);
    while s.app.live.status() == "Сохранение…" {
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(3));
        s.frame(RawInput::default());
    }
}

fn opened() -> Session {
    let mut s = Session::new();
    insert_note(&mut s, "Соседняя", vec![]);
    insert_note(&mut s, "## Шапка\n\nНачало **строки**", vec![]);
    resize_main_window(&mut s, 1180., 720.);
    click_card(&mut s, 0, "open", Modifiers::NONE);
    s.frame(RawInput::default());
    s
}

#[test]
fn typing_on_open_writes_the_same_note_and_navigation_flushes_the_last_key() {
    let mut s = opened();
    let id = s.app.rows[0].id;
    s.event(Event::Text(" #проект".into()));
    assert!(s.app.editing());
    assert!(s.app.active_draft().body.ends_with(" #проект"));
    assert!(s.app.rows[0].tags.is_empty());
    assert!(s
        .frame(RawInput::default())
        .shapes
        .iter()
        .any(|item| matches!(&item.shape,egui::Shape::Text(t) if t.galley.text()=="#проект")));
    settle(&mut s);
    assert_eq!(s.app.rows[0].tags, ["проект"], "{:?}", s.app.errors);
    s.event(Event::Text("/один ".into()));
    settle(&mut s);
    assert_eq!(s.app.rows[0].tags, ["проект/один"]);
    assert_eq!(s.app.db.lock().unwrap().versions(id).unwrap().len(), 1);
    s.event(Event::Text("!".into()));
    click_card(&mut s, 1, "open", Modifiers::NONE);
    assert!(!s.app.editing());
    assert_eq!(s.app.rows[s.app.selected].body, "Соседняя");
    let db = s.app.db.lock().unwrap();
    assert!(db.editor_entry(id).unwrap().body.ends_with("один !"));
    assert!(db.checkpoint_text(id).unwrap().is_none());
}

#[test]
fn clicking_rendered_markdown_places_a_unicode_caret_at_the_source_position() {
    let mut s = opened();
    let out = s.frame(RawInput::default());
    let text = out
        .shapes
        .into_iter()
        .find_map(|item| match item.shape {
            egui::Shape::Text(t) if t.galley.text() == "Начало строки" && t.pos.x > 500. => {
                Some(t)
            }
            _ => None,
        })
        .unwrap();
    let pos = text.pos + egui::vec2(text.galley.rows[0].glyphs[10].pos.x + 0.1, 9.);
    click(&mut s, pos, Primary);
    assert!(s.app.editing());
    s.event(Event::Text("!".into()));
    assert_eq!(s.app.active_draft().body, "## Шапка\n\nНачало **стр!оки**");
}

#[test]
fn pause_in_a_new_note_preserves_focus_and_undo_and_never_duplicates_the_entry() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("Тест".into()));
    s.key(Modifiers::NONE, Key::ArrowLeft);
    settle(&mut s);
    assert_eq!(s.app.rows.len(), 1, "{:?}", s.app.errors);
    let id = s.app.rows[0].id;
    assert!(s.ctx.memory(|m| m.has_focus(egui::Id::new("edit-body"))));
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .checkpoint_text(0)
        .unwrap()
        .is_none());
    s.event(Event::Text("!".into()));
    settle(&mut s);
    assert_eq!(s.app.rows[0].body, "Тес!т");
    s.key(CTRL, Key::Z);
    assert_ne!(s.app.active_draft().body, "Тес!т");
    s.event(Event::Text("дальше".into()));
    s.key(CTRL, Key::S);
    assert!(s.app.editing());
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].id, id);
    assert!(s.app.rows[0].body.contains("дальше"));
    s.key(CTRL, Key::N);
    assert!(!s.app.editing() && s.app.page == Page::Compose && !s.app.has_draft());
}

#[test]
fn failed_autosave_does_not_overwrite_a_concurrent_append_or_drop_the_buffer() {
    let mut s = opened();
    let id = s.app.rows[0].id;
    s.event(Event::Text(" локально".into()));
    s.app
        .db
        .lock()
        .unwrap()
        .update_checked(
            &s.app.rows[0],
            &Draft {
                body: "Другая правка".into(),
                ..Default::default()
            },
        )
        .unwrap();
    settle(&mut s);
    assert!(s.app.lock_editor_navigation());
    assert!(s.app.active_draft().body.ends_with(" локально"));
    let db = s.app.db.lock().unwrap();
    assert_eq!(db.editor_entry(id).unwrap().body, "Другая правка");
    assert!(db
        .checkpoint_text(id)
        .unwrap()
        .unwrap()
        .0
        .body
        .ends_with(" локально"));
}

#[test]
fn attachment_saved_at_caret_stays_in_place_on_subsequent_text_edits() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("до после".into()));
    for _ in 0..6 {
        s.key(Modifiers::NONE, Key::ArrowLeft);
    }
    let path = s.dir.path().join("test.log");
    std::fs::write(&path, "данные").unwrap();
    s.app.receive_files(&s.ctx, vec![Incoming::File(path)]);
    s.frame(RawInput::default());
    settle(&mut s);
    assert_eq!(s.app.rows.len(), 1, "{:?}", s.app.errors);
    let row = &s.app.rows[0];
    assert!(
        row.body.starts_with("до\n\n[") && row.body.ends_with(" после"),
        "{}",
        row.body
    );
    let id = row.id;
    let bound = s.app.db.lock().unwrap().article_images(id).unwrap();
    assert_eq!(bound.len(), 1);
    assert!(row.body.contains(&format!("stash-file:{}", bound[0].1)));
    s.event(Event::Text("Добавлено".into()));
    settle(&mut s);
    assert_eq!(s.app.rows[0].files.len(), 1);
    assert_eq!(s.app.db.lock().unwrap().article_images(id).unwrap(), bound);
    assert!(s.app.rows[0].body.contains("Добавлено"));
}

#[test]
fn clicking_a_formatted_duplicate_uses_the_clicked_paragraph() {
    for (paragraph, expected) in [
        (0, "**Привет** м!ир\n\nПривет мир"),
        (1, "**Привет** мир\n\nПривет м!ир"),
    ] {
        let mut s = Session::new();
        insert_note(&mut s, "**Привет** мир\n\nПривет мир", vec![]);
        resize_main_window(&mut s, 1180., 720.);
        click_card(&mut s, 0, "open", Modifiers::NONE);
        let out = s.frame(RawInput::default());
        let label = out
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.galley.text() == "Привет мир" && t.pos.x > 500. => {
                    Some(t)
                }
                _ => None,
            })
            .nth(paragraph)
            .unwrap();
        let pos = label.pos + egui::vec2(label.galley.rows[0].glyphs[8].pos.x + 0.1, 9.);
        click(&mut s, pos, Primary);
        s.event(Event::Text("!".into()));
        assert_eq!(s.app.active_draft().body, expected);
    }
}

#[test]
fn double_click_in_the_reader_selects_the_same_word_after_entering_the_editor() {
    let mut s = opened();
    let out = s.frame(RawInput {
        time: Some(s.ctx.input(|i| i.time) + 1.),
        ..Default::default()
    });
    let label = out
        .shapes
        .iter()
        .find_map(|item| match &item.shape {
            egui::Shape::Text(t) if t.galley.text() == "Начало строки" && t.pos.x > 500. => {
                Some(t)
            }
            _ => None,
        })
        .unwrap();
    let pos = label.pos + egui::vec2(label.galley.rows[0].glyphs[10].pos.x + 0.1, 9.);
    click(&mut s, pos, Primary);
    click(&mut s, pos, Primary);
    s.event(Event::Text("!".into()));
    assert_eq!(s.app.active_draft().body, "## Шапка\n\nНачало **!**");
}

#[test]
fn deep_in_a_long_note_clicking_keeps_the_row_visible_and_typing_reveals_the_end() {
    use egui::TextBuffer;
    for keyboard in [false, true] {
        let mut s = Session::new();
        let body = (0..130)
            .map(|n| format!("Абзац {n}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        insert_note(&mut s, &body, vec![]);
        resize_main_window(&mut s, 1180., 720.);
        click_card(&mut s, 0, "open", Modifiers::NONE);
        let target = if keyboard {
            s.event(Event::Text("!".into()));
            None
        } else {
            s.event(Event::PointerMoved(egui::pos2(840., 320.)));
            s.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -2300.),
                modifiers: Modifiers::NONE,
            });
            for _ in 0..55 {
                s.frame(RawInput::default());
            }
            let out = s.frame(RawInput::default());
            let label = out
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Text(t)
                        if t.pos.x > 500.
                            && (250.0..330.).contains(&t.pos.y)
                            && t.galley.text().starts_with("Абзац ") =>
                    {
                        Some(t)
                    }
                    _ => None,
                })
                .unwrap();
            let pos = label.pos + egui::vec2(label.galley.rows[0].glyphs[3].pos.x + 0.1, 9.);
            click(&mut s, pos, Primary);
            Some((pos, label.galley.text().to_owned()))
        };
        let out = s.frame(RawInput::default());
        let text = s.app.active_draft().body.as_str();
        let (label, clip) = out
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some((t, item.clip_rect)),
                _ => None,
            })
            .unwrap();
        let range = egui::TextEdit::load_state(&s.ctx, egui::Id::new("edit-body"))
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        let caret = label.pos
            + label
                .galley
                .pos_from_cursor(&label.galley.from_ccursor(range.primary))
                .center()
                .to_vec2();
        assert!(
            clip.contains(caret),
            "caret {caret:?}, clip {clip:?}, keyboard {keyboard}"
        );
        if let Some((position, line)) = target {
            assert!(
                (position.y - caret.y).abs() < 14.,
                "pointer {position:?}, caret {caret:?}"
            );
            assert!(text
                .char_range(range.primary.index - 3..range.primary.index - 3 + line.chars().count())
                .starts_with(&line));
        } else {
            assert_eq!(text, format!("{body}!"));
        }
    }
}

#[test]
fn normal_window_close_flushes_text_even_before_the_first_pause() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("До закрытия".into()));
    let mut close = RawInput::default();
    close
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    s.frame(close);
    assert!(s.app.confirm.is_none());
    let db = s.app.db.lock().unwrap();
    assert_eq!(
        db.search("закрытия", false, 2).unwrap()[0].body,
        "До закрытия"
    );
    assert!(db.checkpoint_text(0).unwrap().is_none());
}

#[test]
fn a_duplicate_hidden_inside_a_fold_cannot_steal_the_caret() {
    let mut s = Session::new();
    let body = "# Раздел\n\nПовтор\n\n# Повтор";
    insert_note(&mut s, body, vec![]);
    let id = egui::Id::new(("markdown-section", s.app.rows[0].id, 0_usize, "Раздел"));
    s.ctx.data_mut(|d| d.insert_temp(id, true));
    resize_main_window(&mut s, 1180., 720.);
    let output = s.frame(RawInput::default());
    let labels = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == "Повтор" && t.pos.x > 500. => Some(t),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(labels.len(), 1);
    let label = labels[0];
    let pos = label.pos + egui::vec2(label.galley.rows[0].glyphs[3].pos.x + 0.1, 9.);
    click(&mut s, pos, Primary);
    s.event(Event::Text("!".into()));
    assert_eq!(s.app.active_draft().body, "# Раздел\n\nПовтор\n\n# Пов!тор");
}

#[test]
fn history_button_works_from_the_top_while_writing() {
    let mut s = opened();
    s.event(Event::Text("!".into()));
    let pos = label_pos(&mut s, egui_phosphor::regular::DOTS_THREE, 510.);
    assert!(pos.y < 60.);
    click(&mut s, pos, Primary);
    click_label(&mut s, "История изменений");
    assert!(s.app.history.is_some());
    assert!(s.app.rows[0].body.ends_with('!'));
}

#[test]
fn inline_images_keep_aspect_and_resize_in_the_live_editor() {
    use egui::{vec2, Id};
    let mut s = Session::new();
    resize_main_window(&mut s, 1440., 1050.);
    s.key(CTRL, Key::N);
    s.event(Event::Text("До🙂После".into()));
    for _ in 0..5 {
        s.key(Modifiers::NONE, Key::ArrowLeft);
    }
    let photo = s.dir.path().join("Снимок.jpg");
    image::RgbImage::new(360, 180).save(&photo).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(180, 270)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    s.app.receive_files(
        &s.ctx,
        vec![Incoming::File(photo), Incoming::Png(png.into_inner())],
    );
    s.event(Event::Text("Правка ".into()));
    assert!(s.app.active_draft().body.starts_with("До🙂\n\n!["));
    assert!(s.app.active_draft().body.ends_with("Правка После"));
    let ids = s
        .app
        .active_draft()
        .inline
        .iter()
        .map(|(_, key)| Id::new(("draft-image", key, 0usize)))
        .collect::<Vec<_>>();
    settle(&mut s);
    let limit = Instant::now() + Duration::from_secs(8);
    let rect = |s: &Session, id| s.ctx.read_response(id).unwrap().rect;
    let out = loop {
        let out = s.frame(Default::default());
        let rendered = |size| {
            out.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Rect(r) if r.brush.is_some() && r.rect.size() == size)
            })
        };
        // A decoded texture can be drawn one frame before its placeholder
        // is relaid out. Drag the handle only after both hit boxes match.
        if rendered(vec2(360., 180.))
            && rendered(vec2(180., 270.))
            && rect(&s, ids[0]).size() == vec2(360., 180.)
            && rect(&s, ids[1]).size() == vec2(180., 270.)
        {
            let grip = rect(&s, ids[0].with("resize"));
            let settled = s.frame(Default::default());
            if rect(&s, ids[0].with("resize")) == grip {
                break settled;
            }
        }
        assert!(Instant::now() < limit, "{:?}", s.app.errors);
        thread::sleep(Duration::from_millis(3));
    };
    assert!(rect(&s, ids[0]).bottom() < rect(&s, ids[1]).top());
    for name in ["Снимок.jpg", "Снимок-2.png"] {
        assert!(!out
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == name)));
    }
    let before = s.app.active_draft().body.clone();
    let grip = rect(&s, ids[0].with("resize")).center();
    drag_to(&mut s, grip, grip - vec2(110., 55.), false);
    let width = s.app.rows[0].files[0].width_pct.unwrap();
    assert_eq!(
        s.app.edit.as_ref().unwrap().original.files[0].width_pct,
        Some(width)
    );
    let smaller = rect(&s, ids[0]);
    assert!(smaller.width() < 360.);
    assert!((smaller.width() / smaller.height() - 2.).abs() < 0.01);
    click(&mut s, smaller.center(), Primary);
    assert!(s.app.viewer.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.editing());
    assert_eq!(s.app.active_draft().body, before);
    s.frame(Default::default());
    s.app.begin_at(&s.ctx, before.chars().count());
    s.event(Event::Text("!".into()));
    assert!(s.app.active_draft().body.ends_with('!'));
    settle(&mut s);
    let id = s.app.rows[0].id;
    let row = s.app.db.lock().unwrap().editor_entry(id).unwrap();
    assert_eq!(row.body, format!("{before}!"), "{:?}", s.app.errors);
    assert_eq!(row.files[0].width_pct, Some(width));
    assert_eq!(row.files[1].width_pct, None);
    s.app.leave_editor(&s.ctx);
    s.app.begin_at(&s.ctx, 0);
    s.frame(Default::default());
    assert_eq!(rect(&s, ids[0]).size(), smaller.size());
    let remove = rect(&s, ids[1].with("remove")).center();
    click(&mut s, remove, Primary);
    settle(&mut s);
    assert_eq!(s.app.rows[0].files.len(), 1);
    assert_eq!(s.app.rows[0].files[0].width_pct, Some(width));
}
