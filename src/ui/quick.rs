//! The quick editor owns its text, files and native window independently of the library.
mod destination;
use super::*;
use crate::{
    app::{imports::ImportJob, parse_tags},
    store::{tasks, Draft, Incoming, SaveTo, Store},
};
use std::borrow::Cow;

#[derive(Default)]
pub struct Quick {
    pub(crate) record_paths: bool,
    import: Option<ImportJob>,
    visible: bool,
    activate: bool,
    as_task: bool,
    destination: destination::Destination,
    blocked_note: Option<i64>,
    note: QuickDraft,
    task: QuickDraft,
    #[cfg(windows)]
    native: crate::desktop::QuickWindow,
}

#[derive(Default)]
struct QuickDraft {
    confirm_clear: bool,
    task_disabled: bool,
    draft: Draft,
    tags: String,
    previews: Previews,
    error: Option<String>,
}

impl QuickDraft {
    fn attach(&mut self, ctx: &Context, body_id: Id, as_task: bool, files: Vec<Incoming>) {
        if files.is_empty() {
            return;
        }
        if as_task || note_syntax::snippet(&self.draft.body, &self.tags).is_some() {
            self.draft.files.extend(files);
        } else if let Err(err) = attachment::insert_inline(ctx, body_id, &mut self.draft, files) {
            self.error = Some(err.to_string());
        }
    }

    fn has_draft(&self) -> bool {
        !self.draft.body.is_empty()
            || !self.draft.snippet_title.is_empty()
            || !self.draft.files.is_empty()
            || self.draft.starred
            || !self.tags.is_empty()
    }

    fn prepare(&mut self, as_task: bool) -> Option<Draft> {
        let now = chrono::Local::now().naive_local();
        let mut tags = parse_tags(&self.tags);
        let body = if as_task {
            let source = task_markdown(self.draft.body.trim_start());
            if stash::snippets::language(&source, &tags).is_some() {
                self.error = Some("Для задачи уберите тег #snippets или его вложенный тег.".into());
                return None;
            }
            tasks::assign(&mut tags);
            let body = task_input::prepare(&source, None, false, now);
            if tasks::parse(0, &body, &[])
                .first()
                .is_none_or(|t| t.title.is_empty())
            {
                self.error = Some("Введите название задачи".into());
                return None;
            }
            body
        } else if stash::snippets::language(&self.draft.body, &tags).is_some() {
            self.draft.body.clone()
        } else {
            let body = tasks::prepare_entry(&self.draft.body, &tags);
            task_input::prepare(&body, None, !self.task_disabled, now)
        };
        Some(Draft {
            body,
            snippet_title: self.draft.snippet_title.clone(),
            tags,
            starred: self.draft.starred,
            files: std::mem::take(&mut self.draft.files),
            inline: self.draft.inline.clone(),
        })
    }
}

impl Quick {
    pub(crate) fn visible(&self) -> bool {
        self.visible
    }

    pub(crate) fn set_remember_minutes(&mut self, minutes: u32) {
        self.destination.set_minutes(minutes);
    }

    pub fn rebase_files(&mut self, old: &std::path::Path, new: &std::path::Path) {
        self.note.draft.rebase_files(old, new);
        self.task.draft.rebase_files(old, new);
    }

    pub(crate) fn files(&self) -> impl Iterator<Item = &Incoming> {
        self.note.draft.files.iter().chain(&self.task.draft.files)
    }

    pub(crate) fn importing(&self) -> bool {
        self.import.is_some()
    }

    pub(crate) fn import_progress(&self, ctx: &Context) {
        if let Some(job) = &self.import {
            job.progress(ctx);
        }
    }

    pub fn has_draft(&self) -> bool {
        self.importing() || self.note.has_draft() || self.task.has_draft()
    }

    fn current(&mut self) -> &mut QuickDraft {
        if self.as_task {
            &mut self.task
        } else {
            &mut self.note
        }
    }

    // Each draft owns its text selection and undo history, including while the
    // same native popup switches modes without closing.
    fn fields(&self) -> [Id; 2] {
        if self.as_task {
            [Id::new("quick-task-body"), Id::new("quick-task-tags")]
        } else {
            [Id::new("quick-body"), Id::new("quick-tags")]
        }
    }

    fn reset_fields(ctx: &Context, [body, tags]: [Id; 2]) {
        for id in [body, tags, body.with("title")] {
            eframe::egui::text_edit::TextEditState::default().store(ctx, id);
        }
    }

    #[cfg(any(windows, test))]
    pub fn open(&mut self) {
        self.show(false);
    }

    #[cfg(any(windows, test))]
    pub fn open_task(&mut self) {
        self.show(true);
    }

