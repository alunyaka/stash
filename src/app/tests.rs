mod article;
mod live_notes;
mod note_context;
mod sources;
mod task_properties;
mod triage;
use super::*;
use eframe::{
    egui::{Event, FullOutput, RawInput, ViewportId},
    App as _,
};

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

// Feed native input events through the real update loop without a window or tray.
struct Session {
    app: App,
    ctx: Context,
    dir: tempfile::TempDir,
}

impl Session {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = App::new(
            &cc,
            Store::open(dir.path()).unwrap(),
            Location::new(dir.path()).unwrap(),
        );
        let mut session = Self { app, ctx, dir };
        session.frame(RawInput::default());
        session
    }

    fn frame(&mut self, input: RawInput) -> FullOutput {
        self.ctx.run(input, |ctx| {
            self.app.update(ctx, &mut eframe::Frame::_new_kittest())
        })
    }

    fn finish_import(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.app.importing() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
            self.frame(RawInput::default());
        }
    }

    fn event(&mut self, event: Event) -> FullOutput {
        self.frame(RawInput {
            events: vec![event],
            ..Default::default()
        })
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(RawInput {
            modifiers,
            events: vec![event(true), event(false)],
            ..Default::default()
        });
    }
}

#[test]
fn keyboard_save_resets_draft_and_focuses_search() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    let snippet = "fn main() {\n    run();\n}";
    s.event(Event::Paste(snippet.into()));
    s.app.draft_tags = "#rust, код".into();
    s.app.draft.starred = true;
    s.key(CTRL, Key::Enter);
    assert!(s.app.page == Page::List && !s.app.has_draft());
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, snippet);
    assert_eq!(s.app.rows[0].tags, ["rust", "код"]);
    assert!(s.app.rows[0].starred);
    s.event(Event::Text("main".into()));
    assert_eq!(s.app.query, "main");
}

#[test]
fn failed_attachment_save_can_be_retried_without_losing_text() {
    let mut s = Session::new();
    let path = s.dir.path().join("trace.log");
    s.frame(RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(path.clone()),
            ..Default::default()
        }],
        ..Default::default()
    });
    s.event(Event::Text("Описание".into()));
    s.key(CTRL, Key::Enter);
    s.finish_import();
    assert!(s.app.page == Page::Compose && !s.app.errors.is_empty());
    assert!(s.app.rows.is_empty());
    assert_eq!(s.app.draft.body, "Описание");
    assert_eq!(s.app.draft.files.len(), 1);
    std::fs::write(path, "timeout").unwrap();
    s.key(CTRL, Key::Enter);
    s.finish_import();
    assert_eq!(s.app.rows[0].files.len(), 1);
    assert!(s.app.errors.is_empty());
    assert!(!s.app.has_draft());
}

#[test]
fn pending_import_blocks_move_duplicate_save_and_close_and_can_be_cancelled() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.app.draft.body = "завтра в 10:00 звонок".into();
    s.app.draft.files = vec![Incoming::Png(vec![9, 8, 7])];
    s.app.save(&s.ctx);
    assert!(s.app.moving() && s.app.modal_open());
    s.app.save(&s.ctx);
    let dest = tempfile::tempdir().unwrap();
    s.app.settings.destination = Some(dest.path().to_owned());
    s.app.start_move();
    assert!(s.app.move_job.is_none());
    assert!(s
        .app
        .db
        .try_lock()
        .unwrap()
        .search("", false, 1)
        .unwrap()
        .is_empty());
    let mut raw = RawInput::default();
    raw.viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    raw.events.push(Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    let out = s.frame(raw);
    assert!(out.viewport_output[&ViewportId::ROOT]
        .commands
        .contains(&ViewportCommand::CancelClose));
    s.finish_import();
    assert!(!s.app.moving() && !s.app.modal_open());
    assert_eq!(s.app.draft.body, "завтра в 10:00 звонок");
    assert!(matches!(&s.app.draft.files[..], [Incoming::Png(bytes)] if bytes==&[9,8,7]));
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .search("", false, 1)
        .unwrap()
        .is_empty());
    assert_eq!(
        s.dir.path().join("attachments").read_dir().unwrap().count(),
        0
    );
    s.app.save(&s.ctx);
    s.finish_import();
    assert_eq!(s.app.catalog.count, 1);
    assert_eq!(s.app.catalog.files, 1);
}

#[test]
fn failed_publish_keeps_both_the_original_text_and_the_screenshot_in_the_editor() {
    let mut s = Session::new();
    s.app.draft.body = "Исходная".into();
    s.app.save(&s.ctx);
    let id = s.app.rows[0].id;
    s.key(CTRL, Key::E);
    s.app.active_draft().body = "завтра в 18:00 встреча".into();
    s.app.active_draft().files.push(Incoming::Png(vec![4, 5]));
    s.app.save(&s.ctx);
    assert!(s.app.importing());
    s.app
        .db
        .try_lock()
        .unwrap()
        .append_quick(
            id,
            &Draft {
                body: "Дополнение".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.finish_import();
    assert!(s.app.editing());
    assert_eq!(s.app.active_draft().body, "завтра в 18:00 встреча");
    assert!(matches!(&s.app.active_draft().files[..], [Incoming::Png(bytes)] if bytes==&[4,5]));
    let entry = s
        .app
        .db
        .lock()
        .unwrap()
        .search("", false, 1)
        .unwrap()
        .remove(0);
    assert_eq!(entry.body, "Исходная\nДополнение");
    assert!(entry.files.is_empty());
    assert!(s.app.errors.iter().any(|e| e.contains("изменилась")));
    assert_eq!(
        s.dir.path().join("attachments").read_dir().unwrap().count(),
        0
    );
}

#[test]
fn search_navigate_and_copy_selected_result() {
    let mut s = Session::new();
    for body in ["Ошибка сервера", "Ошибка клиента", "Успех"] {
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                body: body.into(),
                ..Draft::default()
            })
            .unwrap();
    }
    s.app.refresh();
    s.event(Event::Text("ошиб".into()));
    assert_eq!(s.app.rows.len(), 2);
    s.key(Modifiers::NONE, Key::ArrowDown);
    let copied = s.event(Event::Copy);
    assert!(copied
        .platform_output
        .commands
        .contains(&egui::OutputCommand::CopyText("Ошибка сервера".into())));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.page == Page::Detail);
    s.key(CTRL, Key::F);
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.selected, 1);
    assert_eq!(s.app.query, "ошиб");
}

#[test]
fn pending_exit_blocks_shortcuts_and_escape_preserves_draft() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("Не потерять".into()));
    // An unfinished file import still needs a quit confirmation.
    s.app
        .attach(vec![Incoming::File(s.dir.path().join("missing.log"))]);
    let mut close = RawInput::default();
    close
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = s.frame(close);
    assert!(output.viewport_output[&ViewportId::ROOT]
        .commands
        .contains(&ViewportCommand::CancelClose));
    assert!(s.app.confirm == Some(Confirm::Quit));
    s.key(CTRL, Key::Enter);
    assert!(s.app.rows.is_empty());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm.is_none() && s.app.page == Page::Compose);
    assert_eq!(s.app.draft.body, "Не потерять");
}

#[test]
fn paste_and_save_in_same_frame_keeps_the_full_text() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.frame(RawInput {
        modifiers: CTRL,
        events: vec![
            Event::Paste("Лог".into()),
            Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: CTRL,
            },
        ],
        ..Default::default()
    });
    assert_eq!(s.app.rows[0].body, "Лог");
    assert!(s.app.query.is_empty());
}

#[test]
fn refreshing_the_library_preserves_the_open_note_and_main_draft() {
    let mut s = Session::new();
    let entry = Draft {
        body: "# Первый".into(),
        tags: vec!["Работа".into()],
        ..Default::default()
    };
    let first = s.app.db.lock().unwrap().insert(&entry).unwrap();
    s.app.changed();
    s.app.navigate(Page::Detail);
    let second = Draft {
        body: "Вторая".into(),
        tags: vec!["работа".into()],
        starred: true,
        ..Default::default()
    };
    s.app.db.lock().unwrap().insert(&second).unwrap();
    s.app.changed();
    assert_eq!(s.app.rows[s.app.selected].id, first);
    assert_eq!(s.app.catalog.count, 2);
    assert_eq!(s.app.catalog.starred, 1);
    assert_eq!(
        s.app.catalog.tags.iter().filter(|(_, n)| *n != 0).count(),
        1
    );
    assert!(s.app.catalog.tags.contains(&("Работа".into(), 2)));
    s.key(CTRL, Key::N);
    s.event(Event::Text("Отдельный черновик".into()));
    s.app.db.lock().unwrap().insert(&entry).unwrap();
    s.app.changed();
    assert!(s.app.page == Page::Compose);
    assert_eq!(s.app.draft.body, "Отдельный черновик");
}

#[test]
fn settings_cancel_keeps_draft_and_never_starts_a_move() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("Черновик".into()));
    s.app.open_settings();
    let dest = tempfile::tempdir().unwrap();
    s.app.settings.destination = Some(dest.path().to_owned());
    s.frame(RawInput::default());
    s.key(CTRL, Key::Enter);
    assert!(s.app.rows.is_empty());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.settings.open && s.app.settings.destination.is_none());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.settings.open && !s.app.moving());
    assert_eq!(s.app.draft.body, "Черновик");
    assert_eq!(dest.path().read_dir().unwrap().count(), 0);
    assert!(s.app.page == Page::Compose);
}

#[test]
fn background_move_updates_rows_and_preserves_search_selection_and_draft() {
    let mut s = Session::new();
    s.app.draft = Draft {
        body: "Файл отчёта".into(),
        files: vec![Incoming::Png(vec![1, 2, 3])],
        ..Default::default()
    };
    s.app.save(&s.ctx);
    s.finish_import();
    let id = s.app.rows[0].id;
    s.app.query = "фай".into();
    s.app.draft = Draft {
        body: "Черновик".into(),
        files: vec![Incoming::File(s.app.rows[0].files[0].path.clone())],
        ..Default::default()
    };
    s.app.open_settings();
    let dest = tempfile::tempdir().unwrap();
    s.app.settings.destination = Some(dest.path().to_owned());
    s.app.start_move();
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.app.moving() {
        assert!(Instant::now() < deadline);
        s.frame(RawInput::default());
        thread::sleep(Duration::from_millis(5));
    }
    assert!(s.app.settings.error.is_none(), "{:?}", s.app.settings.error);
    assert!(!s.app.settings.open);
    assert_eq!(s.app.storage_path(), dest.path());
    assert_eq!(s.app.rows[s.app.selected].id, id);
    assert_eq!(s.app.query, "фай");
    assert!(s.app.rows[0].files[0].path.starts_with(dest.path()));
    assert_eq!(s.app.draft.body, "Черновик");
    s.app.save(&s.ctx);
    s.finish_import();
    assert_eq!(s.app.catalog.count, 2);
    assert!(s.app.rows[0].files[0].path.is_file());
    assert!(s.app.errors.is_empty());
}

#[test]
fn edit_updates_selected_entry_with_files_and_preserves_new_note_draft() {
    let mut s = Session::new();
    let original = s.dir.path().join("отладка.log");
    std::fs::write(&original, "old log").unwrap();
    s.app.draft = Draft {
        body: "Первая версия".into(),
        files: vec![Incoming::Png(vec![1]), Incoming::File(original.clone())],
        ..Default::default()
    };
    s.app.save(&s.ctx);
    s.finish_import();
    let id = s.app.rows[0].id;
    std::fs::remove_file(original).unwrap();
    s.key(CTRL, Key::N);
    s.event(Event::Text("Независимый черновик".into()));
    s.app.draft_tags = "черновик".into();
    s.app.attach(vec![Incoming::Png(vec![4])]);
    s.key(Modifiers::NONE, Key::Escape);

    s.key(CTRL, Key::E);
    assert!(s.app.editing());
    s.key(CTRL, Key::A);
    s.event(Event::Paste("Новая версия".into()));
    let edit = s.app.edit.as_mut().unwrap();
    assert_eq!(edit.draft.body, "Новая версия");
    edit.draft.files.remove(0);
    edit.draft.starred = true;
    edit.tags = "#работа, rust".into();
    s.app.attach(vec![Incoming::Png(vec![3, 4])]);
    s.key(CTRL, Key::Enter);
    s.finish_import();

    assert!(!s.app.editing(), "{:?}", s.app.errors);
    assert!(s.app.page == Page::Detail);
    assert_eq!(s.app.catalog.count, 1);
    assert_eq!(s.app.rows.len(), 1);
    let after = &s.app.rows[s.app.selected];
    assert_eq!(after.id, id);
    assert_eq!(after.body, "Новая версия");
    assert!(after.starred);
    assert_eq!(after.tags, ["работа", "rust"]);
    assert_eq!(after.files.len(), 2);
    assert_eq!(after.files[0].name, "отладка.log");
    assert_eq!(
        std::fs::read_to_string(&after.files[0].path).unwrap(),
        "old log"
    );
    assert_eq!(std::fs::read(&after.files[1].path).unwrap(), [3, 4]);

    s.key(CTRL, Key::N);
    assert_eq!(s.app.draft.body, "Независимый черновик");
    assert_eq!(s.app.draft_tags, "черновик");
    assert!(matches!(&s.app.draft.files[..], [Incoming::Png(bytes)] if bytes == &[4]));
}

#[test]
fn escape_confirms_changed_edit_and_does_not_leak_undo_into_future_edits() {
    let mut s = Session::new();
    s.app.draft.body = "Исходная".into();
    s.app.save(&s.ctx);
    s.key(CTRL, Key::E);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.editing() && s.app.confirm.is_none());

    s.key(CTRL, Key::E);
    s.event(Event::Text("!".into()));
    let changed = s.app.active_draft().body.clone();
    assert_ne!(changed, "Исходная");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm == Some(Confirm::DiscardEdit));
    s.key(CTRL, Key::Enter);
    assert!(s.app.editing());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.active_draft().body, changed);
    s.key(Modifiers::NONE, Key::Escape);
    s.app.confirm_action(&s.ctx, Confirm::DiscardEdit);
    assert!(!s.app.editing());
    assert_eq!(s.app.rows[0].body, "Исходная");
    s.key(CTRL, Key::E);
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.active_draft().body, "Исходная");
}

#[test]
fn captures_and_navigation_cannot_redirect_an_edit_or_start_a_move() {
    let mut s = Session::new();
    s.app.draft.body = "Запись".into();
    s.app.save(&s.ctx);
    let id = s.app.rows[0].id;
    s.app.query = "запись".into();
    s.key(CTRL, Key::E);
    s.app.active_draft().body = "Запись с изменениями".into();
    s.key(CTRL, Key::F);
    s.key(CTRL, Key::N);
    s.app.open_settings();
    assert!(!s.app.settings.open);
    let target = tempfile::tempdir().unwrap();
    s.app.settings.destination = Some(target.path().to_owned());
    s.app.start_move();
    assert!(!s.app.moving());

    // A tray capture or quick save can arrive while the main editor is open.
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "Новая запись".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    assert!(s.app.editing());
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(s.app.query, "запись");
    assert_eq!(s.app.rows[s.app.selected].id, id);
    assert_eq!(s.app.rows[s.app.selected].body, "Запись с изменениями");
    assert_eq!(s.app.rows[0].body, "Новая запись");
}

#[test]
fn missing_original_keeps_unsaved_edit_without_inserting_a_duplicate() {
    let mut s = Session::new();
    s.app.draft.body = "Запись".into();
    s.app.save(&s.ctx);
    s.key(CTRL, Key::E);
    let id = s.app.rows[0].id;
    s.app.db.lock().unwrap().delete(id).unwrap();
    s.app.rows.clear();
    s.app.active_draft().body = "Пока не сохранено".into();
    s.key(CTRL, Key::Enter);
    assert!(s.app.editing());
    assert!(!s.app.errors.is_empty());
    assert_eq!(s.app.active_draft().body, "Пока не сохранено");
    assert_eq!(s.app.db.lock().unwrap().catalog().unwrap().count, 0);
}

