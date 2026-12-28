//! Markdown export uses the same modal exclusion as a storage move. New
//! captures stay queued while the worker is reading attachments.
use super::*;
use crate::store::export::{self, Progress};
use std::{path::PathBuf, sync::Arc, thread::JoinHandle};

struct Job {
    handle: JoinHandle<anyhow::Result<PathBuf>>,
    progress: Arc<Progress>,
}

#[derive(Default)]
pub(crate) struct Export {
    archive: bool,
    job: Option<Job>,
    completed: Option<(PathBuf, usize, usize)>,
    #[cfg(not(windows))]
    destination: String,
}

impl Export {
    pub(crate) fn running(&self) -> bool {
        self.job.is_some()
    }
}

impl App {
    pub(crate) fn start_markdown_export(&mut self, parent: PathBuf) {
        if self.moving() || self.backups.running() || self.editing() {
            return;
        }
        let root = self.storage_path().to_owned();
        let links = self.links.clone();
        let archive = self.settings.export.archive;
        let progress = Arc::new(Progress::default());
        let counter = progress.clone();
        self.settings.error = None;
        self.settings.export.completed = None;
        match std::thread::Builder::new()
            .name("stash-markdown-export".into())
            .spawn(move || export::run(&root, &parent, &links, archive, &counter))
        {
            Ok(handle) => self.settings.export.job = Some(Job { handle, progress }),
            Err(err) => self.settings.error = Some(format!("Не удалось начать экспорт. {err}")),
        }
    }
}

pub(super) fn progress(settings: &mut Settings, ui: &mut Ui) {
    let Some(job) = &settings.export.job else {
        return;
    };
    if job.handle.is_finished() {
        let job = settings.export.job.take().unwrap();
        match job.handle.join() {
            Ok(Ok(path)) => {
                let (entries, files) = job.progress.counts();
                settings.export.completed = Some((path, entries, files));
            }
            Ok(Err(_)) if job.progress.cancelled() => {
                settings.error = Some("Экспорт отменён".into())
            }
            Ok(Err(err)) => settings.error = Some(format!("Не удалось выполнить экспорт. {err:#}")),
            Err(_) => settings.error = Some("Экспорт прерван".into()),
        }
        ui.ctx().request_repaint();
        return;
    }
    let (entries, files) = job.progress.counts();
    ui.horizontal_wrapped(|ui| {
        ui.spinner();
        ui.label(bold("Экспорт в Markdown", 17.));
        ui.label(small(format!("Записей — {entries}, вложений — {files}")));
        if job.progress.cancelled() {
            ui.label(small("Отменяем…"));
        } else if compact_button(ui, "Отмена").clicked() {
            job.progress.cancel();
        }
    });
}

pub(crate) fn show(app: &mut App, ui: &mut Ui) {
    ui.separator();
    ui.label(bold("Экспорт", 15.));
    ui.label(small("Stash создаст новую папку с оглавлением index.md, записями и вложениями. Корзина, черновики и история останутся в Stash."));
    #[cfg(not(windows))]
    ui.add(
        TextEdit::singleline(&mut app.settings.export.destination)
            .desired_width(f32::INFINITY)
            .hint_text("Папка для экспорта"),
    );
    ui.horizontal_wrapped(|ui| {
        let enabled = !app.backups.running();
        #[cfg(not(windows))]
        let enabled = enabled && !app.settings.export.destination.trim().is_empty();
        if ui
            .add_enabled_ui(enabled, |ui| {
                button(ui, format!("{}  Экспорт в Markdown…", icon::EXPORT))
            })
            .inner
            .clicked()
        {
            #[cfg(windows)]
            {
                let current = app.storage_path();
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Где создать папку экспорта Stash")
                    .set_directory(current.parent().unwrap_or(current))
                    .pick_folder()
                {
                    app.start_markdown_export(path);
                }
            }
            #[cfg(not(windows))]
            app.start_markdown_export(PathBuf::from(app.settings.export.destination.trim()));
        }
        ui.checkbox(&mut app.settings.export.archive, "Включить архив");
    });
    if let Some((path, entries, files)) = &app.settings.export.completed {
        ui.horizontal_wrapped(|ui| {
            ui.label(small(format!(
                "Экспорт завершён. Записей — {entries}, вложений — {files}"
            )));
            if compact_button(ui, "Открыть экспорт").clicked() {
                if let Err(err) = settings::open_folder(path) {
                    app.settings.error = Some(format!("Не удалось открыть папку. {err}"));
                }
            }
        });
        ui.add(
            Label::new(small(path.display().to_string()))
                .wrap()
                .selectable(true),
        );
    }
}