    #[cfg(any(windows, test))]
    fn show(&mut self, as_task: bool) {
        #[cfg(windows)]
        self.native.prepare();
        self.current().confirm_clear = false;
        self.as_task = as_task;
        self.visible = true;
        self.activate = true;
    }

    pub fn dismiss(&mut self, ctx: &Context) {
        if !self.visible || self.importing() {
            return;
        }
        self.current().confirm_clear = false;
        self.visible = false;
        self.activate = false;
        #[cfg(windows)]
        self.native.close();
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn save(&mut self, db: &mut Store, ctx: &Context) -> bool {
        if self.importing() {
            return false;
        }
        let as_task = self.as_task;
        let target =
            if !as_task && note_syntax::snippet(&self.note.draft.body, &self.note.tags).is_none() {
                self.destination.id()
            } else {
                None
            };
        if target.is_some() && self.blocked_note == target {
            self.note.error = Some(
                "Завершите редактирование этой заметки в основном окне или выберите другую.".into(),
            );
            return false;
        }
        let Some(saved) = self.current().prepare(as_task) else {
            return false;
        };
        if !saved.files.is_empty() {
            let destination = target.map_or(SaveTo::New, SaveTo::Append);
            match ImportJob::start(db, ctx, destination, saved, self.record_paths) {
                Ok(job) => self.import = Some(job),
                Err((files, err)) => {
                    self.current().draft.files = files;
                    self.current().error = Some(format!("{err:#}"));
                }
            }
            return false;
        }
        let result = match target {
            Some(id) => db.append_quick(id, &saved),
            None => db.insert(&saved).map(|_| ()),
        };
        self.saved(ctx, target.is_some(), result)
    }

    fn poll_import(&mut self, db: &mut Store, ctx: &Context) -> bool {
        let Some(result) = self.import.as_ref().and_then(|job| job.poll(db, None)) else {
            return false;
        };
        let job = self.import.take().unwrap();
        let appended = matches!(job.destination, SaveTo::Append(_));
        if result.is_err() {
            self.current().draft.files = job.files();
        }
        self.saved(ctx, appended, result.map(|_| ()))
    }

    fn saved(&mut self, ctx: &Context, appended: bool, result: anyhow::Result<()>) -> bool {
        if let Err(err) = result {
            self.current().error = Some(format!("{err:#}"));
            return false;
        }
        *self.current() = QuickDraft::default();
        if appended {
            self.destination.remember();
        }
        self.dismiss(ctx);
        Self::reset_fields(ctx, self.fields());
        true
    }

    fn draw(&mut self, ctx: &Context, db: &mut Store, tags: &[(String, usize)]) -> bool {
        if self.importing() {
            #[cfg(windows)]
            let _ = crate::desktop::take_quick_paste();
            self.import_progress(ctx);
            return self.poll_import(db, ctx);
        }
        let [body_id, tags_id] = self.fields();
        let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let close_picker = escape && ctx.memory(|m| m.any_popup_open());
        if ctx.input(|i| i.viewport().close_requested())
            || (escape && !close_picker && !suggest::dismiss_suggestions(ctx))
        {
            self.dismiss(ctx);
            return false;
        }
        let activate = std::mem::take(&mut self.activate);
        if activate {
            #[cfg(windows)]
            self.native.activate();
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if activate || close_picker {
            ctx.memory_mut(|m| {
                m.close_popup();
                m.request_focus(body_id);
            });
        }
        let as_task = self.as_task;
        if activate && !as_task {
            if let Err(err) = self.destination.reopen(db, Instant::now()) {
                self.note.error = Some(err.to_string());
            }
        }
        let current = if as_task {
            &mut self.task
        } else {
            &mut self.note
        };
        let destination = &mut self.destination;
        #[cfg(windows)]
        if let Some(paste) = crate::desktop::take_quick_paste() {
            match paste {
                Ok(files) => current.attach(ctx, body_id, as_task, files),
                Err(e) => current.error = Some(e),
            }
        }
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|d| d.path.clone().map(Incoming::File))
                .collect()
        });
        current.attach(ctx, body_id, as_task, dropped);
        let snippet = note_syntax::snippet(&current.draft.body, &current.tags);
        let colors = palette(ctx);
        let mut submit = ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter))
            && !ctx.memory(|m| m.is_popup_open(destination::popup_id()));
        let mut cancel = false;
        CentralPanel::default()
            .frame(popup_frame(ctx, colors))
            .show(ctx, |ui| {
                let mut focus_code = false;
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal(|ui| {
                    let (badge, _) = ui.allocate_exact_size(vec2(33., 33.), Sense::hover());
                    ui.painter().rect_filled(badge, 10, colors.tint);
                    ui.painter().text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        if as_task {
                            icon::CHECK_SQUARE
                        } else if snippet.is_some() {
                            icon::CODE
                        } else {
                            icon::NOTE_PENCIL
                        },
                        FontId::proportional(21.),
                        colors.accent,
                    );
                    if snippet.is_some() && !as_task && !current.confirm_clear {
                        // Reuse the header so even with attachments the small
                        // popup keeps the same amount of room for the source.
                        let response = note_syntax::title_field(
                            ui,
                            body_id.with("title"),
                            &mut current.draft.snippet_title,
                            ui.available_width() - 140.,
                            true,
                        );
                        focus_code =
                            response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    } else if !as_task && !current.confirm_clear {
                        let now = chrono::Local::now().naive_local();
                        let suggestion = task_input::suggest(&current.draft.body, now);
                        if destination.show(ui, db, suggestion.is_some(), colors) {
                            current.error = None;
                            focus_code = true;
                        }
                        if let Some(suggestion) = suggestion {
                            task_input::badge(
                                ui,
                                &suggestion,
                                &mut current.task_disabled,
                                now.date(),
                            );
                        }
                    } else {
                        ui.label(bold(
                            if as_task {
                                "Новая задача"
                            } else if snippet.is_some() {
                                "Сниппет"
                            } else {
                                "Быстрая запись"
                            },
                            17.,
                        ));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if tool(
                            ui,
                            icon::X,
                            "Скрыть и оставить черновик · Esc",
                            colors.muted,
                        )
                        .clicked()
                        {
                            cancel = true;
                        }
                        if star(ui, current.draft.starred).clicked() {
                            current.draft.starred = !current.draft.starred;
                        }
                        if current.confirm_clear {
                            if compact_button(ui, "Отмена").clicked() {
                                current.confirm_clear = false;
                            }
                            if compact_danger(ui, "Очистить").clicked() {
                                *current = QuickDraft::default();
                                Self::reset_fields(ctx, [body_id, tags_id]);
                                ctx.memory_mut(|m| m.request_focus(body_id));
                            }
                        } else {
                            if current.has_draft()
                                && tool(ui, icon::TRASH, "Очистить черновик", colors.muted)
                                    .clicked()
                            {
                                current.confirm_clear = true;
                            }
                            if !as_task
                                && snippet.is_none()
                                && tool(ui, icon::CHECK_SQUARE, "Добавить задачу", colors.muted)
                                    .clicked()
                            {
                                editor::insert_task(ctx, body_id, &mut current.draft.body);
                            }
                        }
                    });
                });
                if let Some(msg) = current.error.as_ref() {
                    ui.add(Label::new(RichText::new(msg).size(13.).color(colors.red)).truncate());
                }
                let files = !current.draft.files.is_empty()
                    && (as_task
                        || snippet.is_some()
                        || attachment::has_footer(ctx, &current.draft));
                ui.add_space(6.);
                let h = (ui.available_height() - if files { 113. } else { 61. }).max(44.);
                ScrollArea::vertical()
                    .id_salt(body_id)
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let response = if as_task {
                            task_field(ui, body_id, &mut current.draft.body, tags, h)
                        } else if let Some(snippet) = snippet {
                            note_syntax::editor(
                                ui,
                                body_id,
                                &mut current.draft.body,
                                snippet,
                                h,
                                tags,
                            )
                        } else {
                            attachment::editor(
                                ui,
                                body_id,
                                &mut current.draft,
                                &[],
                                &mut current.previews,
                                tags,
                                suggest::Body {
                                    height: h,
                                    font: fonts::note(ui.ctx(), 18., false),
                                    hint: "Текст, #тег, скриншот или / для вставки блока…",
                                    previous: None,
                                    auto: !current.task_disabled,
                                },
                            )
                        };
                        if focus_code {
                            response.request_focus();
                        }
                        if response.changed() {
                            current.error = None;
                            if current.draft.body.is_empty() {
                                current.task_disabled = false;
                            }
                            ctx.request_repaint();
                        }
                    });
                if files {
                    attachment::footer(
                        ui,
                        body_id,
                        &mut current.draft,
                        &[],
                        &mut current.previews,
                        44.,
                        as_task || snippet.is_some(),
                    );
                }
                ui.separator();
                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if tool(ui, icon::PAPERCLIP, "Прикрепить файлы", colors.muted).clicked()
                    {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            current.attach(
                                ctx,
                                body_id,
                                as_task,
                                files.into_iter().map(Incoming::File).collect(),
                            );
                        }
                    }
                    if !as_task && note_syntax::tag_menu(ui, &mut current.tags) {
                        current.error = None;
                        ctx.memory_mut(|m| m.request_focus(body_id));
                    }
                    if editor::tag_field(
                        ui,
                        tags_id,
                        &mut current.tags,
                        ui.available_width() - 278.,
                        colors,
                        tags,
                        as_task,
                    )
                    .changed()
                    {
                        current.error = None;
                        ctx.request_repaint();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let valid = !current.draft.body.trim().is_empty()
                            || (!as_task && !current.draft.files.is_empty());
                        let action = if !as_task && snippet.is_none() && destination.id().is_some()
                        {
                            "Дополнить"
                        } else {
                            "Сохранить"
                        };
                        submit |= ui
                            .add_enabled_ui(valid, |ui| primary(ui, action))
                            .inner
                            .clicked();
                        submit |= ui
                            .add_enabled_ui(valid, |ui| keycap(ui, "Ctrl + Enter"))
                            .inner
                            .clicked();
                    });
                });
            });
        if cancel {
            self.dismiss(ctx);
            return false;
        }
        submit && self.save(db, ctx)
    }
}