#[test]
fn theme_preview_cancel_and_apply_keep_profile_separate_from_library() {
    let mut s = Session::new();
    let old = s.ctx.style().visuals.panel_fill;
    s.app.draft.body = "Черновик".into();
    s.key(CTRL, Key::Num0);
    assert!(s.app.settings.open);
    s.app.settings.preview = Some(ui::by_id("dracula"));
    s.frame(RawInput::default());
    let dracula = s.ctx.style().visuals.panel_fill;
    assert_ne!(old, dracula);
    assert!(s.app.location.theme_id().is_none());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.settings.open);
    assert_eq!(s.ctx.style().visuals.panel_fill, old);
    assert_eq!(s.app.theme.id, "stash");
    assert!(s.app.location.theme_id().is_none());

    let drive = tempfile::tempdir().unwrap();
    let profile = s.app.location.clone();
    s.app
        .db
        .lock()
        .unwrap()
        .move_to(&profile, drive.path())
        .unwrap();
    s.app.open_settings();
    s.app.settings.preview = Some(ui::by_id("dracula"));
    assert!(s.app.save_theme());
    assert_eq!(s.app.draft.body, "Черновик");
    assert_eq!(profile.resolve().unwrap(), drive.path());
    assert!(!drive.path().join("theme.txt").exists());
    let ctx = Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let reopened = App::new(&cc, Store::open_profile(&profile).unwrap(), profile);
    assert_eq!(reopened.theme.id, "dracula");
    assert_eq!(ctx.style().visuals.panel_fill, dracula);
}

#[test]
fn bad_theme_preferences_never_block_notes_or_claim_to_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("theme.txt")).unwrap();
    let profile = Location::new(dir.path()).unwrap();
    let ctx = Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, Store::open_profile(&profile).unwrap(), profile);
    assert_eq!(app.theme.id, "stash");
    app.open_settings();
    app.settings.preview = Some(ui::by_id("gruvbox-dark"));
    assert!(!app.save_theme());
    assert!(app.settings.error.is_some());
    assert_eq!(app.theme.id, "stash");
    app.draft.body = "Текст".into();
    app.save(&ctx);
    assert_eq!(app.rows[0].body, "Текст");
}

#[test]
fn finder_opens_the_requested_note_and_preserves_new_note_draft() {
    let mut s = Session::new();
    let mut db = s.app.db.lock().unwrap();
    let id = db
        .insert(&Draft {
            body: "Готово #проект".into(),
            ..Draft::default()
        })
        .unwrap();
    db.insert(&Draft {
        body: "В работе #проект".into(),
        ..Draft::default()
    })
    .unwrap();
    drop(db);
    s.app.changed();
    s.key(CTRL, Key::N);
    s.event(Event::Text("Черновик".into()));
    s.app.filter = Filter::Starred;
    s.app.open_result(&s.ctx, "#проект".into(), id);
    assert!(s.app.page == Page::Detail && s.app.filter == Filter::All);
    assert_eq!(s.app.rows[s.app.selected].id, id);
    assert_eq!(s.app.draft.body, "Черновик");
    s.key(CTRL, Key::E);
    let edit = s.app.edit.as_mut().unwrap();
    assert!(edit.tags.is_empty());
    edit.draft.body = "Готово #новый".into();
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(
        s.app.db.lock().unwrap().search("#новый", false, 1).unwrap()[0].id,
        id
    );
}

#[test]
fn a_parent_filter_can_include_or_exclude_descendants_and_reveal_the_child() {
    let mut s = Session::new();
    for body in [
        "Родитель #дом",
        "Список #дом/ремонт #дом/ремонт/покупки",
        "Другое #домик",
    ] {
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                body: body.into(),
                ..Default::default()
            })
            .unwrap();
    }
    s.app.changed();
    s.app.toggle_tag("#дом".into());
    assert!(s.app.filtering_parent() && s.app.include_nested);
    assert_eq!(s.app.rows.len(), 2);
    s.app.include_nested = false;
    s.app.filter_changed();
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, "Родитель #дом");
    s.app.toggle_tag("#ДОМ/ремонт/покупки".into());
    assert!(s.app.expanded_tags.contains("дом"));
    assert!(s.app.expanded_tags.contains("дом/ремонт"));
    assert!(!s.app.filtering_parent());
    assert_eq!(s.app.rows.len(), 1);
    s.app.toggle_tag("#дом/ремонт/покупки".into());
    assert!(s.app.query.is_empty());
    assert_eq!(s.app.rows.len(), 3);
}

#[test]
fn moving_tags_updates_the_active_filter_without_changing_selection_or_drafts() {
    let mut s = Session::new();
    let mut db = s.app.db.lock().unwrap();
    let id = db
        .insert(&Draft {
            body: "Список #Планы/май".into(),
            tags: vec!["важное".into()],
            starred: true,
            ..Default::default()
        })
        .unwrap();
    db.insert(&Draft {
        body: "Ещё один список #Планы/май #важное".into(),
        starred: true,
        ..Default::default()
    })
    .unwrap();
    db.insert(&Draft {
        body: "#Дом/сад".into(),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    s.app.changed();
    s.app.filter = Filter::Starred;
    s.app.query = "спис  #пЛАНЫ/май #важное".into();
    s.app.filter_changed();
    s.app.selected = 1;
    s.app.navigate(Page::Detail);
    s.app.draft.body = "Неотправленная запись #планы".into();
    let plan = s.app.catalog.tag_move("Планы", "Дом/сад").unwrap();
    assert_eq!(
        remap_query("#планы\t#планы/май  планы #планы2", &plan, &s.app.catalog),
        "#Дом/сад/Планы\t#Дом/сад/Планы/май  планы #планы2"
    );
    s.app.confirm_action(&s.ctx, Confirm::MoveOrMergeTag(plan));
    assert!(s.app.errors.is_empty());
    assert_eq!(s.app.query, "спис  #Дом/сад/Планы/май #важное");
    assert!(s.app.filter == Filter::Starred && s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].id, id);
    assert_eq!(s.app.rows[s.app.selected].body, "Список #Дом/сад/Планы/май");
    assert!(["дом", "дом/сад", "дом/сад/планы"]
        .iter()
        .all(|p| s.app.expanded_tags.contains(*p)));
    assert!(!s.app.expanded_tags.contains("планы"));
    assert_eq!(s.app.draft.body, "Неотправленная запись #планы");
}

fn insert_note(s: &mut Session, body: &str, tags: Vec<String>) {
    let draft = Draft {
        body: body.into(),
        tags,
        ..Default::default()
    };
    s.app.db.lock().unwrap().insert(&draft).unwrap();
    s.app.changed();
}

fn tag_session() -> Session {
    let mut s = Session::new();
    insert_note(&mut s, "Пример #блог/макеты #работа", vec![]);
    s.frame(RawInput::default());
    s.frame(RawInput::default());
    s
}

#[test]
fn quoted_source_terms_never_retag_a_query_or_select_snippets() {
    let mut s = tag_session();
    let title = r#"source:"Окно #блог/макеты #snippets/python и #работа""#;
    s.app.query = format!("{title}  #работа");
    s.app.filter_changed();
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.shared_tag(), Some("работа"));
    assert!(!s.app.expanded_tags.contains("блог"));
    let rename = s.app.catalog.tag_rename("работа", "Планы").unwrap();
    assert_eq!(
        remap_query(&s.app.query, &rename, &s.app.catalog),
        format!("{title}  #Планы")
    );
}

fn primary_button(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn press_at(s: &mut Session, source: egui::Pos2) {
    s.event(Event::PointerMoved(source));
    s.event(primary_button(source, true));
}

fn move_and_release(s: &mut Session, target: egui::Pos2) {
    s.frame(RawInput {
        events: vec![Event::PointerMoved(target), primary_button(target, false)],
        ..Default::default()
    });
    s.frame(RawInput::default());
}

fn drag_to(s: &mut Session, source: egui::Pos2, target: egui::Pos2, abort: bool) {
    press_at(s, source);
    s.event(Event::PointerMoved(source.lerp(target, 0.5)));
    s.event(Event::PointerMoved(target));
    if abort {
        s.key(Modifiers::NONE, Key::Escape);
    }
    s.event(primary_button(target, false));
    s.frame(RawInput::default());
}

fn widget_pos(s: &Session, id: impl std::hash::Hash) -> egui::Pos2 {
    s.ctx
        .read_response(egui::Id::new(id))
        .expect("visible control")
        .rect
        .center()
}

// Resolve positions from the rendered tree. Disclosures, pinned rows and
// the available window height can all change a tag's position.
fn tag_pos(s: &Session, name: &str) -> egui::Pos2 {
    widget_pos(s, ("filter-tag", name))
}

fn drag_to_tag(s: &mut Session, source: egui::Pos2, name: &str) {
    let target = tag_pos(s, name);
    drag_to(s, source, target, false);
}

fn right_click_tag(s: &mut Session, name: &str) {
    let pos = tag_pos(s, name);
    click(s, pos, egui::PointerButton::Secondary);
}

fn card_pos(s: &Session, index: usize, part: &str) -> egui::Pos2 {
    widget_pos(s, (part, s.app.rows[index].id))
}

#[test]
fn note_drop_sorts_untagged_results_without_resetting_search() {
    let mut s = tag_session();
    insert_note(&mut s, "Кадр экрана", vec![]);
    insert_note(&mut s, "Кадр окна", vec![]);
    click_label(&mut s, "Без тегов");
    s.event(Event::Text("Кадр".into()));
    s.frame(RawInput::default());
    let selected = s.app.rows[s.app.selected].id;
    let second = card_pos(&s, 1, "open");
    press_at(&mut s, second);
    s.event(Event::PointerMoved(tag_pos(&s, "блог")));
    s.frame(RawInput {
        time: Some(s.ctx.input(|i| i.time) + 1.0),
        ..Default::default()
    });
    assert!(s.app.expanded_tags.contains("блог"));
    assert_eq!(s.app.catalog.untagged, 2);
    s.frame(RawInput::default());
    let child = tag_pos(&s, "блог/макеты");
    move_and_release(&mut s, child);
    assert_eq!(s.app.catalog.untagged, 1);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[s.app.selected].id, selected);
    assert!(s.app.catalog.tags.contains(&("блог/макеты".into(), 2)));

    let last = card_pos(&s, 0, "open");
    drag_to_tag(&mut s, last, "блог");
    assert_eq!(s.app.catalog.untagged, 0);
    assert!(s.app.rows.is_empty() && s.app.filter == Filter::Untagged);
    assert_eq!(s.app.query, "Кадр");
    assert!(s.app.confirm.is_none() && s.app.errors.is_empty());
    click_label(&mut s, "Показать все записи");
    assert_eq!(s.app.rows[0].manual_tags(), ["блог"]);
    assert_eq!(s.app.rows[1].manual_tags(), ["блог/макеты"]);
    assert_eq!(s.app.rows[1].body, "Кадр экрана");
}

#[test]
fn note_drop_in_notes_keeps_open_note_and_respects_inline_tags() {
    let mut s = tag_session();
    let selected = s.app.rows[0].id;
    let body = "Новая #блог/макеты";
    insert_note(&mut s, body, vec!["работа".into()]);
    s.app.expanded_tags.insert("блог".into());
    s.app.navigate(Page::Detail);
    s.frame(RawInput::default());
    let card = card_pos(&s, 0, "open");
    drag_to_tag(&mut s, card, "блог/макеты");
    assert_eq!(s.app.rows[0].manual_tags(), ["работа"]);
    drag_to_tag(&mut s, card, "блог");
    assert_eq!(s.app.rows[0].manual_tags(), ["работа", "блог"]);
    assert_eq!(s.app.rows[0].tags, ["работа", "блог", "блог/макеты"]);
    assert_eq!(s.app.rows[0].body, body);
    assert_eq!(s.app.rows[s.app.selected].id, selected);
    assert!(s.app.page == Page::Detail && s.app.filter == Filter::All);
    assert!(s.app.errors.is_empty());
}

#[test]
fn note_drop_cancellation_and_star_drag_leave_the_note_untouched() {
    let mut s = tag_session();
    let card = card_pos(&s, 0, "open");
    let star = card_pos(&s, 0, "star");
    let target = tag_pos(&s, "блог");
    click(&mut s, card, egui::PointerButton::Primary);
    assert!(s.app.page == Page::Detail);
    let header = label_pos(&mut s, "ТЕГИ", 0.);
    drag_to(&mut s, card, header, false);
    drag_to(&mut s, star, target, false);
    drag_to(&mut s, card, target, true);
    assert!(s.app.page == Page::Detail && s.app.confirm.is_none());
    assert!(s.app.rows[0].manual_tags().is_empty());
    assert!(!s.app.rows[0].starred);
    assert!(s.app.errors.is_empty());
    click(&mut s, star, egui::PointerButton::Primary);
    assert!(s.app.rows[0].starred);
}

#[test]
fn note_drop_works_when_the_only_move_and_release_share_a_frame() {
    let mut s = tag_session();
    let card = card_pos(&s, 0, "open");
    press_at(&mut s, card);
    let target = tag_pos(&s, "блог");
    move_and_release(&mut s, target);
    assert_eq!(s.app.rows[0].manual_tags(), ["блог"]);
    assert!(s.app.page == Page::List && s.app.query.is_empty());
}

fn finish_sidebar_animation(s: &mut Session) {
    for _ in 0..12 {
        s.frame(RawInput::default());
    }
}

#[test]
fn tags_heading_toggles_the_entire_tree_without_hiding_roots_or_changing_filters() {
    let mut s = tag_session();
    insert_note(&mut s, "Встреча #блог/макеты/сайт", vec![]);
    resize_main_window(&mut s, 1210., 940.);
    click_label(&mut s, "работа");
    let root = ("filter-tag", "блог");
    let child = ("filter-tag", "блог/макеты/сайт");
    for expand in [true, false] {
        click_label(&mut s, "ТЕГИ");
        finish_sidebar_animation(&mut s);
        assert!(s.ctx.read_response(egui::Id::new(root)).is_some());
        assert_eq!(s.ctx.read_response(egui::Id::new(child)).is_some(), expand);
        for path in ["tasks", "snippets", "блог", "блог/макеты"] {
            assert_eq!(s.app.expanded_tags.contains(path), expand, "{path}");
        }
        assert_eq!(s.app.query, "#работа");
        assert_eq!(s.app.rows.len(), 1);
    }
    // A partially opened tree collapses in one click as well.
    let arrow = widget_pos(&s, ("expand-tag", "блог"));
    click(&mut s, arrow, egui::PointerButton::Primary);
    click_label(&mut s, "ТЕГИ");
    assert!(s.app.expanded_tags.is_empty());
}

#[test]
fn collapsed_tag_branches_leave_roots_available_for_drops() {
    let mut s = tag_session();
    let tag = ("filter-tag", "блог");
    click_label(&mut s, "ТЕГИ");
    click_label(&mut s, "ТЕГИ");
    finish_sidebar_animation(&mut s);
    let target = widget_pos(&s, tag);
    let card = card_pos(&s, 0, "open");
    press_at(&mut s, card);
    s.event(Event::PointerMoved(target));
    assert_eq!(widget_pos(&s, tag), target);
    move_and_release(&mut s, target);
    s.frame(RawInput::default());
    assert_eq!(s.app.rows[0].manual_tags(), ["блог"]);
    assert!(s.app.expanded_tags.is_empty());
    assert_eq!(widget_pos(&s, tag), target);
}

#[test]
fn file_gallery_hides_results_and_clicking_a_tag_shows_matching_entries() {
    let mut s = tag_session();
    click_label(&mut s, "работа");
    assert_eq!(s.app.query, "#работа");
    click_label(&mut s, "Файлы");
    click_label(&mut s, egui_phosphor::regular::IMAGES);
    s.frame(RawInput::default());
    assert!(s.app.page == Page::Gallery);
    assert!(s.ctx.read_response(egui::Id::new("query")).is_none());
    click_label(&mut s, "работа");
    assert!(s.app.page == Page::List);
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.query, "#работа");
    assert_eq!(s.app.rows.len(), 1);
}

fn resize_main_window(s: &mut Session, width: f32, height: f32) {
    for _ in 0..2 {
        s.frame(RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            ..Default::default()
        });
    }
}

