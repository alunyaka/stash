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
    assert!(s.app.page == Page::Compose && !s.app.errors.is_empty());
    assert!(s.app.rows.is_empty());
    assert_eq!(s.app.draft.body, "Описание");
    assert_eq!(s.app.draft.files.len(), 1);
    std::fs::write(path, "timeout").unwrap();
    s.key(CTRL, Key::Enter);
    assert_eq!(s.app.rows[0].files.len(), 1);
    assert!(s.app.errors.is_empty());
    assert!(!s.app.has_draft());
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
    assert_eq!(s.app.catalog.tags.len(), 1);
    assert_eq!(s.app.catalog.tags[0].1, 2);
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
    assert_eq!(s.app.catalog.count, 2);
    assert!(s.app.rows[0].files[0].path.is_file());
    assert!(s.app.errors.is_empty());
}