// The checkbox is implicit in the task popup. Reuse explicit checklist parsing
// for dates without a clock, priorities and recurrences, and accept pasted lists.
fn task_markdown(text: &str) -> Cow<'_, str> {
    if tasks::lines(text.lines().next().unwrap_or_default())
        .next()
        .is_some()
    {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(format!("- [ ] {text}"))
    }
}

fn task_field(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    tags: &[(String, usize)],
    height: f32,
) -> Response {
    suggest::field(
        ui,
        id,
        text,
        suggest::Source::TaskTitle,
        tags,
        |ui, buffer| {
            let now = chrono::Local::now().naive_local();
            let font = fonts::note(ui.ctx(), 18., false);
            let mut layouter = |ui: &Ui, text: &str, width: f32| {
                let mut spans = Vec::new();
                if text.len() <= 64 * 1024 {
                    let input = task_markdown(text);
                    let prefix = input.len() - text.len();
                    spans = task_input::spans(&input, None, false, now);
                    for span in &mut spans {
                        span.start -= prefix;
                        span.end -= prefix;
                    }
                }
                task_input::highlight(ui, text, width, font.clone(), &spans)
            };
            TextEdit::multiline(buffer)
                .id(id)
                .frame(false)
                .font(font.clone())
                .layouter(&mut layouter)
                .min_size(vec2(ui.available_width(), height))
                .desired_width(f32::INFINITY)
                .hint_text(
                    RichText::new("Завтра в 10:00 созвон с коллегой #работа")
                        .color(palette(ui.ctx()).muted),
                )
                .show(ui)
        },
    )
}