#[test]
fn sidebar_and_results_drag_independently_persist_and_reset_on_double_click() {
    let mut s = tag_session();
    resize_main_window(&mut s, 1110., 690.);
    let sidebar = ("resize-panel", 0_usize);
    let list = ("resize-panel", 1_usize);
    let start = widget_pos(&s, sidebar);
    assert_eq!(start.x, 195.);
    press_at(&mut s, start);
    let target = egui::pos2(241., start.y);
    s.event(Event::PointerMoved(target));
    s.frame(RawInput::default());
    assert_eq!(widget_pos(&s, sidebar).x, target.x);
    assert_eq!(s.app.location.panel_widths(), [0., 0.]);
    move_and_release(&mut s, target);
    assert_eq!(s.app.location.panel_widths(), [241., 0.]);
    let start = widget_pos(&s, list);
    drag_to(&mut s, start, egui::pos2(640., start.y), false);
    assert_eq!(s.app.panel_widths, [241., 399.]);
    assert_eq!(s.app.location.panel_widths(), s.app.panel_widths);
    assert_eq!(widget_pos(&s, list).x, 640.);

    resize_main_window(&mut s, 680., 420.);
    assert!(s.ctx.read_response(egui::Id::new(sidebar)).is_none());
    assert!(widget_pos(&s, list).x <= 680. - 354.);
    resize_main_window(&mut s, 1110., 690.);
    assert_eq!(widget_pos(&s, list).x, 640.);
    assert_eq!(widget_pos(&s, sidebar).x, 241.);
    let reset = widget_pos(&s, sidebar);
    for _ in 0..2 {
        click(&mut s, reset, egui::PointerButton::Primary);
    }
    assert_eq!(s.app.location.panel_widths(), [0., 399.]);
    assert_eq!(widget_pos(&s, sidebar).x, 195.);
    assert_eq!(widget_pos(&s, list).x, 594.);
    assert!(s.app.errors.is_empty());
}

#[test]
fn all_entries_filters_are_always_visible_while_task_scopes_collapse() {
    let mut s = tag_session();
    click_label(&mut s, "Без тегов");
    assert!(s.ctx.read_response(egui::Id::new("fold-notes")).is_none());
    assert_eq!(s.app.filter, Filter::Untagged);
    let in_sidebar = |output: &FullOutput, label: &str| {
        output.shapes.iter().any(|sh| {
            matches!(&sh.shape, egui::Shape::Text(t)
            if t.pos.x < 195. && t.galley.text() == label)
        })
    };
    let output = s.frame(RawInput::default());
    for label in ["Важные", "Без тегов", "tasks", "snippets"] {
        assert!(in_sidebar(&output, label));
    }
    let tasks = widget_pos(&s, ("expand-tag", "tasks"));
    click(&mut s, tasks, egui::PointerButton::Primary);
    let output = s.frame(RawInput::default());
    for label in ["Сегодня", "Без срока", "Предстоящие", "Выполненные"]
    {
        assert!(in_sidebar(&output, label));
    }
    click(&mut s, tasks, egui::PointerButton::Primary);
    finish_sidebar_animation(&mut s);
    let output = s.frame(RawInput::default());
    for label in ["Сегодня", "Без срока"] {
        assert!(!in_sidebar(&output, label));
    }
    assert!(in_sidebar(&output, "tasks"));
    assert!(in_sidebar(&output, "Важные"));
    assert!(in_sidebar(&output, "Без тегов"));
    click_label(&mut s, "tasks");
    assert!(s.app.page == Page::Tasks);
    click(&mut s, tasks, egui::PointerButton::Primary);
    finish_sidebar_animation(&mut s);
    click_label(&mut s, "Файлы");
    click_label(&mut s, egui_phosphor::regular::IMAGES);
    assert!(s.app.page == Page::Gallery);
    click_label(&mut s, "Все записи");
    assert_eq!(s.app.filter, Filter::All);
    assert!(s.app.page == Page::List);
}

#[test]
fn short_sidebar_fits_tags_and_narrow_rail_keeps_gallery_and_settings() {
    let mut s = tag_session();
    s.app.say("Сохранено");
    resize_main_window(&mut s, 1110., 420.);
    click_label(&mut s, "блог");
    assert_eq!(s.app.query, "#блог");
    resize_main_window(&mut s, 680., 420.);
    click_label(&mut s, egui_phosphor::regular::PAPERCLIP);
    click_label(&mut s, egui_phosphor::regular::IMAGES);
    assert!(s.app.page == Page::Gallery);
    click_label(&mut s, egui_phosphor::regular::SLIDERS_HORIZONTAL);
    assert!(s.app.settings.open);
}

#[test]
fn note_drop_reveals_a_collapsed_sidebar_only_during_the_drag() {
    let mut s = tag_session();
    let tag = egui::Id::new(("filter-tag", "блог"));
    s.app.collapsed = true;
    s.frame(RawInput::default());
    s.frame(RawInput::default());
    assert!(s.ctx.read_response(tag).is_none());
    let card = card_pos(&s, 0, "open");
    press_at(&mut s, card);
    s.event(Event::PointerMoved(egui::pos2(28., card.y)));
    s.frame(RawInput::default());
    assert!(s.ctx.read_response(tag).is_some());
    let target = tag_pos(&s, "блог");
    move_and_release(&mut s, target);
    s.frame(RawInput::default());
    assert_eq!(s.app.rows[0].manual_tags(), ["блог"]);
    assert!(s.app.collapsed && s.ctx.read_response(tag).is_none());
}

#[test]
fn note_drop_tracks_the_source_id_across_a_refresh() {
    let mut s = tag_session();
    let card = card_pos(&s, 0, "open");
    let target = tag_pos(&s, "блог");
    press_at(&mut s, card);
    s.event(Event::PointerMoved(card.lerp(target, 0.5)));
    insert_note(&mut s, "Из быстрой записи", vec![]);
    move_and_release(&mut s, target);
    assert!(s.app.rows[0].tags.is_empty());
    assert_eq!(s.app.rows[1].manual_tags(), ["блог"]);
}

#[test]
fn batch_checkboxes_sort_nonadjacent_untagged_notes_and_keep_the_search() {
    let mut s = tag_session();
    for body in ["Кадр 1", "Кадр 2", "Кадр 3"] {
        insert_note(&mut s, body, vec![]);
    }
    click_label(&mut s, "Без тегов");
    s.event(Event::Text("Кадр".into()));
    let menu = widget_pos(&s, "list-heading");
    click(&mut s, menu, egui::PointerButton::Primary);
    click_label(&mut s, "Выбрать");
    assert_eq!(s.app.selection, Some(HashSet::new()));
    click_card(&mut s, 0, "check-note", Modifiers::NONE);
    click_card(&mut s, 2, "check-note", Modifiers::NONE);
    let source = card_pos(&s, 2, "open");
    let target = tag_pos(&s, "блог");
    drag_to(&mut s, source, target, false);
    assert_eq!(s.app.catalog.untagged, 1);
    assert_eq!(s.app.rows[0].body, "Кадр 2");
    assert_eq!(s.app.selection, Some(HashSet::new()));
    assert_eq!(s.app.query, "Кадр");
    click_card(&mut s, 0, "open", Modifiers::NONE);
    let remaining = card_pos(&s, 0, "open");
    drag_to(&mut s, remaining, target, false);
    assert_eq!(s.app.catalog.untagged, 0);
    assert!(s.app.rows.is_empty() && s.app.selection.is_none());
    assert!(s.app.filter == Filter::Untagged && s.app.errors.is_empty());
}

#[test]
fn batch_ctrl_click_tracks_ids_across_refresh_and_skips_inline_duplicates() {
    let mut s = tag_session();
    insert_note(&mut s, "Оставить", vec![]);
    insert_note(&mut s, "Добавить", vec!["работа".into()]);
    s.app.expanded_tags.insert("блог".into());
    s.frame(RawInput::default());
    let ids = HashSet::from([s.app.rows[0].id, s.app.rows[2].id]);
    click_card(&mut s, 0, "open", CTRL);
    click_card(&mut s, 2, "open", CTRL);
    assert_eq!(s.app.selection.as_ref(), Some(&ids));
    let source = card_pos(&s, 2, "open");
    press_at(&mut s, source);
    insert_note(&mut s, "Новая запись", vec![]);
    let child = tag_pos(&s, "блог/макеты");
    move_and_release(&mut s, child);
    assert_eq!(s.app.selection.as_ref(), Some(&ids));
    assert!(s.app.rows[0].tags.is_empty() && s.app.rows[2].tags.is_empty());
    assert_eq!(s.app.rows[1].manual_tags(), ["работа", "блог/макеты"]);
    assert!(s.app.rows[3].manual_tags().is_empty());
    assert_eq!(s.app.rows[3].body, "Пример #блог/макеты #работа");
    click_card(&mut s, 3, "open", CTRL);
    assert_eq!(s.app.selection, Some(HashSet::from([s.app.rows[1].id])));
    click_label(&mut s, "Готово");
    assert!(s.app.selection.is_none() && s.app.errors.is_empty());
}

#[test]
fn batch_ctrl_on_mouse_down_is_enough_and_sorting_skips_no_notes() {
    let mut s = tag_session();
    for body in ["Четвёртая", "Третья", "Вторая", "Первая"] {
        insert_note(&mut s, body, vec![]);
    }
    click_label(&mut s, "Без тегов");
    let pos = card_pos(&s, 0, "open");
    s.event(Event::PointerMoved(pos));
    s.event(Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: CTRL,
    });
    s.event(primary_button(pos, false));
    s.frame(RawInput::default());
    assert_eq!(s.app.selection, Some(HashSet::from([s.app.rows[0].id])));
    click_card(&mut s, 1, "open", Modifiers::NONE);
    let source = card_pos(&s, 0, "open");
    drag_to_tag(&mut s, source, "блог");
    assert_eq!(s.app.rows.len(), 2);
    assert_eq!(s.app.rows[s.app.selected].body, "Третья");
    click_label(&mut s, "Выбрать все");
    assert_eq!(s.app.selection.as_ref().unwrap().len(), 2);
}

#[test]
fn batch_escape_cancels_only_the_drag_and_unchecked_cards_move_alone() {
    let mut s = tag_session();
    insert_note(&mut s, "Первая", vec![]);
    insert_note(&mut s, "Вторая", vec![]);
    s.frame(RawInput::default());
    click_card(&mut s, 0, "open", CTRL);
    click_card(&mut s, 1, "check-note", Modifiers::NONE);
    let ids = HashSet::from([s.app.rows[0].id, s.app.rows[1].id]);
    click_card(&mut s, 1, "star", Modifiers::NONE);
    assert!(s.app.rows[1].starred);
    let source = card_pos(&s, 0, "open");
    let target = tag_pos(&s, "блог");
    drag_to(&mut s, source, target, true);
    assert_eq!(s.app.selection.as_ref(), Some(&ids));
    assert_eq!(s.app.catalog.untagged, 2);
    let unmarked = card_pos(&s, 2, "open");
    drag_to(&mut s, unmarked, target, false);
    assert_eq!(s.app.rows[2].manual_tags(), ["блог"]);
    assert_eq!(s.app.catalog.untagged, 2);
    assert_eq!(s.app.selection.as_ref(), Some(&ids));
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.selection.is_none());
}

#[test]
fn batch_select_all_is_limited_to_loaded_results_and_clears_on_filter_change() {
    let mut s = tag_session();
    insert_note(&mut s, "Первая", vec![]);
    insert_note(&mut s, "Вторая", vec![]);
    s.app.limit = 2;
    s.app.refresh();
    let menu = widget_pos(&s, "list-heading");
    click(&mut s, menu, egui::PointerButton::Primary);
    click_label(&mut s, "Выбрать");
    let all = widget_pos(&s, "select-all-notes");
    click(&mut s, all, egui::PointerButton::Primary);
    let ids = HashSet::from([s.app.rows[0].id, s.app.rows[1].id]);
    assert_eq!(s.app.selection.as_ref(), Some(&ids));
    click(&mut s, all, egui::PointerButton::Primary);
    assert_eq!(s.app.selection, Some(HashSet::new()));
    click(&mut s, all, egui::PointerButton::Primary);
    click_label(&mut s, "Показать ещё");
    assert_eq!(s.app.rows.len(), 3);
    assert_eq!(s.app.selection.as_ref(), Some(&ids));
    click_label(&mut s, "Без тегов");
    assert!(s.app.selection.is_none());
    click_card(&mut s, 0, "open", CTRL);
    assert_eq!(s.app.selection, Some(HashSet::from([s.app.rows[0].id])));
    let query = widget_pos(&s, "query");
    click(&mut s, query, egui::PointerButton::Primary);
    s.event(Event::Text("Первая".into()));
    assert_eq!(s.app.query, "Первая");
    assert!(s.app.selection.is_none());
}

fn range_session() -> Session {
    let mut s = tag_session();
    for n in 1..=5 {
        insert_note(&mut s, &format!("Кадр {n}"), vec![]);
    }
    click_label(&mut s, "Без тегов");
    s
}

fn assert_checked(s: &Session, indices: &[usize]) {
    let expected = indices.iter().map(|&i| s.app.rows[i].id).collect();
    assert_eq!(s.app.selection, Some(expected));
}

#[test]
fn range_shift_reuses_the_first_click_when_shrinking_or_reversing() {
    let mut s = range_session();
    click_card(&mut s, 2, "open", Modifiers::NONE);
    assert!(s.app.page == Page::Detail && s.app.selection.is_none());
    click_card(&mut s, 4, "open", Modifiers::SHIFT);
    assert_checked(&s, &[2, 3, 4]);
    click_card(&mut s, 3, "open", Modifiers::SHIFT);
    assert_checked(&s, &[2, 3]);
    click_card(&mut s, 0, "open", Modifiers::SHIFT);
    assert_checked(&s, &[0, 1, 2]);
    click_card(&mut s, 2, "open", Modifiers::SHIFT);
    assert_checked(&s, &[2]);
}

#[test]
fn range_ctrl_shift_on_checkboxes_adds_to_disjoint_checks() {
    let mut s = range_session();
    let menu = widget_pos(&s, "list-heading");
    click(&mut s, menu, egui::PointerButton::Primary);
    click_label(&mut s, "Выбрать");
    click_card(&mut s, 4, "check-note", Modifiers::NONE);
    click_card(&mut s, 2, "check-note", Modifiers::NONE);
    click_card(&mut s, 0, "check-note", CTRL | Modifiers::SHIFT);
    assert_checked(&s, &[0, 1, 2, 4]);
    click_card(&mut s, 1, "check-note", Modifiers::SHIFT);
    assert_checked(&s, &[1, 2]);
}

#[test]
fn range_drag_from_the_middle_tags_only_the_selected_rows() {
    let mut s = range_session();
    click_card(&mut s, 1, "open", Modifiers::NONE);
    click_card(&mut s, 3, "open", Modifiers::SHIFT);
    let expected: HashSet<_> = s.app.rows[1..=3].iter().map(|row| row.id).collect();
    assert_eq!(s.app.selection.as_ref(), Some(&expected));
    let middle = card_pos(&s, 2, "open");
    drag_to_tag(&mut s, middle, "блог");
    assert_eq!(s.app.catalog.untagged, 2);
    assert_checked(&s, &[]);
    assert!(s.app.filter == Filter::Untagged && s.app.errors.is_empty());
    click_label(&mut s, "Все записи");
    let tagged: HashSet<_> = s
        .app
        .rows
        .iter()
        .filter(|note| note.manual_tags() == ["блог"])
        .map(|note| note.id)
        .collect();
    assert_eq!(tagged, expected);
}

#[test]
fn range_anchor_follows_ids_on_load_more_and_refresh_but_resets_on_filter_change() {
    let mut s = range_session();
    s.app.limit = 2;
    s.app.refresh();
    s.frame(RawInput::default());
    click_card(&mut s, 1, "open", Modifiers::NONE);
    click_card(&mut s, 0, "open", Modifiers::SHIFT);
    click_label(&mut s, "Показать ещё");
    insert_note(&mut s, "Новая запись", vec![]);
    // Read card coordinates after the shifted list has completed layout.
    s.frame(RawInput::default());
    s.frame(RawInput::default());
    assert_checked(&s, &[1, 2]);
    click_card(&mut s, 5, "open", Modifiers::SHIFT);
    assert_checked(&s, &[2, 3, 4, 5]);
    click_label(&mut s, "Все записи");
    assert!(s.app.selection.is_none());
    s.key(Modifiers::NONE, Key::ArrowDown);
    let pos = card_pos(&s, 3, "open");
    s.event(Event::PointerMoved(pos));
    s.event(Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::SHIFT,
    });
    s.event(primary_button(pos, false));
    assert_checked(&s, &[1, 2, 3]);
}

#[test]
fn dragging_a_branch_previews_then_moves_only_after_confirmation() {
    let mut s = tag_session();
    let source = tag_pos(&s, "блог");
    let parent = tag_pos(&s, "работа");
    drag_to(&mut s, source, parent, true);
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
    drag_to(&mut s, source, parent, false);
    assert!(
        matches!(&s.app.confirm, Some(Confirm::MoveOrMergeTag(plan)) if plan.to()=="работа/блог")
    );
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
    s.frame(RawInput::default());
    drag_to(&mut s, source, parent, false);
    s.key(Modifiers::NONE, Key::Enter);
    s.frame(RawInput::default());
    assert_eq!(s.app.rows[0].body, "Пример #работа/блог/макеты #работа");
    assert!(s.app.expanded_tags.contains("работа"));
    s.frame(RawInput::default());
    let moved = tag_pos(&s, "работа/блог");
    let header = label_pos(&mut s, "ТЕГИ", 0.);
    drag_to(&mut s, moved, header, false);
    assert!(matches!(&s.app.confirm, Some(Confirm::MoveOrMergeTag(plan)) if plan.to()=="блог"));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
}

