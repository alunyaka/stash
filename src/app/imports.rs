//! A single cancellable import per active editor. Only the UI thread prepares
//! a destination and commits it. The worker has no Store or database lock.
use super::*;
use crate::store::{ImportPlan, ReadyImport, SaveTo};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, TryRecvError},
};

pub(crate) struct ImportJob {
    pub destination: SaveTo,
    draft: Arc<Draft>,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<anyhow::Result<ReadyImport>>,
}

impl ImportJob {
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn start(
        db: &Store,
        ctx: &Context,
        destination: SaveTo,
        draft: Draft,
        record_paths: bool,
    ) -> Result<Self, (Vec<Incoming>, anyhow::Error)> {
        let draft = Arc::new(draft);
        match db.plan_import(destination, draft.clone()) {
            Ok(plan) => Self::launch(ctx, destination, plan.record_paths(record_paths)),
            Err(err) => Err((Arc::unwrap_or_clone(draft).files, err)),
        }
    }

    pub(super) fn launch(
        ctx: &Context,
        destination: SaveTo,
        plan: ImportPlan,
    ) -> Result<Self, (Vec<Incoming>, anyhow::Error)> {
        let draft = plan.draft();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, result) = mpsc::channel();
        let launch = || -> anyhow::Result<()> {
            let stop = cancel.clone();
            let ctx = ctx.clone();
            #[cfg(windows)]
            let hwnd = crate::desktop::main_handle();
            thread::Builder::new()
                .name("stash-import".into())
                .spawn(move || {
                    let ready =
                        std::panic::catch_unwind(|| plan.stage(&stop)).unwrap_or_else(|_| {
                            Err(anyhow::anyhow!("Не удалось скопировать вложения"))
                        });
                    if tx.send(ready).is_ok() {
                        #[cfg(windows)]
                        crate::shell::wake_main(&ctx, hwnd, false);
                        #[cfg(not(windows))]
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                    }
                })?;
            Ok(())
        };
        if let Err(err) = launch() {
            return Err((Arc::unwrap_or_clone(draft).files, err));
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        Ok(Self {
            destination,
            draft,
            cancel,
            result,
        })
    }

    pub fn files(self) -> Vec<Incoming> {
        // After the worker has sent its result and that result is consumed, we
        // hold the last reference. Pasted screenshots never need a second copy.
        Arc::unwrap_or_clone(self.draft).files
    }

    pub fn poll(&self, db: &mut Store, original: Option<&Entry>) -> Option<anyhow::Result<i64>> {
        Some(self.staged()?.and_then(|ready| ready.commit(db, original)))
    }

    pub(super) fn staged(&self) -> Option<anyhow::Result<ReadyImport>> {
        let ready = match self.result.try_recv() {
            Ok(ready) => ready,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Копирование прервано")),
        };
        Some(if self.cancel.load(Ordering::Relaxed) {
            Err(anyhow::anyhow!("Сохранение отменено"))
        } else {
            ready
        })
    }

    pub fn progress(&self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.cancel.store(true, Ordering::Relaxed);
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space((ui.available_height() * 0.5 - 30.).max(0.));
            ui.vertical_centered(|ui| {
                ui.label("Копирование вложений…");
                if self.cancel.load(Ordering::Relaxed) {
                    ui.label("Отмена…");
                } else if ui.button("Отменить").clicked() {
                    self.cancel.store(true, Ordering::Relaxed);
                }
            });
        });
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

pub(super) enum Source {
    TaskFiles,
    Article,
    Compose,
    Edit,
    Merge(Vec<i64>),
    #[cfg(windows)]
    Capture,
}

impl App {
    pub(crate) fn importing(&self) -> bool {
        self.import.is_some() || self.quick.importing()
    }

    #[cfg(windows)]
    pub(super) fn import_clip(&mut self, ctx: &Context, request: crate::clipper::bridge::Request) {
        use crate::clipper::{self, Outcome};
        // A request can wait in the tray queue during a move or another save.
        // Recheck the connection and the active profile before staging it.
        if !clipper::setup::enabled(&self.location) {
            request.reply.finish(Outcome::Disabled);
            return;
        }
        let plan = clipper::plan(&self.db.lock().unwrap(), request.article, self.source_prefs);
        match plan.and_then(|plan| ImportJob::launch(ctx, SaveTo::New, plan).map_err(|(_, e)| e)) {
            Ok(job) => self.clip = Some((job, request.reply, self.source_prefs)),
            Err(_) => request.reply.finish(Outcome::Failed),
        }
    }

    // This job only adds a new entry. Staging must not take over the editor
    // with a progress panel, drop keyboard focus, or consume Escape.
    #[cfg(windows)]
    pub(super) fn poll_clip(&mut self) {
        use crate::clipper::{self, Outcome};
        if let Some((job, _, _)) = &self.clip {
            let Some(staged) = job.staged() else { return };
            let (_, mut reply, prefs) = self.clip.take().unwrap();
            if !clipper::setup::enabled(&self.location) {
                reply.finish(Outcome::Disabled);
            } else if prefs != self.source_prefs {
                reply.finish(Outcome::Failed);
            } else if reply.committing() {
                let result =
                    staged.and_then(|ready| ready.commit(&mut self.db.lock().unwrap(), None));
                if result.is_ok() {
                    reply.finish(Outcome::Saved);
                    self.clip_dirty = true;
                } else {
                    reply.finish(Outcome::Failed);
                }
            }
        }
        // reload_catalog resets transient dialogs. Let the user finish an
        // open form before invalidating those snapshots.
        if self.clip_dirty && !self.modal_open() && !self.edit_tags {
            self.clip_dirty = false;
            self.changed();
            self.say("Статья сохранена в заметках");
        }
    }