pub fn quick_window(
    quick: &mut Quick,
    db: &mut Store,
    ctx: &Context,
    tags: &[(String, usize)],
    blocked_note: Option<i64>,
) -> bool {
    quick.blocked_note = blocked_note;
    if !quick.visible {
        return false;
    }
    let builder = ViewportBuilder::default()
        .with_title("Stash — Быстрая запись")
        .with_taskbar(false)
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_always_on_top()
        .with_drag_and_drop(true)
        .with_inner_size([620., 262.]);
    ctx.show_viewport_immediate(ViewportId::from_hash_of("quick"), builder, |ctx, _| {
        quick.draw(ctx, db, tags)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save_with_files(quick: &mut Quick, store: &mut Store, ctx: &Context) -> bool {
        assert!(!quick.save(store, ctx));
        assert!(quick.importing() && quick.has_draft());
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut saved = false;
        while quick.importing() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            saved = quick.poll_import(store, ctx);
        }
        saved
    }

    #[test]
    fn quick_save_with_files_finishes_once_from_the_main_event_loop() {
        use eframe::App as _;
        let tmp = tempfile::tempdir().unwrap();
        let db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut app = crate::app::App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            db,
            stash::location::Location::new(tmp.path()).unwrap(),
        );
        app.quick.open_task();
        app.quick.task.draft = Draft {
            body: "Проверить".into(),
            files: vec![Incoming::Png(vec![7])],
            ..Default::default()
        };
        assert!(!app.quick.save(&mut app.db.lock().unwrap(), &ctx));
        assert!(app.moving());
        app.quick.dismiss(&ctx);
        assert!(app.quick.visible);
        assert!(!app.quick.save(&mut app.db.lock().unwrap(), &ctx));
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while app.quick.importing() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            let _ = ctx.run(RawInput::default(), |ctx| {
                app.update(ctx, &mut eframe::Frame::_new_kittest())
            });
        }
        assert!(!app.quick.visible && !app.quick.has_draft());
        assert_eq!(app.catalog.count, 1);
        assert_eq!(app.catalog.files, 1);
        assert_eq!(
            app.db.lock().unwrap().tasks().unwrap()[0].title,
            "Проверить"
        );
    }

    #[test]
    fn original_paths_follow_the_quick_import_preference_for_new_and_appended_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let path = tmp.path().join("отчёт.log");
        std::fs::write(&path, "content").unwrap();
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "Первая".into();
        quick.note.draft.files.push(Incoming::File(path.clone()));
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let id = db.search("Первая", false, 1).unwrap()[0].id;
        assert!(db.sources(id).unwrap().is_empty());
        quick.record_paths = true;
        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Новая заметка");
        picker_click(&ctx, &mut quick, &mut db, "Первая");
        assert_eq!(quick.destination.id(), Some(id));
        quick.note.draft.files.push(Incoming::File(path.clone()));
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        assert_eq!(
            db.sources(id).unwrap().files,
            [(1, path.display().to_string())]
        );
    }

    #[test]
    fn quick_inline_files_keep_their_positions_after_retry_and_append() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        let [field, _] = quick.fields();
        quick.note.draft.body = "Первая".into();
        quick
            .note
            .attach(&ctx, field, false, vec![Incoming::Png(vec![1])]);
        let first = quick.note.draft.inline[0].1.clone();
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let id = db.search("Первая", false, 1)?[0].id;
        assert_eq!(db.article_images(id)?, [(0, first.clone())]);

        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Новая заметка");
        picker_click(&ctx, &mut quick, &mut db, "Первая");
        assert_eq!(quick.destination.id(), Some(id));
        quick.note.draft.body = "ДоПосле".into();
        let mut state = TextEdit::load_state(&ctx, field).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(eframe::egui::text::CCursorRange::one(
                eframe::egui::text::CCursor::new(2),
            )));
        state.store(&ctx, field);
        let path = tmp.path().join("session.log");
        quick
            .note
            .attach(&ctx, field, false, vec![Incoming::File(path.clone())]);
        let second = quick.note.draft.inline[0].1.clone();
        assert!(!save_with_files(&mut quick, &mut db, &ctx));
        assert_eq!(quick.note.draft.inline, [(0, second.clone())]);
        assert_eq!(db.article_images(id)?, [(0, first.clone())]);
        std::fs::write(&path, "example")?;
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let note = db.editor_entry(id)?;
        assert_eq!(note.files.len(), 2);
        assert_eq!(db.article_images(id)?, [(0, first), (1, second.clone())]);
        assert!(note.body.ends_with(&format!(
            "До\n\n[session.log](stash-file:{second})\n\nПосле"
        )));
        Ok(())
    }

    #[test]
    fn quick_task_keeps_the_original_draft_on_error_then_retries() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let path = tmp.path().join("отчёт.log");
        let text = "завтра в 10:00 проверить логи #сервер";
        let mut quick = Quick {
            visible: true,
            note: QuickDraft {
                tags: "#тест".into(),
                draft: Draft {
                    body: text.into(),
                    starred: true,
                    files: vec![Incoming::File(path.clone())],
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!save_with_files(&mut quick, &mut store, &ctx));
        assert!(quick.visible && quick.note.draft.starred && quick.note.error.is_some());
        assert_eq!(quick.note.draft.body, text);
        assert_eq!(quick.note.tags, "#тест");
        assert!(matches!(quick.files().next(), Some(Incoming::File(file)) if file == &path));
        assert!(store.search("", false, 1).unwrap().is_empty());

        std::fs::write(&path, "ok").unwrap();
        assert!(save_with_files(&mut quick, &mut store, &ctx));
        let entries = store.search("#тест", true, 1).unwrap();
        let entry = &entries[0];
        assert_eq!(entry.files.len(), 1);
        assert!(entry.tags.iter().any(|tag| tag == "сервер"));
        assert!(entry.body.starts_with("- [ ] проверить логи #сервер @due("));
        assert!(entry.body.ends_with("T10:00)"));
    }

    fn quick_frame(
        ctx: &Context,
        quick: &mut Quick,
        store: &mut Store,
        events: Vec<Event>,
    ) -> FullOutput {
        ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 262.))),
                ..Default::default()
            },
            |ctx| {
                quick.draw(ctx, store, &[]);
            },
        )
    }

    #[test]
    fn quick_fields_keep_the_selected_fonts_and_cyrillic_draft_across_modes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut prefs = stash::typography::Fonts::default();
        prefs.note.family = "Ubuntu Light".into();
        prefs.note.size = 28;
        prefs.code.size = 26;
        fonts::apply(&ctx, &prefs).unwrap();
        let mut quick = Quick::default();
        quick.open();
        let text = "я = 42";
        quick.note.draft.body = text.into();
        for (tag, expected) in [
            ("", fonts::note(&ctx, 18., false)),
            ("snippets/text", fonts::note(&ctx, 16., false)),
            ("#snippets/python", fonts::code(&ctx, 14.)),
        ] {
            quick.note.tags = tag.into();
            let output = quick_frame(&ctx, &mut quick, &mut store, vec![]);
            let job = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(label) if label.galley.text() == text => Some(&label.galley.job),
                    _ => None,
                })
                .expect("visible quick field");
            assert!(job
                .sections
                .iter()
                .all(|part| part.format.font_id == expected));
            assert_eq!(quick.note.draft.body, text);
        }
    }

    #[test]
    fn named_snippet_separates_title_paste_focus_and_code_in_quick_capture() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.tags = "snippets/python".into();
        let [body, _] = quick.fields();
        let title = body.with("title");
        let enter = |modifiers| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        assert!(ctx.memory(|m| m.has_focus(body)));
        ctx.memory_mut(|m| m.request_focus(title));
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![
                Event::Paste("Формат\r\nдаты".into()),
                enter(Modifiers::NONE),
            ],
        );
        assert_eq!(quick.note.draft.snippet_title, "Формат даты");
        assert!(quick.note.draft.body.is_empty());
        assert!(ctx.memory(|m| m.has_focus(body)));
        let code = "  print(today)\n";
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::Paste(code.into())],
        );
        quick.dismiss(&ctx);
        quick.open();
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        ctx.memory_mut(|m| m.request_focus(title));
        quick_frame(&ctx, &mut quick, &mut store, vec![enter(Modifiers::CTRL)]);
        assert!(!quick.visible && !quick.has_draft());
        let entry = store.search("формат", false, 1).unwrap().remove(0);
        assert_eq!(entry.snippet_title, "Формат даты");
        assert_eq!(entry.body, code);
        assert_eq!(entry.tags, ["snippets/python"]);
        assert!(TextEdit::load_state(&ctx, title)
            .unwrap()
            .cursor
            .char_range()
            .is_none());
    }

    #[test]
    fn new_task_hotkey_saves_an_undated_task_without_touching_a_quick_note() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "черновик заметки".into();
        quick.note.draft.files.push(Incoming::Png(vec![1, 2]));
        quick.note.tags = "#заметка".into();
        let note_ids = quick.fields();
        quick.open_task();
        assert_ne!(note_ids, quick.fields());
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::Text("Купить молоко #дом @p1".into())],
        );
        quick.task.tags = "#покупки".into();
        quick.dismiss(&ctx);
        quick.open();
        assert_eq!(quick.current().draft.body, "черновик заметки");
        quick.open_task();
        assert_eq!(quick.current().draft.body, "Купить молоко #дом @p1");
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }],
        );
        assert!(!quick.visible && quick.has_draft());
        assert!(quick.task.draft.body.is_empty());
        assert_eq!(quick.files().count(), 1);
        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Купить молоко");
        assert_eq!(tasks[0].priority, 1);
        assert_eq!(tasks[0].due, None);
        assert_eq!(tasks[0].tags, ["дом"]);
        assert_eq!(tasks[0].inherited_tags, ["покупки"]);
        quick.open();
        assert_eq!(quick.current().tags, "#заметка");
        assert_eq!(quick.current().draft.body, "черновик заметки");
        assert!(save_with_files(&mut quick, &mut store, &ctx));
        assert_eq!(
            store.search("#заметка", false, 1).unwrap()[0].files.len(),
            1
        );
        assert!(!quick.has_draft());
    }

    #[test]
    fn task_popup_highlights_dates_and_respects_pasted_checkbox_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open_task();
        assert!(!quick.save(&mut store, &ctx));
        assert!(quick.visible);
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        let text = "Купить билеты завтра";
        let out = quick_frame(&ctx, &mut quick, &mut store, vec![Event::Text(text.into())]);
        assert!(out.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(label) if label.galley.text() == text
                && label.galley.job.sections.iter().any(|span|
                    span.format.underline.width > 0. && &text[span.byte_range.clone()] == "завтра"))));
        assert!(quick.save(&mut store, &ctx));
        let task = store.tasks().unwrap().pop().unwrap();
        assert_eq!(task.title, "Купить билеты");
        assert!(task.due.is_some() && task.time.is_none());
        quick.open_task();
        quick.task.draft.body = "- [ ] каждый понедельник в 16:30 Статус @p2".into();
        assert!(quick.save(&mut store, &ctx));
        let entries = store.search("Статус", false, 1).unwrap();
        assert!(entries[0].body.starts_with("- [ ] Статус @due("));
        assert!(entries[0].body.ends_with("T16:30) @repeat(mo) @p2"));
    }

    #[test]
    fn escape_closes_the_quick_snippets_menu_before_hiding_the_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "let x = 10;".into();
        let pos = quick_frame(&ctx, &mut quick, &mut store, vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text() == icon::BRACKETS_CURLY => {
                    Some(label.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("snippet tag shortcut");
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::PointerMoved(pos), button(true)],
        );
        quick_frame(&ctx, &mut quick, &mut store, vec![button(false)]);
        assert!(ctx.memory(|m| m.any_popup_open()));
        let escape = |pressed| Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![escape(true), escape(false)],
        );
        assert!(quick.visible && !ctx.memory(|m| m.any_popup_open()));
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[0])));
        quick_frame(&ctx, &mut quick, &mut store, vec![escape(true)]);
        assert!(!quick.visible && quick.has_draft());
        assert_eq!(quick.note.draft.body, "let x = 10;");
    }

    #[test]
    fn code_syntax_preserves_quick_text_and_only_manual_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut quick = Quick::default();
        let text = "завтра в 10:00 проверить #сервер";
        quick.open();
        quick.note.draft.body = text.into();
        quick.note.tags = "#код snippets/python".into();
        quick.open_task();
        assert!(quick.current().tags.is_empty());
        quick.open();
        assert!(quick.save(&mut store, &ctx));
        let entries = store.search("#код", false, 1).unwrap();
        assert_eq!(entries[0].syntax.as_deref(), Some("python"));
        assert_eq!(entries[0].body, text);
        assert_eq!(entries[0].tags, ["код", "snippets/python"]);
        assert!(store.tasks().unwrap().is_empty());
    }

    #[test]
    fn cannot_save_a_task_that_would_disappear_into_snippets() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut quick = Quick::default();
        quick.open_task();
        for (title, tags) in [
            ("Разобрать код", "#snippets/python"),
            ("Разобрать код #snippets", ""),
        ] {
            quick.task.draft.body = title.into();
            quick.task.tags = tags.into();
            assert!(!quick.save(&mut store, &ctx));
            assert!(quick.visible && quick.task.error.is_some());
            assert_eq!(quick.task.draft.body, title);
            assert_eq!(quick.task.tags, tags);
            assert!(store.search("", false, 1).unwrap().is_empty());
        }
        quick.task.draft.body = "Разобрать код".into();
        assert!(quick.save(&mut store, &ctx));
        assert_eq!(store.tasks().unwrap().len(), 1);
    }

    #[test]
    fn snippet_shortcut_retags_from_a_compact_popup_without_touching_source() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        let code = "  // привет #друг