#[test]
fn invalid_drop_and_ordinary_click_never_change_the_tree() {
    let mut s = tag_session();
    let source = tag_pos(&s, "блог");
    s.app.expanded_tags.insert("блог".to_owned());
    s.frame(RawInput::default());
    drag_to_tag(&mut s, source, "блог/макеты");
    assert!(s.app.confirm.is_none());
    drag_to(&mut s, source, egui::pos2(400., 200.), false);
    assert!(s.app.confirm.is_none());
    drag_to(&mut s, source, source, false);
    assert_eq!(s.app.query, "#блог");
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
}

#[test]
fn dragging_near_the_bottom_scrolls_beyond_the_initial_tag_rows() {
    use egui::{pos2, vec2, Rect};
    let mut s = Session::new();
    let mut db = s.app.db.lock().unwrap();
    db.insert(&Draft {
        body: "note".to_owned(),
        tags: (0..40).map(|i| format!("tag{i:02}")).collect(),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    s.app.changed();
    for _ in 0..3 {
        s.frame(RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1110., 690.))),
            ..Default::default()
        });
    }
    let first = tag_pos(&s, "tag00");
    let second = tag_pos(&s, "tag01");
    let bottom = s.ctx.screen_rect().bottom() - 15.;
    assert!(s
        .ctx
        .read_response(egui::Id::new(("filter-tag", "tag35")))
        .is_none());
    press_at(&mut s, first);
    s.event(Event::PointerMoved(second));
    s.event(Event::PointerMoved(pos2(first.x, bottom)));
    for _ in 0..300 {
        s.frame(RawInput::default());
        if s.ctx
            .read_response(egui::Id::new(("filter-tag", "tag35")))
            .is_some_and(|r| r.interact_rect.contains_rect(r.rect))
        {
            break;
        }
    }
    let target = tag_pos(&s, "tag35");
    s.event(Event::PointerMoved(target));
    s.event(primary_button(target, false));
    let Some(Confirm::MoveOrMergeTag(plan)) = s.app.confirm else {
        panic!("No drop target")
    };
    assert_eq!(plan.from(), "tag00");
    assert_eq!(plan.to(), "tag35/tag00");
}

fn click(s: &mut Session, pos: egui::Pos2, button: egui::PointerButton) {
    click_with(s, pos, button, Modifiers::NONE);
}

fn click_card(s: &mut Session, index: usize, part: &str, modifiers: Modifiers) {
    let pos = card_pos(s, index, part);
    click_with(s, pos, egui::PointerButton::Primary, modifiers);
}

fn click_with(s: &mut Session, pos: egui::Pos2, button: egui::PointerButton, modifiers: Modifiers) {
    s.event(Event::PointerMoved(pos));
    for pressed in [true, false] {
        s.frame(RawInput {
            modifiers,
            events: vec![Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            }],
            ..Default::default()
        });
    }
    s.frame(RawInput::default());
}

fn label_pos(s: &mut Session, label: &str, min_x: f32) -> egui::Pos2 {
    s.frame(RawInput::default())
        .shapes
        .iter()
        .find_map(|item| match &item.shape {
            egui::Shape::Text(text)
                if text.pos.x >= min_x && text.galley.text().ends_with(label) =>
            {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing button {label}"))
}

fn click_label(s: &mut Session, label: &str) {
    let pos = label_pos(s, label, 0.);
    click(s, pos, egui::PointerButton::Primary);
}

#[test]
fn context_menu_renames_a_branch_in_place_without_selecting_or_expanding_it() {
    let mut s = tag_session();
    s.app.toggle_tag("#работа".into());
    s.app.navigate(Page::Detail);
    s.frame(RawInput::default());
    let arrow = widget_pos(&s, ("expand-tag", "блог"));
    click(&mut s, arrow, egui::PointerButton::Secondary);
    assert!(s.app.tag_menu.is_some());
    assert!(s.app.expanded_tags.is_empty());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.tag_menu.is_none() && s.app.page == Page::Detail);
    assert_eq!(s.app.query, "#работа");

    right_click_tag(&mut s, "блог");
    click_label(&mut s, "Переименовать");
    assert!(s.app.tag_menu.is_none());
    assert!(matches!(&s.app.confirm, Some(Confirm::RenameTag {name, ..}) if name == "блог"));
    s.event(Event::Text("новое/имя".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(matches!(&s.app.confirm, Some(Confirm::RenameTag {name, ..}) if name == "новое/имя"));
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
    s.key(Modifiers::NONE, Key::Escape);
    s.frame(RawInput::default());

    right_click_tag(&mut s, "блог");
    click_label(&mut s, "Переименовать");
    s.event(Event::Paste("статьи".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.confirm.is_none() && s.app.page == Page::Detail);
    assert_eq!(s.app.query, "#работа");
    assert_eq!(s.app.rows[0].body, "Пример #статьи/макеты #работа");
    assert!(s.app.errors.is_empty());
}

#[test]
fn context_menu_deletes_only_after_confirmation_and_keeps_the_search_usable() {
    let mut s = tag_session();
    let id = s.app.rows[0].id;
    s.app.query = "Пример #блог #блог/макеты #работа".into();
    s.app.filter_changed();
    s.frame(RawInput::default());
    right_click_tag(&mut s, "блог");
    click_label(&mut s, "Удалить");
    s.key(Modifiers::NONE, Key::Enter);
    assert!(matches!(&s.app.confirm, Some(Confirm::DeleteTag(plan)) if plan.from() == "блог"));
    click_label(&mut s, "Отмена");
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
    right_click_tag(&mut s, "блог");
    click_label(&mut s, "Удалить");
    click_label(&mut s, "Удалить тег");
    assert!(s.app.errors.is_empty() && s.app.confirm.is_none());
    assert_eq!(s.app.query, "Пример #макеты #работа");
    assert_eq!(s.app.rows[s.app.selected].id, id);
    assert_eq!(s.app.rows[0].body, "Пример #макеты #работа");
    assert!(s.app.expanded_tags.is_empty());
    let plan = s.app.catalog.tag_delete("работа").unwrap();
    assert_eq!(remap_query("#Работа", &plan, &s.app.catalog), "");
    assert_eq!(
        remap_query("Пример #работа", &plan, &s.app.catalog),
        "Пример"
    );
    s.app.confirm_action(&s.ctx, Confirm::DeleteTag(plan));
    assert_eq!(s.app.query, "Пример #макеты");
    assert_eq!(s.app.rows[0].body, "Пример #макеты");
}

#[test]
fn renaming_then_removing_the_only_subtag_keeps_the_note_visible() {
    let mut s = tag_session();
    s.app.toggle_tag("#блог/макеты".into());
    s.frame(RawInput::default());
    right_click_tag(&mut s, "блог/макеты");
    click_label(&mut s, "Переименовать");
    assert!(matches!(&s.app.confirm, Some(Confirm::RenameTag {name, ..}) if name == "макеты"));
    s.event(Event::Text("эскизы".into()));
    click_label(&mut s, "Переименовать");
    assert_eq!(s.app.query, "#блог/эскизы");
    assert_eq!(s.app.rows[0].body, "Пример #блог/эскизы #работа");
    s.app.query = "#Блог Пример #работа".into();
    s.app.filter_changed();
    let plan = s.app.catalog.tag_delete("блог/эскизы").unwrap();
    s.app.confirm_action(&s.ctx, Confirm::DeleteTag(plan));
    assert_eq!(s.app.query, "Пример #работа");
    assert_eq!(s.app.rows[0].body, "Пример #работа");
    assert!(s.app.expanded_tags.is_empty());
}

#[test]
fn rename_collision_waits_for_a_separate_confirmation_and_coalesces_filters() {
    let mut s = Session::new();
    let body = "Пример #блог #Журнал #блог/макеты #Журнал/макеты";
    let mut db = s.app.db.lock().unwrap();
    let id = db
        .insert(&Draft {
            body: body.into(),
            tags: vec!["блог".into(), "Журнал".into()],
            starred: true,
            ..Default::default()
        })
        .unwrap();
    db.insert(&Draft {
        body: "Пример #Журнал".into(),
        starred: true,
        ..Default::default()
    })
    .unwrap();
    drop(db);
    s.app.changed();
    s.app.draft.body = "Мой черновик #блог".into();
    s.app.query = "Пример #блог #журнал".into();
    s.app.filter = Filter::Starred;
    s.app.filter_changed();
    s.app.navigate(Page::Detail);
    s.frame(RawInput::default());
    let propose = |s: &mut Session| {
        right_click_tag(s, "блог");
        click_label(s, "Переименовать");
        s.event(Event::Text("ЖУРНАЛ".into()));
    };
    propose(&mut s);
    s.key(Modifiers::NONE, Key::Enter);
    assert!(matches!(&s.app.confirm, Some(Confirm::MoveOrMergeTag(plan))
        if plan.is_merge() && plan.from() == "блог" && plan.to() == "Журнал" && plan.count() == 1));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.confirm.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.query, "Пример #блог #журнал");
    assert_eq!(s.app.rows[0].body, body);
    s.frame(RawInput::default());

    propose(&mut s);
    click_label(&mut s, "Объединить…");
    assert_eq!(s.app.rows[0].body, body);
    click_label(&mut s, "Объединить");
    assert!(s.app.confirm.is_none() && s.app.errors.is_empty());
    assert!(s.app.filter == Filter::Starred && s.app.page == Page::Detail);
    assert_eq!(s.app.query, "Пример #Журнал");
    assert_eq!(s.app.rows.len(), 2);
    let selected = &s.app.rows[s.app.selected];
    assert_eq!(selected.id, id);
    assert_eq!(selected.body, "Пример #Журнал #Журнал/макеты");
    assert_eq!(selected.tags, ["Журнал", "Журнал/макеты"]);
    assert_eq!(selected.manual_tags(), ["Журнал"]);
    assert_eq!(s.app.draft.body, "Мой черновик #блог");
    assert!(!s.app.catalog.contains_tag("блог"));
}

#[test]
fn dragging_into_a_matching_branch_can_be_cancelled_or_merged_once() {
    let mut s = Session::new();
    let body = "Пример #блог/тексты #работа/блог/тексты #блог/идеи";
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: body.into(),
            tags: vec!["работа/блог/эскизы".into(), "блог/идеи".into()],
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.app.toggle_tag("#блог".into());
    s.frame(RawInput::default());
    let source = tag_pos(&s, "блог");
    let target = tag_pos(&s, "работа");
    drag_to(&mut s, source, target, false);
    let Some(Confirm::MoveOrMergeTag(plan)) = &s.app.confirm else {
        panic!("Expected a merge prompt");
    };
    assert!(plan.is_merge());
    assert_eq!(plan.to(), "работа/блог");
    assert_eq!(
        remap_query(
            "#РАБОТА/блог/тексты слово #блог/тексты #блог2 #блог2",
            plan,
            &s.app.catalog
        ),
        "#РАБОТА/блог/тексты слово #блог2 #блог2"
    );
    click_label(&mut s, "Отмена");
    assert_eq!(s.app.query, "#блог");
    assert_eq!(s.app.rows[0].body, body);
    assert!(s.app.confirm.is_none());
    drag_to(&mut s, source, target, false);
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.rows[0].body, body);
    click_label(&mut s, "Объединить");
    assert!(s.app.confirm.is_none() && s.app.errors.is_empty());
    assert_eq!(s.app.query, "#работа/блог");
    assert!(s.app.expanded_tags.contains("работа"));
    assert_eq!(
        s.app.rows[0].body,
        "Пример #работа/блог/тексты #работа/блог/идеи"
    );
    assert_eq!(
        s.app.rows[0].manual_tags(),
        ["работа/блог/эскизы", "работа/блог/идеи"]
    );
    assert_eq!(s.app.rows[0].tags.len(), 3);
    let used: Vec<_> = s.app.catalog.tags.iter().filter(|(_, n)| *n != 0).collect();
    assert_eq!(used.len(), 5);
    assert!(used.iter().all(|(_, count)| *count == 1));
}

#[test]
fn changing_only_the_case_does_not_ask_to_merge() {
    let mut s = tag_session();
    right_click_tag(&mut s, "блог");
    click_label(&mut s, "Переименовать");
    s.event(Event::Text("Блог".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.confirm.is_none() && s.app.errors.is_empty());
    assert_eq!(s.app.rows[0].body, "Пример #Блог/макеты #работа");
}

fn open_blog_icons(s: &mut Session) {
    s.frame(RawInput::default());
    right_click_tag(s, "блог");
    click_label(s, "Выбрать значок…");
    assert!(matches!(s.app.confirm, Some(Confirm::Icon(_))));
}

#[test]
fn icon_picker_search_cancel_assign_and_reset_leave_notes_and_filter_intact() {
    let mut s = tag_session();
    s.app.toggle_tag("#работа".into());
    s.app.navigate(Page::Detail);
    let id = s.app.rows[0].id;
    open_blog_icons(&mut s);
    s.event(Event::Text("Терминал".into()));
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm.is_none() && s.app.catalog.icons.is_empty());
    open_blog_icons(&mut s);
    s.event(Event::Paste("ПОРТФЕЛЬ".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.confirm.is_none());
    assert_eq!(
        s.app.catalog.icons["блог"],
        crate::store::TagIcon::Builtin("briefcase".into())
    );
    assert_eq!(s.app.catalog.icons.len(), 1);
    open_blog_icons(&mut s);
    click_label(&mut s, "Сбросить");
    assert!(s.app.catalog.icons.is_empty() && s.app.confirm.is_none());
    assert_eq!(s.app.rows[0].id, id);
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
    assert_eq!(s.app.query, "#работа");
    assert!(s.app.page == Page::Detail && s.app.errors.is_empty());
}

#[test]
fn icon_drop_rejects_bad_files_and_reuses_the_import_after_source_removal() {
    let mut s = tag_session();
    let path = s.dir.path().join("Луна.SVG");
    let drop_file = || RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(path.clone()),
            ..Default::default()
        }],
        ..Default::default()
    };
    open_blog_icons(&mut s);
    std::fs::write(&path, "<svg><script/></svg>").unwrap();
    s.frame(drop_file());
    assert!(s.app.catalog.icons.is_empty() && !s.app.has_draft());
    assert!(s.app.db.lock().unwrap().custom_icons().unwrap().is_empty());
    assert!(matches!(s.app.confirm, Some(Confirm::Icon(_))));
    let svg = r#"<svg viewBox="0 0 24 24"><path d="M 5 8 L 12 15 L 20 8" stroke="currentColor" stroke-width="2" fill="none"/></svg>"#;
    std::fs::write(&path, svg).unwrap();
    s.frame(drop_file());
    assert!(s.app.confirm.is_none());
    let original = s.app.catalog.icons["блог"].clone();
    assert!(matches!(original, crate::store::TagIcon::Custom(_)));
    std::fs::remove_file(&path).unwrap();
    open_blog_icons(&mut s);
    click_label(&mut s, "Сбросить");
    open_blog_icons(&mut s);
    s.event(Event::Text("луна".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.catalog.icons["блог"], original);
    assert!(!s.app.has_draft() && s.app.errors.is_empty());
    assert_eq!(
        s.app.db.lock().unwrap().custom_icons().unwrap()[0].svg,
        svg.as_bytes()
    );
}

#[test]
fn untagged_sidebar_search_and_switches_are_scoped_to_the_active_filter() {
    let mut s = tag_session();
    let extra = |body: &str, starred| Draft {
        body: body.to_owned(),
        starred,
        ..Draft::default()
    };
    let plain;
    {
        let mut db = s.app.db.lock().unwrap();
        plain = db.insert(&extra("Пример без меток", true)).unwrap();
        db.insert(&extra("Вторая запись", false)).unwrap();
        db.insert(&extra("Пример #срочно", true)).unwrap();
    }
    s.app.changed();
    s.app.toggle_tag("#работа".into());
    click_label(&mut s, "Без тегов");
    assert_eq!(s.app.filter, Filter::Untagged);
    assert!(s.app.query.is_empty());
    assert_eq!(s.app.rows.len(), 2);
    s.event(Event::Text("Пример".into()));
    assert_eq!(s.app.catalog.untagged, 2);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].id, plain);
    click_label(&mut s, "Важные");
    assert!(s.app.query.is_empty() && s.app.filter == Filter::Starred);
    assert_eq!(s.app.rows.len(), 2);
    click_label(&mut s, "Без тегов");
    click_label(&mut s, "работа");
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.query, "#работа");
    click_label(&mut s, "Все записи");
    assert_eq!(s.app.rows.len(), 4);
}

