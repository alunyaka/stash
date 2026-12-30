//! An article import never takes ownership of an editor draft or clipboard.
use super::*;
use crate::{
    article::{self, Article},
    store::Incoming,
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    time::Duration,
};

pub(crate) struct Import {
    load: Load,
    window: bool,
    url: bool,
    tags: String,
}

struct Reader {
    cancel: Arc<AtomicBool>,
    result: Receiver<anyhow::Result<Article>>,
}

enum Load {
    Reading(Reader),
    Ready(Box<Article>),
    Failed(String),
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Import {
    fn poll(&mut self, ctx: &Context) {
        if let Load::Reading(reader) = &self.load {
            self.load = match reader.result.try_recv() {
                Ok(Ok(article)) => Load::Ready(Box::new(article)),
                Ok(Err(err)) => Load::Failed(format!("{err:#}")),
                Err(TryRecvError::Disconnected) => Load::Failed("Чтение файла прервано".into()),
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(80));
                    return;
                }
            };
        }
    }
}

impl App {
    pub(crate) fn receive_files(&mut self, ctx: &Context, files: Vec<Incoming>) {
        if let [Incoming::File(path)] = files.as_slice() {
            if article::is_package(path) {
                self.begin_article(ctx, path.clone());
                return;
            }
        }
        if files
            .iter()
            .any(|file| matches!(file, Incoming::File(path) if article::is_package(path)))
        {
            self.error("Для импорта статьи перетащите один файл .stashpage.");
            return;
        }
        if files.is_empty() {
            return;
        }
        if self.page == Page::Tasks {
            if let Some(crate::store::links::Target::Task(id, _)) = self.tasks.current_target() {
                self.import_task_files(ctx, id, files);
                return;
            }
        }
        if self.page == Page::Compose {
            let snippet = match &self.edit {
                Some(edit) => note_syntax::snippet(&edit.draft.body, &edit.tags),
                None => note_syntax::snippet(&self.draft.body, &self.draft_tags),
            };
            if snippet.is_none() {
                let id = Id::new(if self.editing() { "edit-body" } else { "draft" });
                match attachment::insert_inline(ctx, id, self.active_draft(), files) {
                    Ok(_) => self.draft_changed(),
                    Err(e) => self.error(e),
                }
                return;
            }
        }
        self.attach(files);
    }

    pub(crate) fn begin_article(&mut self, ctx: &Context, path: PathBuf) {
        if self.editing() || self.edit_tags || self.tasks.editing() || self.moving() {
            self.error("Завершите редактирование или перенос перед импортом статьи.");
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (sender, receiver) = mpsc::channel();
        let wake = ctx.clone();
        let job = std::thread::Builder::new()
            .name("stash-read-article".into())
            .spawn(move || {
                let result = article::read(&path, &stop);
                if sender.send(result).is_ok() {
                    wake.request_repaint();
                }
            });
        if let Err(err) = job {
            self.error(format!("Не удалось открыть статью. {err}"));
            return;
        }
        self.article = Some(Import {
            load: Load::Reading(Reader {
                cancel,
                result: receiver,
            }),
            url: self.source_prefs.url,
            window: self.source_prefs.window,
            tags: String::new(),
        });
        ctx.request_repaint();
    }
}

impl Import {
    fn summary(&mut self, ui: &mut Ui, c: Palette) {
        let article = match &self.load {
            Load::Reading(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Проверяем текст и иллюстрации…");
                });
                return;
            }
            Load::Failed(err) => {
                ui.colored_label(c.red, err);
                return;
            }
            Load::Ready(article) => article,
        };
        let source = &article.source;
        ui.add(Label::new(bold(&source.title, 17.).color(c.ink)).wrap());
        ui.add(Label::new(small(&source.url).color(c.muted)).truncate())
            .on_hover_text(&source.url);
        let info = format!("{}  ·  Иллюстраций — {}", source.app, article.tokens.len());
        ui.label(small(info).color(c.muted));
        ui.add_space(8.);
        Frame::new()
            .fill(c.pale)
            .corner_radius(8)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::TAG).color(c.muted));
                    ui.add(
                        TextEdit::singleline(&mut self.tags)
                            .char_limit(512)
                            .frame(false)
                            .margin(Margin::ZERO)
                            .hint_text("Теги через пробел")
                            .desired_width(ui.available_width()),
                    );
                });
            });
        ui.add_space(8.);
        ui.label(bold("Сохранить с этой статьёй", 14.).color(c.ink));
        ui.checkbox(&mut self.url, "Адрес страницы");
        ui.checkbox(&mut self.window, "Браузер и заголовок страницы");
        ui.add_space(4.);
        let hint = "Текст, ссылки и картинки войдут в новую заметку. Исходный файл .stashpage останется на диске.";
        ui.label(small(hint).color(c.muted));
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    let Some(mut pending) = app.article.take() else {
        return;
    };
    pending.poll(ctx);
    let c = palette(ctx);
    let mut import = false;
    let mut cancel = false;
    let ready = matches!(pending.load, Load::Ready(_));
    let dismiss = if matches!(pending.load, Load::Failed(_)) {
        "Закрыть"
    } else {
        "Отмена"
    };
    let response = Modal::new(Id::new("import-article"))
        .frame(border(c).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 90.).clamp(280., 540.));
            ui.horizontal(|ui| {
                ui.label(bold("Импорт статьи", 19.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    cancel = tool(ui, icon::X, "Закрыть", c.muted).clicked();
                });
            });
            ui.separator();
            ScrollArea::vertical()
                .id_salt("article-summary")
                .max_height((ctx.screen_rect().height() - 175.).clamp(120., 460.))
                .auto_shrink([false, true])
                .show(ui, |ui| pending.summary(ui, c));
            ui.separator();
            let tags = crate::app::parse_tags(&pending.tags);
            let snippet = tags.iter().any(|t| stash::snippets::is_snippet(t));
            if snippet {
                ui.colored_label(c.red, "Для статьи выберите тег за пределами snippets.");
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 35.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if ready {
                        import = ui
                            .add_enabled_ui(!snippet, |ui| primary(ui, "Сохранить статью"))
                            .inner
                            .clicked();
                    }
                    cancel |= button(ui, dismiss).clicked();
                },
            );
            tags
        });
    if cancel || response.should_close() {
        return;
    }
    if import {
        if let Load::Ready(mut article) = pending.load {
            article.draft.tags = response.inner;
            if !pending.url {
                article.source.url.clear();
            }
            if !pending.window {
                article.source.app.clear();
                article.source.title.clear();
            }
            app.import_article(ctx, *article);
        }
        return;
    }
    app.article = Some(pending);
}