rule sample { condition: true }
";
        quick.open();
        quick.note.draft.body = code.into();
        quick.note.tags = "#работа".into();
        let mut click = |quick: &mut Quick, text: &str| {
            quick_frame(&ctx, quick, &mut store, vec![]);
            let area = quick_frame(&ctx, quick, &mut store, vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(label) if label.galley.text() == text => {
                        Some(label.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {text}"));
            assert!(
                ctx.screen_rect().contains_rect(area),
                "{text} clipped at {area:?}"
            );
            let pos = area.center();
            for pressed in [true, false] {
                quick_frame(
                    &ctx,
                    quick,
                    &mut store,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        for (label, expected) in [
            ("#snippets/python", "работа snippets/python"),
            ("#snippets/yara", "работа snippets/yara"),
            ("Убрать тег", "работа"),
        ] {
            click(&mut quick, icon::BRACKETS_CURLY);
            click(&mut quick, label);
            assert_eq!(quick.note.tags, expected);
            assert_eq!(quick.note.draft.body, code);
            assert!(!ctx.memory(|m| m.any_popup_open()));
        }
    }

    #[test]
    fn quick_typing_marks_the_current_schedule_and_saves_the_recurrence() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick {
            visible: true,
            ..Default::default()
        };
        let schedule = "каждый понедельник среду и пятницу в 16:30";
        let input = format!("{schedule} Статус по проекту");
        ctx.memory_mut(|m| m.request_focus(Id::new("quick-body")));
        let mut frame = |events| quick_frame(&ctx, &mut quick, &mut store, events);
        frame(vec![]);
        let output = frame(vec![Event::Text(input.clone())]);
        let job = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text() == input => Some(&label.galley.job),
                _ => None,
            })
            .expect("same-frame schedule preview in the actual field");
        assert_eq!(job.sections.len(), 2);
        let marked = &job.sections[0];
        let title = &job.sections[1];
        assert_eq!(&input[marked.byte_range.clone()], schedule);
        assert_eq!(&input[title.byte_range.clone()], " Статус по проекту");
        assert!(marked.format.underline.width > 0.);
        assert_ne!(marked.format.background, title.format.background);
        assert_eq!(marked.format.font_id, title.format.font_id);
        let output = frame(vec![]);
        assert!(output.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(label) if label.galley.text().contains("Пн, Ср, Пт 16:30")
                && label.visual_bounding_rect().right() < 450.)));
        assert_eq!(quick.note.draft.body, input);
        assert!(quick.save(&mut store, &ctx));
        let body = &store.search("", false, 1).unwrap()[0].body;
        assert!(body.starts_with("- [ ] Статус по проекту @due("));
        assert!(body.ends_with("T16:30) @repeat(mo,we,fr)"));
    }

    #[test]
    fn clicking_the_deadline_keeps_a_plain_note() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let text = "завтра в 10:00 созвон с коллегой";
        let mut quick = Quick {
            visible: true,
            ..Default::default()
        };
        quick.note.draft.body = text.into();
        let mut frame = |events| quick_frame(&ctx, &mut quick, &mut store, events);
        let output = frame(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text().contains("Задача · Завтра 10:00") => {
                    Some(label.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("task preview in the quick header");
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        let plain = frame(vec![button(false)]);
        assert!(plain.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(label) if label.galley.text() == text
                && label.galley.job.sections.iter().all(|s| s.format.underline.width == 0.))));
        frame(vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }]);
        assert!(!quick.visible && !quick.note.task_disabled);
        assert_eq!(store.search("", false, 1).unwrap()[0].body, text);
    }

    #[test]
    fn quick_cancel_keeps_draft_and_save_only_closes_the_child() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut quick = Quick {
            visible: true,
            ..Default::default()
        };
        quick.note.draft.body = "Срочное".into();
        quick.note.tags = "#test".into();
        quick.dismiss(&ctx);
        assert!(!quick.visible && quick.has_draft());
        assert!(store.search("", false, 10).unwrap().is_empty());
        quick.visible = true;
        let frame = ctx.run(RawInput::default(), |ctx| {
            assert!(quick.save(&mut store, ctx))
        });
        assert!(!quick.visible && !quick.has_draft());
        assert!(frame.viewport_output[&ViewportId::ROOT].commands.is_empty());
        assert_eq!(store.search("#test", false, 1).unwrap()[0].body, "Срочное");
    }
    fn picker_click(ctx: &Context, quick: &mut Quick, db: &mut Store, label: &str) {
        quick_frame(ctx, quick, db, vec![]);
        let output = quick_frame(ctx, quick, db, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        assert!(ctx.screen_rect().contains(pos));
        for pressed in [true, false] {
            quick_frame(
                ctx,
                quick,
                db,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn quick_picker_searches_remembers_switches_and_returns_to_new_note() {
        let temp = tempfile::tempdir().unwrap();
        let mut db = Store::open(temp.path()).unwrap();
        let note = |body: &str| Draft {
            body: body.into(),
            ..Draft::default()
        };
        let a = db.insert(&note("Первая\n#работа/июнь")).unwrap();
        let b = db.insert(&note("Вторая")).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "Добавлено".into();
        picker_click(&ctx, &mut quick, &mut db, "Новая заметка");
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Text("#работа".into())],
        );
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        quick_frame(&ctx, &mut quick, &mut db, vec![key(Key::Enter)]);
        assert_eq!(quick.destination.id(), Some(a));
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[0])));
        assert_eq!(quick.note.draft.body, "Добавлено");
        picker_click(&ctx, &mut quick, &mut db, "Дополнить");
        assert!(!quick.visible);
        assert_eq!(db.search("добавлено", false, 1).unwrap()[0].id, a);

        quick.open_task();
        quick.task.draft.body = "Другая задача".into();
        assert!(quick.save(&mut db, &ctx));
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        assert_eq!(quick.destination.id(), Some(a));
        picker_click(&ctx, &mut quick, &mut db, "Первая");
        picker_click(&ctx, &mut quick, &mut db, "Вторая");
        assert_eq!(quick.destination.id(), Some(b));
        quick.note.draft.body = "Другая строка".into();
        quick.blocked_note = Some(b);
        assert!(!quick.save(&mut db, &ctx));
        assert!(quick.has_draft());
        quick.blocked_note = None;
        assert!(quick.save(&mut db, &ctx));
        assert_eq!(
            db.search("строка", false, 1).unwrap()[0].body,
            "Вторая\nДругая строка"
        );

        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Вторая");
        quick_frame(&ctx, &mut quick, &mut db, vec![key(Key::Escape)]);
        assert!(quick.visible && !ctx.memory(|m| m.any_popup_open()));
        picker_click(&ctx, &mut quick, &mut db, "Вторая");
        picker_click(
            &ctx,
            &mut quick,
            &mut db,
            &format!("{}   Новая заметка", icon::PLUS),
        );
        assert_eq!(quick.destination.id(), None);
        quick.note.draft.body = "Новая строка".into();
        assert!(quick.save(&mut db, &ctx));
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        assert_eq!(quick.destination.id(), None);
        assert_eq!(db.quick_targets("", None, 10).unwrap().len(), 4);
    }
}