#[test]
fn sorting_untagged_notes_keeps_the_position_and_shows_when_done() {
    let mut s = Session::new();
    for body in ["Первая", "Вторая", "Третья"] {
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                body: body.into(),
                ..Draft::default()
            })
            .unwrap();
    }
    s.app.changed();
    s.app.select_filter(Filter::Untagged);
    s.app.selected = 1;
    s.app.navigate(Page::Detail);
    s.app.detail_tags = "работа/разобрано".into();
    s.app.update_tags();
    assert_eq!(s.app.catalog.untagged, 2);
    assert_eq!(s.app.rows[s.app.selected].body, "Первая");
    s.app.edit_selected();
    s.app.edit.as_mut().unwrap().draft.body.push_str(" #тема");
    s.app.save(&s.ctx);
    assert_eq!(s.app.catalog.untagged, 1);
    assert_eq!(s.app.rows[s.app.selected].body, "Третья");
    s.app.detail_tags = "проект".into();
    s.app.update_tags();
    assert_eq!(s.app.catalog.untagged, 0);
    assert!(s.app.rows.is_empty() && s.app.filter == Filter::Untagged);
    click_label(&mut s, "Показать все записи");
    assert_eq!(s.app.rows.len(), 3);
    assert!(s.app.rows.iter().all(|e| !e.tags.is_empty()));
    assert_eq!(s.app.filter, Filter::All);
    assert!(s.app.errors.is_empty());
}

#[test]
fn task_dialog_parses_user_phrase_and_delivers_one_reminder_at_local_time() {
    let mut s = Session::new();
    click_label(&mut s, "tasks");
    assert!(s.app.page == Page::Tasks);
    s.key(CTRL, Key::N);
    s.frame(Default::default());
    assert!(s.app.tasks.editing());
    let tomorrow = chrono::Local::now().date_naive().succ_opt().unwrap();
    s.event(Event::Text(
        "завтра в 10:00 созвон с коллегой #работа/встречи".into(),
    ));
    s.frame(Default::default());
    click_label(&mut s, "P1");
    s.key(Modifiers::NONE, Key::Enter);
    assert!(!s.app.tasks.editing());
    let tasks = s.app.db.lock().unwrap().tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(task.title, "созвон с коллегой");
    assert_eq!(task.priority, 1);
    assert_eq!(task.tags, ["работа/встречи"]);
    assert_eq!(task.due, Some(tomorrow));
    assert_eq!(task.time, chrono::NaiveTime::from_hms_opt(10, 0, 0));
    let due = tomorrow.and_hms_opt(10, 0, 0).unwrap();
    assert_eq!(s.app.next_reminder, Some(due));
    s.app
        .poll_reminders(&s.ctx, due - chrono::TimeDelta::seconds(1));
    assert!(s.app.reminders.is_empty());
    s.app.poll_reminders(&s.ctx, due);
    assert_eq!(s.app.reminders, ["10:00 · созвон с коллегой"]);
    s.app.changed();
    s.app.poll_reminders(&s.ctx, due);
    assert_eq!(s.app.reminders.len(), 1);
    assert!(s.app.next_reminder.is_none());
}

#[test]
fn note_and_task_list_share_completion_and_cancel_pending_alarms() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("завтра в 10:00 сохранить макет".into()));
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.tasks.open_count(), 1);
    assert!(s.app.next_reminder.is_some());
    click_label(&mut s, "tasks");
    s.frame(Default::default());
    let task = s.app.db.lock().unwrap().tasks().unwrap().remove(0);
    let id = egui::Id::new(("task", task.entry_id, task.marker)).with("done");
    let pos = s.ctx.read_response(id).unwrap().rect.center();
    click(&mut s, pos, egui::PointerButton::Primary);
    assert_eq!(s.app.tasks.open_count(), 0);
    assert!(s.app.next_reminder.is_none());
    assert!(s.app.page == Page::Tasks);
    assert_eq!(s.app.rows.len(), 1);
    assert!(s.app.db.lock().unwrap().search("", false, 1).unwrap()[0]
        .body
        .starts_with("- [x] сохранить макет"));
    click_label(&mut s, "Выполненные");
    s.frame(RawInput::default());
    let id = egui::Id::new(("task", task.entry_id, task.marker)).with("note");
    let pos = s.ctx.read_response(id).unwrap().rect.center();
    click(&mut s, pos, egui::PointerButton::Primary);
    assert!(s.app.page == Page::Detail);
    let task = s.app.db.lock().unwrap().tasks().unwrap().remove(0);
    s.app.toggle_task(&task);
    assert!(s.app.rows[0].body.starts_with("- [ ] сохранить макет"));
    assert_eq!(s.app.tasks.open_count(), 1);
    assert!(s.app.next_reminder.is_some());
}

#[test]
fn recurring_task_highlights_the_phrase_and_weekdays_can_be_changed_by_clicking() {
    use stash::recurrence::Repeat;
    let mut s = Session::new();
    click_label(&mut s, "tasks");
    s.key(CTRL, Key::N);
    s.frame(Default::default());
    let schedule = "каждый понедельник среду и пятницу в 16:30";
    let text = format!("{schedule} Статус по проекту");
    let output = s.event(Event::Paste(text.clone()));
    let job = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(&t.galley.job),
            _ => None,
        })
        .unwrap();
    assert_eq!(&text[job.sections[0].byte_range.clone()], schedule);
    assert!(job.sections[0].format.underline.width > 0.);
    assert_eq!(job.sections[1].format.underline.width, 0.);
    s.frame(Default::default());
    click_label(&mut s, "Ср");
    s.frame(Default::default());
    click_label(&mut s, "P2");
    s.key(Modifiers::NONE, Key::Enter);
    let tasks = s.app.db.lock().unwrap().tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    let t = &tasks[0];
    assert_eq!(t.title, "Статус по проекту");
    assert_eq!(t.priority, 2);
    assert_eq!(t.repeat, Some(Repeat::Weekly(0b10001)));
    assert_eq!(t.time, chrono::NaiveTime::from_hms_opt(16, 30, 0));
    let next = t.repeat.unwrap().after(t.due.unwrap()).unwrap();
    s.app.toggle_task(t);
    let tasks = s.app.db.lock().unwrap().tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].due, Some(next));
    assert!(!tasks[0].done);
    assert_eq!(
        s.app.next_reminder,
        Some(next.and_hms_opt(16, 30, 0).unwrap())
    );
    assert!(s.app.errors.is_empty());
}

#[test]
fn pending_series_rearms_at_the_next_clock_time_after_a_weekend_and_after_reload() {
    use chrono::{NaiveDateTime, TimeDelta};
    let mut s = Session::new();
    let mon = "2026-12-28T16:30:00".parse::<NaiveDateTime>().unwrap();
    let wed = mon + TimeDelta::days(2);
    let fri = mon + TimeDelta::days(4);
    let next = mon + TimeDelta::days(7);
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "- [ ] Статус по проекту @due(2026-12-28T16:30) @repeat(mo,we,fr)".into(),
            ..Draft::default()
        })
        .unwrap();
    s.app.changed();
    assert_eq!(s.app.next_reminder, Some(mon));
    s.app.poll_reminders(&s.ctx, mon);
    assert_eq!(s.app.next_reminder, Some(wed));
    assert_eq!(s.app.reminders.len(), 1);
    s.app.changed();
    s.app.poll_reminders(&s.ctx, wed - TimeDelta::seconds(1));
    assert_eq!(s.app.next_reminder, Some(wed));
    assert_eq!(s.app.reminders.len(), 1);
    s.app.poll_reminders(&s.ctx, wed);
    assert_eq!(s.app.next_reminder, Some(fri));
    assert_eq!(s.app.reminders.len(), 2);
    s.app.poll_reminders(&s.ctx, fri + TimeDelta::days(1));
    assert_eq!(s.app.next_reminder, Some(next));
    assert_eq!(s.app.reminders.len(), 3);
    s.app.poll_reminders(&s.ctx, next);
    assert_eq!(s.app.reminders.len(), 4);
    assert_eq!(s.app.next_reminder, Some(next + TimeDelta::days(2)));
}

#[test]
fn hotkey_draft_reset_and_escape_leave_the_profile_and_live_keys_alone() {
    let mut s = Session::new();
    let mut custom = Bindings::default();
    custom.0.swap(0, 1);
    s.app.location.save_hotkeys(custom).unwrap();
    s.app.hotkeys = custom;
    s.app.registered(custom);
    s.key(CTRL, Key::Num0);
    s.frame(RawInput::default());
    click_label(&mut s, "Клавиши");
    click_label(&mut s, "Ctrl+Alt");
    click_label(&mut s, "Ctrl+Shift");
    assert_eq!(s.app.settings.keys.0[0].unwrap().prefix(), "Ctrl+Shift");
    click_label(&mut s, "Скопировать и сохранить");
    assert_eq!(s.app.settings.keys.0[2], None);
    click_label(&mut s, "По умолчанию");
    assert_eq!(s.app.settings.keys, Bindings::default());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.settings.open);
    assert_eq!(s.app.active_keys, custom);
    assert_eq!(s.app.location.hotkeys().unwrap(), custom);
    s.app.open_settings();
    assert_eq!(s.app.settings.keys, custom);
}

#[test]
fn hotkey_apply_requires_confirmation_from_the_tray() {
    let mut s = Session::new();
    let mut partial = Bindings::default();
    partial.0[1] = None;
    s.app.registered(partial);
    assert!(s.app.errors.iter().any(|e| e.contains("Ctrl+Alt+F")));
    s.app.open_settings();
    s.app.settings.keys.0[0] = s.app.settings.keys.0[1];
    s.app.apply_hotkeys();
    assert!(s.app.settings.error.as_ref().unwrap().contains("дважды"));
    assert!(!s.app.applying_keys);
    s.app.settings.keys = Bindings::OFF;
    s.app.applying_keys = true;
    s.app.finish_rebind(Err("Нет места".into()));
    assert!(s.app.settings.open && !s.app.applying_keys);
    assert_eq!(s.app.settings.error.as_deref(), Some("Нет места"));
    assert_eq!(s.app.settings.keys, Bindings::OFF);
    assert_eq!(s.app.active_keys, partial);
    assert_eq!(s.app.hotkeys, Bindings::default());
    s.app.finish_rebind(Ok(Bindings::OFF));
    assert!(!s.app.settings.open && s.app.errors.is_empty());
    assert_eq!(s.app.hotkeys, Bindings::OFF);
    assert_eq!(s.app.active_keys, Bindings::OFF);
}

#[test]
fn invalid_hotkey_profile_does_not_block_startup_or_overwrite_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hotkeys.txt");
    std::fs::write(&path, "broken").unwrap();
    let cc = eframe::CreationContext::_new_kittest(Context::default());
    let app = App::new(
        &cc,
        Store::open(dir.path()).unwrap(),
        Location::new(dir.path()).unwrap(),
    );
    assert_eq!(app.hotkeys, Bindings::default());
    assert!(app.errors.iter().any(|e| e.contains("hotkeys.txt")));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
}

#[test]
fn shelf_commands_act_on_checked_ids_and_restore_to_the_previous_section() {
    let mut s = Session::new();
    let mut db = s.app.db.lock().unwrap();
    let mut ids = Vec::new();
    for word in ["первый", "второй", "третий"] {
        ids.push(
            db.insert(&Draft {
                body: word.into(),
                ..Default::default()
            })
            .unwrap(),
        );
    }
    drop(db);
    s.app.changed();
    s.app.selection = Some([ids[0], ids[1]].into_iter().collect());
    s.app.shelf_action(ShelfAction::Archive);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].id, ids[2]);
    assert_eq!(s.app.catalog.archived, 2);
    s.app.select_filter(Filter::Archive);
    s.app.query = "втор".into();
    s.app.filter_changed();
    s.frame(RawInput::default());
    assert_eq!(s.app.rows.len(), 1);
    s.app.shelf_action(ShelfAction::Trash);
    let confirm = s.app.confirm.clone().unwrap();
    assert!(matches!(&confirm, Confirm::Delete(selected, false) if selected == &vec![ids[1]]));
    assert_eq!(s.app.catalog.trashed, 0);
    s.app.confirm_action(&s.ctx, confirm);
    s.app.select_filter(Filter::Trash);
    s.frame(RawInput::default());
    assert_eq!(s.app.rows[0].id, ids[1]);
    s.app.edit_selected();
    assert!(!s.app.editing());
    s.app.shelf_action(ShelfAction::Restore);
    assert!(s.app.rows.is_empty());
    assert_eq!(s.app.catalog.archived, 2);
    assert_eq!(s.app.catalog.count, 1);
    assert!(s.app.errors.is_empty());
}

#[test]
fn trash_cleanup_respects_a_draft_referring_to_the_saved_file() {
    let mut s = Session::new();
    let mut db = s.app.db.lock().unwrap();
    let id = db
        .insert(&Draft {
            files: vec![Incoming::Png(vec![0])],
            ..Default::default()
        })
        .unwrap();
    let file = db.search("", false, 1).unwrap()[0].files[0].path.clone();
    db.change_shelf(&[id], ShelfAction::Trash, 1).unwrap();
    drop(db);
    s.app.draft.files.push(Incoming::File(file.clone()));
    s.app.changed();
    s.app.select_filter(Filter::Trash);
    s.app.poll_trash(&s.ctx);
    assert_eq!(s.app.catalog.trashed, 1);
    assert!(file.exists());
    s.app.apply_shelf(&[id], ShelfAction::Purge);
    assert_eq!(s.app.catalog.trashed, 1);
    assert!(!s.app.errors.is_empty());
    s.app.draft.files.clear();
    s.app.changed();
    s.app.poll_trash(&s.ctx);
    assert!(!file.exists());
    assert_eq!(s.app.catalog.trashed, 0);
}

fn gallery_session() -> Session {
    let mut s = Session::new();
    let photo = s.dir.path().join("Образец.bmp");
    image::RgbImage::new(400, 220).save(&photo).unwrap();
    for body in ["Первая #проект/весна", "Вторая #лето"] {
        s.app
            .db
            .lock()
            .unwrap()
            .insert(&Draft {
                files: vec![Incoming::File(photo.clone())],
                body: body.into(),
                ..Default::default()
            })
            .unwrap();
    }
    s.app.changed();
    for _ in 0..2 {
        s.frame(RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1110., 690.),
            )),
            ..Default::default()
        });
    }
    s
}

#[test]
fn gallery_search_viewer_and_keyboard_navigation_open_the_matching_note() {
    let mut s = gallery_session();
    click_label(&mut s, "Файлы");
    click_label(&mut s, egui_phosphor::regular::IMAGES);
    assert_eq!(s.app.gallery.items.len(), 2);
    let path = s.app.gallery.items[0].file.path.clone();
    let pos = widget_pos(&s, ("tile", &path));
    click(&mut s, pos, egui::PointerButton::Primary);
    assert!(s.app.viewer.is_some());
    s.key(CTRL, Key::E);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.viewer.is_none() && s.app.page == Page::Gallery);
    s.key(CTRL, Key::F);
    s.event(Event::Text("#проект".into()));
    assert_eq!(s.app.gallery.items.len(), 1);
    assert_eq!(s.app.gallery.items[0].entry_id, s.app.rows[1].id);
    s.key(CTRL, Key::E);
    assert!(!s.app.editing());
    click_label(&mut s, egui_phosphor::regular::X);
    assert_eq!(s.app.gallery.items.len(), 2);
    click(&mut s, pos, egui::PointerButton::Primary);
    s.key(Modifiers::NONE, Key::ArrowRight);
    click_label(&mut s, "К записи");
    assert!(s.app.viewer.is_none() && s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].body, "Первая #проект/весна");
}

#[test]
fn reader_grip_saves_display_width_and_click_opens_viewer_without_changing_page() {
    let mut s = gallery_session();
    let file = s.app.rows[0].files[0].path.clone();
    let id = egui::Id::new(("reader-image", &file));
    let grip = s
        .ctx
        .read_response(id.with("resize"))
        .unwrap()
        .rect
        .center();
    drag_to(&mut s, grip, grip - egui::vec2(80., 40.), false);
    assert!(s.app.viewer.is_none());
    let width = s.app.rows[0].files[0].width_pct.unwrap();
    assert!((15..100).contains(&width));
    s.app.refresh();
    assert_eq!(s.app.rows[0].files[0].width_pct, Some(width));
    let pos = s.ctx.read_response(id).unwrap().rect.center();
    click(&mut s, pos, egui::PointerButton::Primary);
    assert!(s.app.viewer.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.viewer.is_none() && s.app.page == Page::List);
}

