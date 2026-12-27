//! The quick editor owns its text, files and native window independently of the library.
use super::*;
use crate::{
    app::parse_tags,
    store::{Draft, Incoming, Store},
};

#[derive(Default)]
pub struct Quick {
    visible: bool,
    activate: bool,
    confirm_clear: bool,
    task_disabled: bool,
    draft: Draft,
    tags: String,
    previews: Previews,
    error: Option<String>,
    #[cfg(windows)]
    native: crate::desktop::QuickWindow,
}

impl Quick {
    pub fn rebase_files(&mut self, old: &std::path::Path, new: &std::path::Path) {
        self.draft.rebase_files(old, new);
    }

    pub(crate) fn files(&self) -> &[Incoming] {
        &self.draft.files
    }

    pub fn has_draft(&self) -> bool {
        !self.draft.body.is_empty()
            || !self.draft.files.is_empty()
            || self.draft.starred
            || !self.tags.is_empty()
    }

    #[cfg(windows)]
    pub fn open(&mut self) {
        self.native.prepare();
        self.visible = true;
        self.activate = true;
    }

    pub fn dismiss(&mut self, ctx: &Context) {
        if !self.visible {
            return;
        }
        self.confirm_clear = false;
        self.visible = false;
        self.activate = false;
        #[cfg(windows)]
        self.native.close();
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn save(&mut self, db: &mut Store, ctx: &Context) -> bool {
        let saved = Draft {
            body: task_input::prepare(
                &self.draft.body,
                None,
                !self.task_disabled,
                chrono::Local::now().naive_local(),
            ),
            tags: parse_tags(&self.tags),
            starred: self.draft.starred,
            files: std::mem::take(&mut self.draft.files),
        };
        if let Err(err) = db.insert(&saved) {
            self.draft.files = saved.files;
            self.error = Some(format!("{err:#}"));
            return false;
        }
        self.dismiss(ctx);
        for id in ["quick-body", "quick-tags"] {
            eframe::egui::text_edit::TextEditState::default().store(ctx, Id::new(id));
        }
        *self = Self::default();
        true
    }

    fn draw(&mut self, ctx: &Context, db: &mut Store, tags: &[(String, usize)]) -> bool {
        if ctx.input(|i| i.viewport().close_requested())
            || (ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
                && !suggest::dismiss_suggestions(ctx))
        {
            self.dismiss(ctx);
            return false;
        }
        if std::mem::take(&mut self.activate) {
            #[cfg(windows)]
            self.native.activate();
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.memory_mut(|m| m.request_focus(Id::new("quick-body")));
        }
        #[cfg(windows)]
        if let Some(paste) = crate::desktop::take_quick_paste() {
            match paste {
                Ok(files) => self.draft.files.extend(files),
                Err(e) => self.error = Some(e),
            }
        }
        ctx.input(|i| {
            self.draft.files.extend(
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|d| d.path.clone().map(Incoming::File)),
            )
        });
        let colors = palette(ctx);
        let mut submit = ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
        let mut cancel = false;
        CentralPanel::default()
            .frame(popup_frame(ctx, colors))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal(|ui| {
                    let (badge, _) = ui.allocate_exact_size(vec2(33., 33.), Sense::hover());
                    ui.painter().rect_filled(badge, 10, colors.tint);
                    ui.painter().text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        icon::NOTE_PENCIL,
                        FontId::proportional(21.),
                        colors.accent,
                    );
                    ui.label(bold("Быстрая запись", 17.));
                    if !self.confirm_clear {
                        let now = chrono::Local::now().naive_local();
                        if let Some(suggestion) = task_input::suggest(&self.draft.body, now) {
                            task_input::badge(ui, &suggestion, &mut self.task_disabled, now.date());
                        }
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
                        if star(ui, self.draft.starred).clicked() {
                            self.draft.starred = !self.draft.starred;
                        }
                        if self.confirm_clear {
                            if compact_button(ui, "Отмена").clicked() {
                                self.confirm_clear = false;
                            }
                            if compact_danger(ui, "Очистить").clicked() {
                                self.draft = Draft::default();
                                self.task_disabled = false;
                                self.tags.clear();
                                self.error = None;
                                self.previews.clear();
                                self.confirm_clear = false;
                                for id in ["quick-body", "quick-tags"] {
                                    eframe::egui::text_edit::TextEditState::default()
                                        .store(ctx, Id::new(id));
                                }
                                ctx.memory_mut(|m| m.request_focus(Id::new("quick-body")));
                            }
                        } else {
                            if self.has_draft()
                                && tool(ui, icon::TRASH, "Очистить черновик", colors.muted)
                                    .clicked()
                            {
                                self.confirm_clear = true;
                            }
                            if tool(ui, icon::CHECK_SQUARE, "Добавить задачу", colors.muted)
                                .clicked()
                            {
                                editor::insert_task(
                                    ctx,
                                    Id::new("quick-body"),
                                    &mut self.draft.body,
                                );
                            }
                        }
                    });
                });
                if let Some(msg) = self.error.as_ref() {
                    ui.add(Label::new(RichText::new(msg).size(13.).color(colors.red)).truncate());
                }
                let files = !self.draft.files.is_empty();
                ui.add_space(6.);
                let h = (ui.available_height() - if files { 113. } else { 61. }).max(44.);
                ScrollArea::vertical()
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let response = suggest::body(
                            ui,
                            Id::new("quick-body"),
                            &mut self.draft.body,
                            tags,
                            suggest::Body {
                                height: h,
                                font: FontId::proportional(18.),
                                hint: "Текст, #тег или скриншот…",
                                previous: None,
                                auto: !self.task_disabled,
                            },
                        );
                        if response.changed() {
                            if self.draft.body.is_empty() {
                                self.task_disabled = false;
                            }
                            ctx.request_repaint();
                        }
                    });
                if files {
                    editor::incoming(
                        ui,
                        &mut self.draft.files,
                        &[],
                        &mut self.previews,
                        44.,
                        colors,
                    );
                }
                ui.separator();
                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if tool(ui, icon::PAPERCLIP, "Прикрепить файлы", colors.muted).clicked()
                    {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            self.draft
                                .files
                                .extend(files.into_iter().map(Incoming::File));
                        }
                    }
                    editor::tag_field(
                        ui,
                        Id::new("quick-tags"),
                        &mut self.tags,
                        ui.available_width() - 278.,
                        colors,
                        tags,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let valid =
                            !self.draft.body.trim().is_empty() || !self.draft.files.is_empty();
                        submit |= ui
                            .add_enabled_ui(valid, |ui| primary(ui, "Сохранить"))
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

pub fn quick_window(
    quick: &mut Quick,
    db: &mut Store,
    ctx: &Context,
    tags: &[(String, usize)],
) -> bool {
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

    #[test]
    fn quick_task_keeps_the_original_draft_on_error_then_retries() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let path = tmp.path().join("отчёт.log");
        let text = "завтра в 10:00 проверить логи #сервер";
        let mut quick = Quick {
            visible: true,
            tags: "#тест".into(),
            draft: Draft {
                body: text.into(),
                starred: true,
                files: vec![Incoming::File(path.clone())],
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!quick.save(&mut store, &ctx));
        assert!(quick.visible && quick.draft.starred && quick.error.is_some());
        assert_eq!(quick.draft.body, text);
        assert_eq!(quick.tags, "#тест");
        assert!(matches!(quick.files(), [Incoming::File(file)] if file == &path));
        assert!(store.search("", false, 1).unwrap().is_empty());

        std::fs::write(&path, "ok").unwrap();
        assert!(quick.save(&mut store, &ctx));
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
        assert_eq!(quick.draft.body, input);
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
        quick.draft.body = text.into();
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
        assert!(!quick.visible && !quick.task_disabled);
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
        quick.draft.body = "Срочное".into();
        quick.tags = "#test".into();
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
}