    pub(crate) fn import_article(&mut self, ctx: &Context, article: crate::article::Article) {
        let plan = self.db.lock().unwrap().plan_article(
            Arc::new(article.draft),
            article.source,
            article.tokens,
        );
        match plan
            .and_then(|plan| ImportJob::launch(ctx, SaveTo::New, plan).map_err(|(_, err)| err))
        {
            Ok(job) => self.import = Some((Source::Article, job)),
            Err(err) => self.error(format!("Статья не сохранена. {err:#}")),
        }
    }

    pub(crate) fn import_task_files(&mut self, ctx: &Context, id: i64, files: Vec<Incoming>) {
        if files.is_empty() || self.importing() || self.moving() {
            return;
        }
        self.start_import(
            ctx,
            SaveTo::Append(id),
            Source::TaskFiles,
            Draft {
                files,
                ..Default::default()
            },
            self.source_prefs.files,
        );
    }

    #[cfg(windows)]
    pub(crate) fn attach_task_files(&mut self, ctx: &Context, task_id: i64) {
        if let Some(paths) = rfd::FileDialog::new().pick_files() {
            self.import_task_files(
                ctx,
                task_id,
                paths.into_iter().map(Incoming::File).collect(),
            );
        }
    }

    pub(super) fn import_draft(&mut self, ctx: &Context, body: String, destination: SaveTo) {
        let (source, draft) = match &mut self.edit {
            Some(edit) => (Source::Edit, &mut edit.draft),
            None => (Source::Compose, &mut self.draft),
        };
        let saved = Draft {
            body,
            snippet_title: draft.snippet_title.clone(),
            tags: draft.tags.clone(),
            starred: draft.starred,
            files: std::mem::take(&mut draft.files),
            inline: draft.inline.clone(),
        };
        self.start_import(ctx, destination, source, saved, self.source_prefs.files);
    }

    pub(super) fn start_import(
        &mut self,
        ctx: &Context,
        destination: SaveTo,
        source: Source,
        saved: Draft,
        record_paths: bool,
    ) {
        let started = ImportJob::start(
            &self.db.lock().unwrap(),
            ctx,
            destination,
            saved,
            record_paths,
        );
        match started {
            Ok(job) => self.import = Some((source, job)),
            #[cfg(windows)]
            Err((_, err)) if matches!(source, Source::Capture) => {
                self.capture_result(Err(format!("Запись не сохранена. {err:#}")));
            }
            Err((_, err)) if matches!(source, Source::TaskFiles) => self.error(err),
            Err((files, err)) => {
                self.active_draft().files = files;
                let label = if self.editing() {
                    "Изменения не сохранены"
                } else {
                    "Запись не сохранена"
                };
                self.error(format!("{label}. {err:#}"));
            }
        }
    }

    pub(super) fn poll_import(&mut self, ctx: &Context) {
        if self.next_reminder.is_some() {
            self.poll_reminders(ctx, chrono::Local::now().naive_local());
        }
        #[cfg(windows)]
        crate::desktop::editor_window(0);
        if let Some((source, job)) = &self.import {
            job.progress(ctx);
            let original = match source {
                Source::Edit => self.edit.as_ref().map(|edit| &edit.original),
                _ => None,
            };
            let Some(result) = job.poll(&mut self.db.lock().unwrap(), original) else {
                return;
            };
            let (source, job) = self.import.take().unwrap();
            let section = entry_section(&job.draft.body, &job.draft.tags);
            if result.is_err() && matches!(source, Source::Compose | Source::Edit) {
                self.active_draft().files = job.files();
            }
            match source {
                Source::TaskFiles => match result {
                    Ok(_) => {
                        self.changed();
                        self.say("Вложения добавлены к задаче");
                    }
                    Err(err) => self.error(format!("Не удалось добавить вложения. {err:#}")),
                },
                Source::Article => match result {
                    Ok(id) => {
                        self.select_filter(Filter::All);
                        self.changed();
                        if self.select_by_id(id) {
                            self.navigate(Page::Detail);
                        }
                        self.say("Статья сохранена в заметках");
                    }
                    Err(err) => self.error(format!("Статья не сохранена. {err:#}")),
                },
                Source::Merge(ids) => match result {
                    Ok(id) => {
                        self.end_selection();
                        self.changed();
                        self.undo = Some(Undo::Merge(ids, id));
                        self.say("Заметка создана, исходники в архиве");
                    }
                    Err(err) => self.error(err),
                },
                Source::Compose => self.saved_note(ctx, section, result),
                Source::Edit => self.saved_edit(ctx, section, result.map(|_| ())),
                #[cfg(windows)]
                Source::Capture => {
                    self.capture_result(result.map_err(|e| format!("Запись не сохранена. {e:#}")))
                }
            }
        } else {
            self.quick.import_progress(ctx);
            let saved = ui::quick_window(
                &mut self.quick,
                &mut self.db.lock().unwrap(),
                ctx,
                &self.catalog.tags,
                None,
            );
            if self.quick.importing() {
                return;
            }
            if saved {
                self.changed();
            }
        }
        // Drain queued tray events after resolving the save, also when hidden.
        #[cfg(windows)]
        crate::shell::wake_main(ctx, self.hwnd, false);
        #[cfg(not(windows))]
        ctx.request_repaint();
    }

    #[cfg(windows)]
    pub(super) fn capture_result(&mut self, result: Result<i64, String>) {
        let message = match result {
            Ok(_) => {
                self.changed();
                "Сохранено в Stash".to_owned()
            }
            Err(e) => e,
        };
        if let Some(shell) = &self.shell {
            shell.notify(&message, false);
        }
        self.say(&message);
    }
}