#[cfg(windows)]
#[test]
fn dropping_back_into_stash_skips_only_the_exported_file() {
    let mut s = gallery_session();
    let file = s.app.rows[0].files[0].path.clone();
    let other = s.dir.path().join("trace.log");
    s.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new("last-drag"), (file.clone(), Instant::now())));
    let drop_file = |path| egui::DroppedFile {
        path: Some(path),
        ..Default::default()
    };
    s.frame(RawInput {
        dropped_files: vec![drop_file(file.clone())],
        ..Default::default()
    });
    assert!(s.app.page == Page::List && s.app.draft.files.is_empty());
    s.frame(RawInput {
        dropped_files: vec![drop_file(file), drop_file(other.clone())],
        ..Default::default()
    });
    assert!(s.app.page == Page::Compose);
    assert!(matches!(&s.app.draft.files[..],[Incoming::File(path)] if path==&other));
}

#[test]
fn note_context_pin_is_scoped_and_new_notes_are_selected_below_global_pins() {
    use egui::PointerButton::{Primary, Secondary};
    let mut s = Session::new();
    insert_note(&mut s, "Первая #проект #ещё", vec![]);
    insert_note(&mut s, "Вторая #проект #ещё", vec![]);
    let first = s.app.rows[1].id;
    s.frame(RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1110., 690.),
        )),
        ..Default::default()
    });
    s.app.toggle_tag("#проект".into());
    s.frame(RawInput::default());
    let card = widget_pos(&s, ("open", first));
    click(&mut s, card, Secondary);
    assert!(s.app.note_menu.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.note_menu.is_none() && s.app.page == Page::List);
    click(&mut s, card, Secondary);
    click_label(&mut s, "Закрепить в #проект");
    assert_eq!(s.app.rows[0].id, first);
    assert!(s.app.rows[0].pinned);
    s.app.toggle_tag("#ещё".into());
    assert!(!s.app.rows[1].pinned);
    s.app.select_filter(Filter::All);
    assert_eq!(s.app.rows[1].id, first);
    assert!(!s.app.rows[1].pinned);
    finish_sidebar_animation(&mut s);
    let pos = widget_pos(&s, ("open", first));
    click(&mut s, pos, Primary);
    assert_eq!(s.app.rows[s.app.selected].id, first);
    click_label(&mut s, egui_phosphor::regular::PUSH_PIN);
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
    assert!(
        s.app.rows[0].pinned && s.app.rows[0].id == first,
        "{:?}",
        s.app.rows
    );
    s.key(CTRL, Key::N);
    s.event(Event::Paste("Новая заметка".into()));
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows[0].id, first);
    assert_eq!(s.app.rows[s.app.selected].body, "Новая заметка");
}

#[test]
fn pinning_a_nested_tag_lifts_its_branch_once_and_unpin_restores_position() {
    use egui::PointerButton::{Primary, Secondary};
    let mut s = tag_session();
    insert_note(&mut s, "Тема #блог/макеты/веб", vec![]);
    s.frame(RawInput::default());
    let parent = widget_pos(&s, ("expand-tag", "блог"));
    click(&mut s, parent, Primary);
    let nested = ("filter-tag", "блог/макеты");
    let child = ("filter-tag", "блог/макеты/веб");
    let initial = widget_pos(&s, nested);
    click(&mut s, initial, Secondary);
    click_label(&mut s, "Закрепить тег");
    assert_eq!(s.app.catalog.pinned_tags, ["блог/макеты"]);
    assert_eq!(s.app.tag_rows.len(), s.app.catalog.tags.len());
    s.frame(RawInput::default());
    assert!(
        widget_pos(&s, nested).y < initial.y,
        "{:?}, {:?}",
        initial,
        widget_pos(&s, nested)
    );
    let expand = widget_pos(&s, ("expand-tag", "блог/макеты"));
    click(&mut s, expand, Primary);
    s.frame(RawInput::default());
    assert!(widget_pos(&s, child).y < widget_pos(&s, ("filter-tag", "блог")).y);
    let top = widget_pos(&s, nested);
    click(&mut s, top, Secondary);
    click_label(&mut s, "Открепить тег");
    assert!(s.app.catalog.pinned_tags.is_empty());
    s.frame(RawInput::default());
    assert_eq!(widget_pos(&s, nested).y, initial.y);
}

#[test]
fn snippet_tag_preserves_code_on_copy_edit_and_reopening() {
    use egui_phosphor::regular::BRACKETS_CURLY;
    let mut s = Session::new();
    let code = "#include <stdio.h>\n  // #пример\n- [ ] завтра в 10:00 звонок\n";
    insert_note(&mut s, code, vec!["код".into()]);
    assert_eq!(s.app.rows[0].tags, ["код", "пример"]);
    click_label(&mut s, egui_phosphor::regular::PLUS);
    click_label(&mut s, BRACKETS_CURLY);
    click_label(&mut s, "#snippets/cpp");
    click_label(&mut s, egui_phosphor::regular::CHECK);
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.rows[0].syntax.as_deref(), Some("cpp"));
    assert_eq!(s.app.rows[0].tags, ["код", "snippets/cpp"]);
    assert!(s.app.db.lock().unwrap().tasks().unwrap().is_empty());
    s.key(CTRL, Key::E);
    assert_eq!(s.app.edit.as_ref().unwrap().tags, "код snippets/cpp");
    let edited = format!("{code}- [ ] завтра в 11:00 пример #строка\n");
    s.app.active_draft().body = edited.clone();
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows[0].body, edited);
    assert_eq!(s.app.rows[0].tags, ["код", "snippets/cpp"]);
    let output = s
        .ctx
        .run(RawInput::default(), |ctx| s.app.copy_selected(ctx));
    assert!(output
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd,egui::OutputCommand::CopyText(text) if text==&edited)));
    s.app.refresh();
    assert_eq!(s.app.rows[0].syntax.as_deref(), Some("cpp"));
    click_label(&mut s, egui_phosphor::regular::PLUS);
    click_label(&mut s, BRACKETS_CURLY);
    click_label(&mut s, "Убрать тег");
    click_label(&mut s, egui_phosphor::regular::CHECK);
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.rows[0].syntax, None);
    assert_eq!(s.app.rows[0].body, edited);
    assert_eq!(s.app.rows[0].tags, ["код", "пример", "строка"]);
}

#[test]
fn pins_drag_in_a_library_without_tags_and_escape_cancels() {
    let mut s = Session::new();
    for title in ["Обычная", "Первая", "Вторая", "Третья"] {
        insert_note(&mut s, title, vec![]);
    }
    for i in (0..3).rev() {
        let id = s.app.rows[i].id;
        s.app
            .db
            .lock()
            .unwrap()
            .set_note_pin(id, None, true)
            .unwrap();
    }
    s.app.refresh();
    s.app.selected = 1;
    let selected = s.app.rows[1].id;
    let order = |s: &Session| s.app.rows.iter().map(|r| r.id).collect::<Vec<_>>();
    let start = order(&s);
    s.frame(RawInput::default());
    let first = card_pos(&s, 0, "open");
    let bottom = card_pos(&s, 2, "open") + egui::vec2(0., 10.);
    let ordinary = card_pos(&s, 3, "open");
    drag_to(&mut s, first, bottom, true);
    drag_to(&mut s, first, ordinary, false);
    drag_to(&mut s, ordinary, first, false);
    assert_eq!(order(&s), start);
    drag_to(&mut s, first, bottom, false);
    assert_eq!(order(&s), [start[1], start[2], start[0], start[3]]);
    assert_eq!(s.app.rows[s.app.selected].id, selected);
    press_at(&mut s, bottom);
    move_and_release(&mut s, first - egui::vec2(0., 10.));
    assert_eq!(order(&s), start);
    assert!(s.app.errors.is_empty());
}

#[test]
fn reordering_note_pins_keeps_tagging_and_other_orders_intact() {
    let mut s = tag_session();
    insert_note(&mut s, "Ещё #работа", vec![]);
    for row in &s.app.rows {
        let mut db = s.app.db.lock().unwrap();
        db.set_note_pin(row.id, None, true).unwrap();
        db.set_note_pin(row.id, Some("работа"), true).unwrap();
    }
    s.app.changed();
    let first = s.app.rows[0].id;
    s.app.toggle_tag("#работа".into());
    finish_sidebar_animation(&mut s);
    let start = card_pos(&s, 0, "open");
    let end = card_pos(&s, 1, "open");
    drag_to(&mut s, start, end, false);
    assert_eq!(s.app.rows[1].id, first);
    assert_eq!(s.app.query, "#работа");
    s.app.select_filter(Filter::All);
    finish_sidebar_animation(&mut s);
    assert_eq!(s.app.rows[0].id, first);
    let source = card_pos(&s, 1, "open");
    let tag = widget_pos(&s, ("filter-tag", "блог"));
    drag_to(&mut s, source, tag, false);
    assert_eq!(s.app.rows[0].id, first);
    assert_eq!(s.app.rows[1].manual_tags(), ["блог"]);
    assert!(s.app.errors.is_empty());
}

#[test]
fn dragging_pinned_tags_by_handle_or_edge_keeps_nesting_explicit() {
    let mut s = tag_session();
    for path in ["работа", "блог"] {
        s.app.toggle_tag_pin(path);
    }
    finish_sidebar_animation(&mut s);
    let first = widget_pos(&s, ("filter-tag", "блог"));
    let second = widget_pos(&s, ("filter-tag", "работа"));
    let grip = egui::pos2(
        s.ctx
            .read_response(egui::Id::new(("filter-tag", "блог")))
            .unwrap()
            .rect
            .right()
            - 35.,
        first.y,
    );
    drag_to(&mut s, grip, second, true);
    drag_to(&mut s, grip, first - egui::vec2(0., 28.), false);
    assert_eq!(s.app.catalog.pinned_tags, ["блог", "работа"]);
    assert!(s.app.confirm.is_none());
    drag_to(&mut s, grip, second, false);
    assert_eq!(s.app.catalog.pinned_tags, ["работа", "блог"]);
    assert!(s.app.confirm.is_none());
    drag_to(&mut s, second, first - egui::vec2(0., 11.), false);
    assert_eq!(s.app.catalog.pinned_tags, ["блог", "работа"]);
    assert!(s.app.confirm.is_none());
    drag_to(&mut s, first, second, false);
    assert!(
        matches!(&s.app.confirm, Some(Confirm::MoveOrMergeTag(plan)) if plan.to()=="работа/блог")
    );
    assert_eq!(s.app.rows[0].body, "Пример #блог/макеты #работа");
}

#[test]
fn theme_search_filters_and_disambiguates_presets_in_the_smallest_window() {
    let mut s = Session::new();
    s.frame(RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(680., 420.),
        )),
        ..Default::default()
    });
    s.key(CTRL, Key::Num0);
    for _ in 0..3 {
        s.frame(RawInput::default());
    }
    let search = widget_pos(&s, "theme-search");
    click(&mut s, search, egui::PointerButton::Primary);
    s.event(Event::Text("rose pine".into()));
    s.frame(RawInput::default());
    click_label(&mut s, "Светлые");
    assert!(s
        .ctx
        .read_response(egui::Id::new(("theme", "bear-rose-pine")))
        .is_none());
    click_label(&mut s, "Rosé Pine Dawn");
    assert_eq!(s.app.settings.preview.unwrap().id, "bear-rose-pine-dawn");
    click_label(&mut s, "Применить");
    assert!(!s.app.settings.open);
    assert_eq!(s.app.location.theme_id().unwrap(), "bear-rose-pine-dawn");
    s.key(CTRL, Key::Num0);
    s.app.settings.themes.query = "Dracula".into();
    for _ in 0..3 {
        s.frame(RawInput::default());
    }
    for id in ["bear-dracula", "dracula"] {
        assert!(s.ctx.read_response(egui::Id::new(("theme", id))).is_some());
    }
    let choice = widget_pos(&s, ("theme", "bear-dracula"));
    click(&mut s, choice, egui::PointerButton::Primary);
    assert_eq!(s.app.settings.preview.unwrap().id, "bear-dracula");
    s.key(Modifiers::NONE, Key::Escape);
    assert_eq!(s.app.theme.id, "bear-rose-pine-dawn");
}

#[test]
fn fonts_preview_reset_cancel_and_persist_without_modifying_notes() {
    use stash::typography::{Fonts, Smoothing};
    let mut s = tag_session();
    let text = s.app.rows[0].body.clone();
    let open = |s: &mut Session| {
        s.key(CTRL, Key::Num0);
        s.frame(RawInput::default());
        click_label(s, "Шрифты");
        for _ in 0..4 {
            s.frame(RawInput::default());
        }
        assert!(s.app.settings.previewing_fonts());
    };
    open(&mut s);
    click_label(&mut s, "Плотное");
    assert_eq!(ui::fonts::current(&s.ctx).smoothing, Smoothing::Dense);
    assert!(!s.dir.path().join("fonts.txt").exists());
    s.key(Modifiers::NONE, Key::Escape);
    assert_eq!(ui::fonts::current(&s.ctx).as_ref(), &Fonts::default());
    open(&mut s);
    s.app.settings.fonts.note.size = 22;
    s.app.settings.fonts.code.size = 15;
    s.app.settings.fonts.note.family = "Ubuntu Light".into();
    s.app.settings.fonts.interface.size = 16;
    click_label(&mut s, "Стандартное");
    let expected = s.app.settings.fonts.clone();
    click_label(&mut s, "Применить");
    assert!(!s.app.settings.open);
    assert_eq!(s.app.location.fonts(), expected);
    open(&mut s);
    click_label(&mut s, "По умолчанию");
    assert_eq!(s.app.settings.fonts, Fonts::default());
    click_label(&mut s, "Отмена");
    assert_eq!(ui::fonts::current(&s.ctx).as_ref(), &expected);
    assert_eq!(s.app.rows[0].body, text);
}

fn scroll_to_python(s: &mut Session) -> egui::Pos2 {
    // Unused languages are hidden until the user explicitly expands the menu.
    assert!(s
        .ctx
        .read_response(egui::Id::new(("filter-tag", "snippets/python")))
        .is_none());
    let button = widget_pos(s, "all-languages");
    click(s, button, egui::PointerButton::Primary);
    s.frame(RawInput::default());
    s.event(Event::PointerMoved(tag_pos(s, "snippets/bash")));
    s.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -240.),
        modifiers: Modifiers::NONE,
    });
    for _ in 0..36 {
        s.frame(RawInput::default());
    }
    tag_pos(s, "snippets/python")
}

#[test]
fn builtin_snippets_can_create_the_first_note_in_an_empty_language() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    finish_sidebar_animation(&mut s);
    let root = widget_pos(&s, ("filter-tag", "snippets"));
    click(&mut s, root, egui::PointerButton::Secondary);
    assert!(s.app.tag_menu.is_none());
    click(&mut s, root, egui::PointerButton::Primary);
    finish_sidebar_animation(&mut s);
    assert_eq!(s.app.query, "#snippets");
    assert_eq!(s.app.filter, Filter::Snippets);
    let python = scroll_to_python(&mut s);
    click(&mut s, python, egui::PointerButton::Primary);
    assert_eq!(s.app.query, "#snippets/python");
    s.key(CTRL, Key::N);
    assert_eq!(s.app.draft_tags, "snippets/python");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.has_draft());
    click_label(&mut s, "Новый сниппет");
    let text = "  print('завтра в 10:00')\n- [ ] завтра в 10:30 тест #текст\n";
    s.app.draft.body = text.to_owned();
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows.len(), 1);
    assert_eq!(s.app.rows[0].body, text);
    assert_eq!(s.app.rows[0].tags, ["snippets/python"]);
    assert_eq!(s.app.rows[0].syntax.as_deref(), Some("python"));
    assert_eq!(s.app.query, "#snippets/python");
    assert!(s.app.db.lock().unwrap().tasks().unwrap().is_empty());
    s.app.navigate(Page::Tasks);
    s.app.toggle_tag("#snippets".to_owned());
    assert!(s.app.page == Page::List);
    assert_eq!(s.app.rows.len(), 1);
}

#[test]
fn snippet_language_drop_replaces_language_and_keeps_the_open_draft() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    insert_note(
        &mut s,
        "rule Hello { condition: true }",
        vec!["lab".into(), "snippets/yara".into()],
    );
    assert_eq!(s.app.rows[0].syntax.as_deref(), Some("yara"));
    s.app.select_filter(Filter::Snippets);
    assert_eq!(s.app.rows[0].syntax.as_deref(), Some("yara"));
    s.app.draft.body = "текст черновика".into();
    s.app.draft_tags = "другое".into();
    finish_sidebar_animation(&mut s);
    let arrow = widget_pos(&s, ("expand-tag", "snippets"));
    click(&mut s, arrow, egui::PointerButton::Primary);
    finish_sidebar_animation(&mut s);
    let card = card_pos(&s, 0, "open");
    let target = scroll_to_python(&mut s);
    drag_to(&mut s, card, target, false);
    assert_eq!(s.app.rows[0].syntax.as_deref(), Some("python"));
    assert_eq!(s.app.rows[0].manual_tags(), ["lab", "snippets/python"]);
    s.app.toggle_tag("#snippets/python".into());
    s.key(CTRL, Key::N);
    assert_eq!(s.app.draft.body, "текст черновика");
    assert_eq!(s.app.draft_tags, "другое");
}

#[test]
fn title_input_edits_searches_and_copies_only_the_original_snippet() {
    let mut s = Session::new();
    s.app.toggle_tag("#snippets/python".into());
    s.key(CTRL, Key::N);
    let body = "  #hello\nprint('Привет')\n\n";
    s.event(Event::Paste(body.into()));
    let title = widget_pos(&s, "draft_title");
    click(&mut s, title, egui::PointerButton::Primary);
    s.event(Event::Paste("Пример приветствия".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.ctx.memory(|m| m.has_focus(egui::Id::new("draft"))));
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows[0].snippet_title, "Пример приветствия");
    assert_eq!(s.app.rows[0].body, body);
    assert!(!s.app.has_draft());
    s.key(CTRL, Key::E);
    let title = widget_pos(&s, "edit-title");
    click(&mut s, title, egui::PointerButton::Primary);
    s.key(CTRL, Key::A);
    s.event(Event::Text("Приветствие клиента".into()));
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.confirm == Some(Confirm::DiscardEdit));
    s.key(Modifiers::NONE, Key::Escape);
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows[0].snippet_title, "Приветствие клиента");
    let out = s
        .ctx
        .run(RawInput::default(), |ctx| s.app.copy_selected(ctx));
    assert!(out
        .platform_output
        .commands
        .contains(&egui::OutputCommand::CopyText(body.into())));
    s.app.query = "клиент #snippets".into();
    s.app.filter_changed();
    assert_eq!(s.app.rows[0].body, body);
    s.key(CTRL, Key::E);
    s.app.active_draft().snippet_title.clear();
    s.key(CTRL, Key::Enter);
    assert!(s.app.rows.is_empty());
    s.app.select_filter(Filter::All);
    assert_eq!(s.app.rows[0].body, body);
    assert!(s.app.rows[0].snippet_title.is_empty());
}

fn open_file_library(s: &mut Session, files: Vec<Incoming>) -> i64 {
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "Вложения".into(),
            files,
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.frame(RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1110., 690.),
        )),
        ..Default::default()
    });
    finish_sidebar_animation(s);
    click_label(s, "Файлы");
    assert!(s.app.page == Page::Files);
    id
}

fn painted_text(s: &mut Session, line: &str) -> Option<egui::epaint::TextShape> {
    s.frame(RawInput::default())
        .shapes
        .into_iter()
        .find_map(|item| match item.shape {
            egui::Shape::Text(text) if text.galley.text().contains(line) => Some(text),
            _ => None,
        })
}

fn wait_for_file_text(s: &mut Session, line: &str) -> egui::epaint::TextShape {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(s.app.page == Page::Files);
        if let Some(text) = painted_text(s, line) {
            return text;
        }
        assert!(Instant::now() < deadline, "Missing file text: {line}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn open_highlighted_file(s: &mut Session, id: i64, index: usize, line: &str) {
    let row = ("file-row", id, index);
    let pos = widget_pos(s, row);
    click(s, pos, egui::PointerButton::Primary);
    let text = wait_for_file_text(s, line);
    let row = s.ctx.read_response(egui::Id::new(row)).unwrap();
    assert!(text.pos.x > row.rect.right());
    assert!(text
        .galley
        .job
        .sections
        .windows(2)
        .any(|w| w[0].format.color != w[1].format.color));
}

#[test]
fn file_preview_handles_plain_empty_and_binary_attachments_in_place() {
    let mut s = Session::new();
    let mut files = Vec::new();
    for (name, bytes) in [
        ("README", "Текст без расширения"),
        ("empty.txt", ""),
        ("binary.py", "binary-data\0hidden"),
    ] {
        let path = s.dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        files.push(Incoming::File(path));
    }
    let id = open_file_library(&mut s, files);
    for (position, expected) in [
        "Текст без расширения",
        "Пустой файл",
        "Двоичный файл или неподдерживаемая кодировка",
    ]
    .into_iter()
    .enumerate()
    {
        let pos = widget_pos(&s, ("file-row", id, position));
        click(&mut s, pos, egui::PointerButton::Primary);
        wait_for_file_text(&mut s, expected);
    }
    assert!(painted_text(&mut s, "binary-data").is_none());
    assert!(painted_text(&mut s, "Текст без расширения").is_none());
}

#[test]
fn file_preview_navigates_a_large_log_and_closes_from_the_toolbar() {
    use egui_phosphor::regular as icon;
    let mut s = Session::new();
    let path = s.dir.path().join("archive.log");
    let filler = "0123456789abcdef\n".repeat(3200);
    std::fs::write(
        &path,
        format!("INFO start\n{filler}WARN idle\n{filler}ERROR end"),
    )
    .unwrap();
    let id = open_file_library(&mut s, vec![Incoming::File(path)]);
    open_highlighted_file(&mut s, id, 0, "INFO start");
    for (button, line) in [
        (icon::CARET_RIGHT, "WARN idle"),
        (icon::CARET_LEFT, "INFO start"),
        (icon::CARET_DOUBLE_RIGHT, "ERROR end"),
        (icon::CARET_DOUBLE_LEFT, "INFO start"),
    ] {
        // The sidebar also contains a right-pointing caret.
        let row = widget_pos(&s, ("file-row", id, 0usize));
        let pos = label_pos(&mut s, button, row.x);
        click(&mut s, pos, egui::PointerButton::Primary);
        wait_for_file_text(&mut s, line);
    }
    click_label(&mut s, icon::X);
    assert!(s.app.page == Page::Files);
    assert!(painted_text(&mut s, "INFO start").is_none());
}

#[test]
fn file_preview_switches_attachments_copies_saved_code_and_closes_in_place() {
    let mut s = Session::new();
    let script = s.dir.path().join("example.py");
    let log = s.dir.path().join("service.log");
    let photo = s.dir.path().join("image.bmp");
    let code = "def greet():\r\n    return 'Привет'\r\n";
    std::fs::write(&script, code).unwrap();
    std::fs::write(&log, "ERROR Сервис недоступен").unwrap();
    image::RgbImage::new(20, 30).save(&photo).unwrap();
    let id = open_file_library(
        &mut s,
        vec![
            Incoming::File(script.clone()),
            Incoming::File(log),
            Incoming::File(photo),
        ],
    );
    std::fs::write(script, "changed after import").unwrap();
    open_highlighted_file(&mut s, id, 0, "def greet():");
    let copy = label_pos(&mut s, egui_phosphor::regular::COPY, 0.);
    press_at(&mut s, copy);
    let output = s.event(primary_button(copy, false));
    assert!(output
        .platform_output
        .commands
        .contains(&egui::OutputCommand::CopyText(code.into())));
    open_highlighted_file(&mut s, id, 1, "ERROR Сервис недоступен");
    assert!(painted_text(&mut s, "def greet():").is_none());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.page == Page::Files);
    assert!(painted_text(&mut s, "ERROR Сервис недоступен").is_none());
    let image = widget_pos(&s, ("file-row", id, 2usize));
    click(&mut s, image, egui::PointerButton::Primary);
    assert!(s.app.viewer.is_some());
    assert_eq!(s.app.rows[0].body, "Вложения");
    assert_eq!(
        std::fs::read_to_string(&s.app.rows[0].files[0].path).unwrap(),
        code
    );
}

#[test]
fn file_page_rename_uses_name_without_extension_and_refreshes_library() {
    let mut s = Session::new();
    let log = s.dir.path().join("тестовый.LOG");
    std::fs::write(&log, "INFO server started").unwrap();
    let id = open_file_library(
        &mut s,
        vec![Incoming::Png(vec![0]), Incoming::File(log.clone())],
    );
    assert_eq!(s.app.catalog.files, 2);
    click_label(&mut s, "LOG  1");
    assert_eq!(s.app.file_browser.items.len(), 1);
    open_highlighted_file(&mut s, id, 1, "INFO server started");
    let row = widget_pos(&s, ("file-row", id, 1usize));
    click(&mut s, row, egui::PointerButton::Secondary);
    click_label(&mut s, "Переименовать");
    for _ in 0..3 {
        s.frame(RawInput::default());
    }
    assert!(matches!(s.app.confirm, Some(Confirm::RenameFile(_))));
    assert!(s.ctx.memory(|m| m.has_focus(egui::Id::new("file-name"))));
    s.event(Event::Text("../ошибка".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.confirm.is_some());
    s.key(CTRL, Key::A);
    s.event(Event::Text("сводка".into()));
    s.key(Modifiers::NONE, Key::Enter);
    s.frame(RawInput::default());
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.file_browser.items[0].file.name, "сводка.LOG");
    assert_eq!(s.app.rows[0].files[1].name, "сводка.LOG");
    assert_eq!(std::fs::read_to_string(log).unwrap(), "INFO server started");
    assert!(painted_text(&mut s, "INFO server started").is_some());
    assert_eq!(s.app.catalog.images, 1);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.page == Page::Files && s.app.file_browser.preview.is_none());
    s.key(CTRL, Key::F);
    assert!(s.ctx.memory(|m| m.has_focus(egui::Id::new("files-search"))));
    s.event(Event::Text("тестовый".into()));
    assert!(s.app.file_browser.items.is_empty());
    assert!(painted_text(&mut s, "INFO server started").is_none());
    s.key(CTRL, Key::A);
    s.event(Event::Text("сводка".into()));
    assert_eq!(s.app.file_browser.items.len(), 1);
    open_highlighted_file(&mut s, id, 1, "INFO server started");
    // A direct click can still filter the library with the preview open.
    let search = widget_pos(&s, "files-search");
    click(&mut s, search, egui::PointerButton::Primary);
    s.key(CTRL, Key::A);
    s.event(Event::Text("тестовый".into()));
    assert!(s.app.file_browser.items.is_empty());
    assert!(s.app.file_browser.preview.is_none());
    s.key(CTRL, Key::A);
    s.event(Event::Text("сводка".into()));
    assert_eq!(s.app.file_browser.items.len(), 1);
    open_highlighted_file(&mut s, id, 1, "INFO server started");
    let row = widget_pos(&s, ("file-row", id, 1usize));
    click(&mut s, row, egui::PointerButton::Secondary);
    click_label(&mut s, "Открыть запись");
    assert!(s.app.page == Page::Detail);
    assert_eq!(s.app.rows[s.app.selected].id, id);
}

mod export;
mod fragments;
mod links;
mod log_tools;
mod search;
mod sections;
mod tag_overview;

#[test]
fn crash_recovery_restores_both_editors_and_forgets_cancelled_changes() {
    let mut s = Session::new();
    insert_note(&mut s, "Опубликованная заметка", vec![]);
    let id = s.app.rows[0].id;
    s.app.navigate(Page::Compose);
    s.app.draft.body = "Идея".into();
    let now = Instant::now();
    s.app.autosave(&s.ctx, now);
    s.app.autosave(&s.ctx, now + Duration::from_secs(3));
    s.app.navigate(Page::Detail);
    s.app.edit_selected();
    s.app.active_draft().body = "Правка".into();
    s.app.autosave(&s.ctx, now + Duration::from_secs(5));
    let mut recovered = App::new(
        &eframe::CreationContext::_new_kittest(s.ctx.clone()),
        Store::open(s.dir.path()).unwrap(),
        Location::new(s.dir.path()).unwrap(),
    );
    assert_eq!(recovered.draft.body, "Идея");
    assert_eq!(recovered.active_draft().body, "Правка");
    recovered.finish_edit(&s.ctx);
    assert_eq!(recovered.rows[0].body, "Опубликованная заметка");
    assert!(recovered
        .db
        .lock()
        .unwrap()
        .checkpoint_text(id)
        .unwrap()
        .is_none());
    recovered.reset_draft(&s.ctx);
    assert!(recovered
        .db
        .lock()
        .unwrap()
        .checkpoint_text(0)
        .unwrap()
        .is_none());
}

#[test]
fn ctrl_z_undoes_bulk_tag_and_archive_but_does_not_intercept_text_edits() {
    let mut s = Session::new();
    insert_note(&mut s, "Первая #цель", vec![]);
    insert_note(&mut s, "Вторая", vec![]);
    insert_note(&mut s, "Третья", vec![]);
    let ids = s.app.rows.iter().map(|r| r.id).collect::<Vec<_>>();
    s.app.add_tag_to_entries(&ids, "цель");
    assert!(s.app.rows.iter().all(|r| !r.tags.is_empty()));
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.rows.iter().filter(|r| r.tags.is_empty()).count(), 2);
    s.app.apply_shelf(&ids, ShelfAction::Archive);
    assert!(s.app.rows.is_empty());
    s.app.navigate(Page::Compose);
    s.key(CTRL, Key::Z);
    assert!(s.app.rows.is_empty());
    s.app.navigate(Page::List);
    s.app.undo_action();
    assert_eq!(s.app.rows.len(), 3);
}

#[test]
fn template_reader_and_command_palette_keep_source_and_draft_separate() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1200., 730.);
    let code = "select '{{hostname}}', '{{hostname}}'";
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: code.into(),
            tags: vec!["snippets/sql".into()],
            snippet_title: "Хост".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.app.select_filter(Filter::Snippets);
    s.frame(RawInput::default());
    click_label(&mut s, egui_phosphor::regular::DOTS_THREE);
    click_label(&mut s, "Шаблон");
    assert!(s.app.db.lock().unwrap().template_enabled(id).unwrap());
    click_label(&mut s, egui_phosphor::regular::DOTS_THREE);
    click_label(&mut s, "Заполнить и скопировать");
    assert!(s.app.template_form.is_some());
    s.event(Event::Text("secret".into()));
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.template_form.is_none());
    click_label(&mut s, egui_phosphor::regular::DOTS_THREE);
    click_label(&mut s, "Заполнить и скопировать");
    s.event(Event::Text("web02".into()));
    let output = s.event(Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        modifiers: Modifiers::NONE,
        pressed: true,
        repeat: false,
    });
    s.event(Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        modifiers: Modifiers::NONE,
        pressed: false,
        repeat: false,
    });
    assert!(output
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd,
        egui::OutputCommand::CopyText(text) if text == "select 'web02', 'web02'")));
    assert_eq!(s.app.rows[0].body, code);
    s.app.select_filter(Filter::Notes);
    s.app.navigate(Page::Compose);
    s.frame(RawInput::default());
    s.event(Event::Text("Тест ".into()));
    s.key(CTRL, Key::K);
    s.event(Event::Text("Хост".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.template_form.is_some());
    s.frame(RawInput::default());
    s.key(CTRL, Key::Enter);
    assert!(s.app.page == Page::Compose && s.app.template_form.is_some());
    assert_eq!(s.app.draft.body, "Тест ");
    s.event(Event::Text("web01".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.template_form.is_none());
    assert_eq!(s.app.draft.body, "Тест select 'web01', 'web01'");
}

#[test]
fn command_palette_filters_opens_and_inserts_only_raw_snippet_text() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1200., 730.);
    let id = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "print(42)".into(),
            tags: vec!["snippets/python".into()],
            snippet_title: "Космос".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.key(CTRL, Key::K);
    assert!(s.app.commands.is_some());
    s.event(Event::Text("Космос".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.filter, Filter::All);
    assert_eq!(s.app.rows[s.app.selected].id, id);
    s.app.select_filter(Filter::Notes);
    s.app.navigate(Page::Compose);
    s.frame(RawInput::default());
    s.event(Event::Text("Тест ".into()));
    s.key(CTRL, Key::K);
    s.event(Event::Text("космос".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.app.draft.body, "Тест print(42)");
    s.key(CTRL, Key::K);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.commands.is_none());
    assert!(s.app.page == Page::Compose);
}

#[test]
fn switch_and_pin_tabs_independent_of_ranking_and_shelves() {
    let mut s = Session::new();
    insert_note(&mut s, "Зима", vec![]);
    insert_note(&mut s, "Лето", vec![]);
    let a = s.app.rows[0].id;
    let b = s.app.rows[1].id;
    s.app.open_tab(a);
    s.app.open_tab(b);
    s.key(CTRL, Key::Tab);
    assert_eq!(s.app.rows[s.app.selected].id, a);
    s.app.db.lock().unwrap().pin_tab(a, true).unwrap();
    s.app.tabs = Default::default();
    s.app.sync_tabs();
    s.app.open_tab(b);
    s.key(CTRL, Key::Tab);
    assert_eq!(s.app.rows[s.app.selected].id, a);
    s.app.apply_shelf(&[a], ShelfAction::Trash);
    assert!(s.app.db.lock().unwrap().pinned_tabs().unwrap().is_empty());
    s.app.apply_shelf(&[a], ShelfAction::Restore);
    s.app.open_tab(a);
    s.key(CTRL, Key::W);
    assert!(s.app.db.lock().unwrap().pinned_tabs().unwrap().is_empty());
    assert_eq!(s.app.rows[s.app.selected].id, b);
}

#[test]
fn focus_mode_temporarily_hides_panels_without_discarding_editor() {
    let mut s = Session::new();
    s.app.navigate(Page::Compose);
    s.app.draft.body = "Черновик".to_owned();
    s.key(Modifiers::NONE, Key::F11);
    assert!(s.app.focus_mode);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app.focus_mode);
    assert!(s.app.page == Page::Compose);
    assert_eq!(s.app.draft.body, "Черновик");
    assert!(s.app.set_density(true));
    assert!(Location::new(s.dir.path()).unwrap().compact_list());
}

#[test]
fn palette_guards_the_underlying_selection_and_editor() {
    let mut s = Session::new();
    insert_note(&mut s, "Строка", vec![]);
    s.key(CTRL, Key::K);
    assert!(s.app.commands.is_some());
    insert_note(&mut s, "Новая запись", vec![]);
    assert!(s.app.commands.is_none());
    s.app.navigate(Page::Compose);
    s.app.draft.body = "Черновик".into();
    s.key(CTRL, Key::K);
    s.key(CTRL, Key::Enter);
    assert!(s.app.commands.is_some());
    s.frame(RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(s.dir.path().join("input.log")),
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(s.app.draft.files.is_empty());
    assert_eq!(s.app.draft.body, "Черновик");
    assert_eq!(s.app.rows.len(), 2);
}

#[test]
fn editing_tags_blocks_storage_switches() {
    let mut s = Session::new();
    insert_note(&mut s, "С тегами", vec![]);
    s.app.edit_tags = true;
    s.app.detail_tags = "новый тег".into();
    let dest = tempfile::tempdir().unwrap();
    s.app.open_settings();
    s.app.settings.destination = Some(dest.path().into());
    s.app.start_move();
    assert!(!s.app.moving());
    s.app.storage_operation(super::backups::Operation::Restore {
        source: dest.path().join("backup"),
        parent: dest.path().into(),
    });
    assert!(!s.app.backups.running());
    assert!(s.app.backups.error.is_some());
    assert_eq!(s.app.detail_tags, "новый тег");
}

#[test]
fn recent_items_include_standalone_objects_opened_from_finder() {
    use stash::store::links::Target;
    let mut s = Session::new();
    let path = s.dir.path().join("one.log");
    std::fs::write(&path, "hello").unwrap();
    let file = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            files: vec![Incoming::File(path)],
            ..Default::default()
        })
        .unwrap();
    let task = s
        .app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "- [ ] Проверка".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    s.app.open_result(&s.ctx, "".into(), file);
    s.app.open_result(&s.ctx, "".into(), task);
    let recent = s.app.db.lock().unwrap().recent_items().unwrap().0;
    assert!(
        matches!(recent.as_slice(),[Target::Task(t,_),Target::File(f,0)] if *t==task&&*f==file)
    );
}

#[test]
fn stars_and_undo_preserve_the_link_snapshot_across_filters() {
    let mut s = Session::new();
    insert_note(&mut s, "Текст", vec![]);
    let links = s.app.links.clone();
    s.app.star(0);
    assert_eq!(s.app.catalog.starred, 1);
    assert!(s.app.rows[0].starred);
    s.app.select_filter(Filter::Starred);
    s.app.star(0);
    assert_eq!(s.app.catalog.starred, 0);
    assert!(s.app.rows.is_empty());
    s.app.undo_action();
    assert_eq!(s.app.catalog.starred, 1);
    assert!(s.app.rows[0].starred);
    assert!(Arc::ptr_eq(&links, &s.app.links));
}

#[test]
fn old_link_keeps_one_body_and_bounded_neighbours() {
    let mut s = Session::new();
    let text = format!("{}🙂\0текст после границы", "a".repeat(1023));
    {
        // This test exercises page navigation. Seed all pages in one durable
        // transaction instead of flushing 216 independent saves on Windows.
        let mut db = rusqlite::Connection::open(s.dir.path().join("stash.sqlite3")).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<216)
             INSERT INTO entries(id,starred,manual_tag_count) SELECT i,0,0 FROM n",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO content(rowid,body,tags,file_text,tag_keys,snippet_title)
             SELECT id,?1 || ' ' || id,'','','','' FROM entries",
            [&text],
        )
        .unwrap();
        tx.commit().unwrap();
        s.app
            .db
            .lock()
            .unwrap()
            .set_note_pin(5, None, true)
            .unwrap();
    }
    s.app.changed();
    s.app.open_target(stash::store::links::Target::Note(4));
    assert!(s.app.rows.len() <= PAGE_SIZE && s.app.first_row.is_some());
    assert_eq!(s.app.rows.iter().filter(|r| r.has_full_body()).count(), 1);
    assert_eq!(s.app.rows[s.app.selected].body, format!("{text} 4"));
    s.app.load_newer();
    s.app.load_newer();
    assert!(s.app.first_row.is_none());
    assert_eq!(s.app.rows.len(), 216);
    assert_eq!(s.app.rows[0].id, 5);
    assert_eq!(s.app.rows[s.app.selected].id, 4);
    s.app.click_note(0, Modifiers::NONE);
    assert_eq!(s.app.rows[0].body, format!("{text} 5"));
    assert_eq!(s.app.rows.iter().filter(|r| r.has_full_body()).count(), 1);
    s.app.edit_selected();
    assert_eq!(s.app.active_draft().body, format!("{text} 5"));
}

#[test]
fn stale_editor_keeps_unsaved_text_and_newer_attachment() {
    let mut s = Session::new();
    s.app.draft.body = "Исходная".into();
    s.app.save(&s.ctx);
    let id = s.app.rows[0].id;
    s.key(CTRL, Key::E);
    s.app.active_draft().body = "Не потерять".into();
    let mut other = Store::open(s.dir.path()).unwrap();
    other
        .append_quick(
            id,
            &Draft {
                body: "Из другого окна".into(),
                files: vec![Incoming::Png(vec![5])],
                ..Default::default()
            },
        )
        .unwrap();
    s.key(CTRL, Key::Enter);
    assert!(s.app.editing());
    assert_eq!(s.app.active_draft().body, "Не потерять");
    assert!(s.app.errors.iter().any(|e| e.contains("изменилась")));
    let entry = other.search("", false, 1).unwrap().remove(0);
    assert_eq!(entry.body, "Исходная\nИз другого окна");
    assert_eq!(std::fs::read(&entry.files[0].path).unwrap(), [5]);
}

#[test]
fn idle_editor_disarms_autosave_and_hiding_flushes_new_input() {
    let mut s = Session::new();
    s.app.navigate(Page::Compose);
    s.frame(RawInput::default());
    s.event(Event::Text("Один".into()));
    assert!(s.app.autosave_pending());
    s.app
        .autosave(&s.ctx, Instant::now() + Duration::from_secs(2));
    s.frame(RawInput::default());
    assert!(!s.app.autosave_pending());
    s.event(Event::Text(" два".into()));
    assert!(s.app.autosave_pending());
    s.app.hide(&s.ctx);
    assert!(!s.app.autosave_pending());
    let id = s.app.edit.as_ref().unwrap().original.id;
    assert!(s
        .app
        .db
        .lock()
        .unwrap()
        .checkpoint_text(0)
        .unwrap()
        .is_none());
    assert_eq!(
        s.app.db.lock().unwrap().editor_entry(id).unwrap().body,
        "Один два"
    );
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.catalog.count, 1);
    assert!(s.frame(RawInput::default()).shapes.is_empty());
    assert_eq!(s.app.active_draft().body, "Один два");
}

#[test]
fn tray_wakes_for_reminders_and_popups_without_drawing_the_library() {
    let mut s = Session::new();
    s.app.hide(&s.ctx);
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "- [ ] Напомнить @due(2020-01-02T10:00)".into(),
            ..Default::default()
        })
        .unwrap();
    s.app.changed();
    let output = s.frame(RawInput::default());
    assert!(output.shapes.is_empty());
    assert_eq!(s.app.reminders.len(), 1);
    s.app.quick.open();
    let output = s.frame(RawInput::default());
    assert!(!output.shapes.is_empty());
    assert!(s.app.hidden && s.app.quick.visible());
    s.app.quick.dismiss(&s.ctx);
    assert!(s.frame(RawInput::default()).shapes.is_empty());
    assert_eq!(s.app.reminders.len(), 1);
}

#[test]
fn transforms_selection_in_editor_with_preview_cancel_and_undo() {
    use egui::text::{CCursor, CCursorRange};
    let mut s = Session::new();
    resize_main_window(&mut s, 1200., 730.);
    s.key(CTRL, Key::N);
    let text = "Я 🙂 abc тест";
    s.event(Event::Text(text.into()));
    let id = egui::Id::new("draft");
    let mut state = egui::TextEdit::load_state(&s.ctx, id).unwrap();
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(4), CCursor::new(7))));
    state.store(&s.ctx, id);
    let preview = |s: &mut Session| {
        s.key(CTRL, Key::K);
        s.event(Event::Text("Кодировать в Base64".into()));
        s.key(Modifiers::NONE, Key::Enter);
        assert!(s.app.transform.is_some());
        assert_eq!(s.app.draft.body, text);
    };
    preview(&mut s);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.transform.is_none());
    assert_eq!(s.app.draft.body, text);
    preview(&mut s);
    await_transform(&mut s);
    s.key(CTRL | Modifiers::SHIFT, Key::Enter);
    assert!(s.app.page == Page::Compose && s.app.rows.is_empty());
    assert_eq!(s.app.draft.body, "Я 🙂 YWJj тест");
    // Let egui retire the modal layer and return focus to the editor.
    s.frame(RawInput::default());
    assert!(s.ctx.memory(|m| m.has_focus(id)));
    s.key(CTRL, Key::Z);
    assert_eq!(s.app.draft.body, text);
}

#[test]
fn transforms_reader_copy_is_explicit_and_never_replaces_saved_text() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1200., 730.);
    insert_note(&mut s, "YWJj", vec![]);
    s.key(CTRL, Key::K);
    s.event(Event::Text("Декодировать Base64".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.transform.is_some());
    s.key(CTRL | Modifiers::SHIFT, Key::Enter);
    assert!(s.app.transform.is_some());
    await_transform(&mut s);
    let result = s.event(Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: CTRL,
    });
    assert!(result
        .platform_output
        .commands
        .contains(&egui::OutputCommand::CopyText("abc".into())));
    assert!(s.app.transform.is_none());
    assert_eq!(s.app.rows[0].body, "YWJj");
    assert!(!s.app.has_draft());
}

#[test]
fn transforms_right_click_uses_selected_text_and_only_changes_the_draft() {
    fn select(s: &mut Session, text: &str, from: usize, to: usize) -> egui::Pos2 {
        let shape = s
            .frame(RawInput::default())
            .shapes
            .into_iter()
            .filter_map(|item| match item.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some(t),
                _ => None,
            })
            .max_by_key(|t| t.pos.x as i32)
            .expect("reader text");
        let at = |i| {
            shape.pos
                + shape
                    .galley
                    .pos_from_ccursor(egui::text::CCursor::new(i))
                    .center()
                    .to_vec2()
        };
        let start = at(from);
        let end = at(to);
        drag_to(s, start, end, false);
        at(from + 1)
    }

    let mut s = Session::new();
    insert_note(&mut s, "Было", vec![]);
    s.key(CTRL, Key::E);
    s.key(CTRL, Key::A);
    let body = "Проверь код завтра.";
    s.event(Event::Text(body.into()));
    s.frame(RawInput::default());
    let pos = select(&mut s, body, 8, 11);
    click(&mut s, pos, egui::PointerButton::Secondary);
    click_label(&mut s, "Преобразовать текст…");
    assert!(s.app.transform.is_some());
    await_transform(&mut s);
    click_label(&mut s, "Заменить выделение");
    assert!(s.app.transform.is_none());
    assert_eq!(s.app.active_draft().body, "Проверь 0LrQvtC0 завтра.");
    assert_eq!(
        s.app.db.lock().unwrap().search("", false, 1).unwrap()[0].body,
        "Было"
    );
}

fn await_transform(s: &mut Session) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.app.transform.as_ref().unwrap().result().is_none() {
        assert!(Instant::now() < deadline, "no preview");
        thread::sleep(Duration::from_millis(2));
        s.frame(RawInput::default());
    }
    s.frame(RawInput::default());
}

#[test]
fn transforms_regex_typing_updates_the_preview_without_mutating_the_draft() {
    let mut s = Session::new();
    s.key(CTRL, Key::N);
    s.event(Event::Text("x1 x2".into()));
    s.key(CTRL, Key::K);
    s.event(Event::Text("regex".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.transform.is_some());
    s.frame(RawInput::default());
    s.event(Event::Text(r"\d".into()));
    await_transform(&mut s);
    assert_eq!(
        s.app
            .transform
            .as_ref()
            .unwrap()
            .result()
            .unwrap()
            .as_deref()
            .unwrap(),
        "x x"
    );
    assert_eq!(s.app.draft.body, "x1 x2");
    s.key(CTRL | Modifiers::SHIFT, Key::Enter);
    assert_eq!(s.app.draft.body, "x x");
}

#[test]
fn file_tags_dialog_completes_updates_filters_and_undoes_one_file() {
    let mut s = Session::new();
    s.app
        .db
        .lock()
        .unwrap()
        .insert(&Draft {
            body: "Встреча #проект".into(),
            ..Default::default()
        })
        .unwrap();
    let id = open_file_library(&mut s, vec![Incoming::Png(vec![1]); 2]);
    let edit = |s: &mut Session| {
        s.frame(RawInput::default());
        let row = widget_pos(s, ("file-row", id, 1usize));
        click(s, row, egui::PointerButton::Secondary);
        click_label(s, "Теги файла");
        for _ in 0..3 {
            s.frame(RawInput::default());
        }
        assert!(matches!(s.app.confirm, Some(Confirm::FileTags(_))));
        assert!(s
            .ctx
            .memory(|m| m.has_focus(egui::Id::new("file-tag-input"))));
    };
    edit(&mut s);
    s.event(Event::Text("#про".into()));
    s.key(Modifiers::NONE, Key::Enter);
    assert!(s.app.confirm.is_some());
    s.event(Event::Text(" #картинка".into()));
    s.key(Modifiers::NONE, Key::Enter);
    s.frame(RawInput::default());
    assert!(s.app.confirm.is_none());
    assert_eq!(s.app.file_browser.items[1].tags, ["проект", "картинка"]);
    assert!(s.app.file_browser.items[0].tags.is_empty());
    assert!(s.app.catalog.contains_tag("картинка"));
    assert!(s.app.rows[0].tags.is_empty());
    s.key(CTRL, Key::F);
    s.event(Event::Text("#картинка".into()));
    assert_eq!(s.app.file_browser.items.len(), 1);
    assert_eq!(s.app.file_browser.items[0].position, 1);
    edit(&mut s);
    click_label(&mut s, "Убрать все");
    click_label(&mut s, "Применить");
    s.frame(RawInput::default());
    assert!(s.app.file_browser.items.is_empty());
    s.app.undo_action();
    s.frame(RawInput::default());
    assert_eq!(s.app.file_browser.items.len(), 1);
    assert!(s.app.errors.is_empty(), "{:?}", s.app.errors);
}
