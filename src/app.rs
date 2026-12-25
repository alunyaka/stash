use crate::{
    store::{Catalog, Draft, Entry, Incoming, Store},
    ui,
};
use eframe::egui::{self, Context, Key, Modifiers, ViewportCommand};
use std::time::{Duration, Instant};

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Page {
    List,
    Compose,
    Detail,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Confirm {
    Delete,
    Clear,
    Quit,
}

const PAGE_SIZE: usize = 100;

pub struct App {
    db: Store,
    pub page: Page,
    pub rows: Vec<Entry>,
    pub selected: usize,
    pub query: String,
    pub starred_only: bool,
    pub limit: usize,
    pub more: bool,
    pub draft: Draft,
    pub draft_tags: String,
    pub detail_tags: String,
    pub focus: bool,
    pub scroll: bool,
    pub previews: ui::Previews,
    pub confirm: Option<Confirm>,
    pub notice: Option<(String, Instant)>,
    pub help: bool,
    pub errors: Vec<String>,
    pub quick: ui::Quick,
    pub catalog: Catalog,
    pub thumbnails: ui::Thumbnails,
    pub edit_tags: bool,
    pub raw_view: bool,
    pub collapsed: bool,
    tray: bool,
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(windows)]
    shell: Option<crate::shell::Shell>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, db: Store) -> Self {
        ui::setup(&cc.egui_ctx);
        #[cfg(windows)]
        let hwnd = crate::desktop::hwnd(cc);
        let mut app = Self {
            db,
            page: Page::List,
            rows: vec![],
            selected: 0,
            query: String::new(),
            starred_only: false,
            limit: PAGE_SIZE,
            more: false,
            draft: Draft::default(),
            draft_tags: String::new(),
            detail_tags: String::new(),
            focus: true,
            scroll: false,
            previews: ui::Previews::default(),
            confirm: None,
            notice: None,
            help: false,
            errors: vec![],
            quick: ui::Quick::default(),
            catalog: Catalog::default(),
            thumbnails: ui::Thumbnails::default(),
            edit_tags: false,
            raw_view: false,
            collapsed: false,
            tray: false,
            #[cfg(windows)]
            hwnd,
            #[cfg(windows)]
            shell: None,
        };
        #[cfg(windows)]
        if hwnd != 0 {
            crate::desktop::init(hwnd);
            match crate::shell::start(cc.egui_ctx.clone(), ui::logo(), hwnd) {
                Ok(shell) => {
                    app.shell = Some(shell);
                    app.tray = true;
                }
                Err(err) => app.error(format!("Трей недоступен. {err}")),
            }
        }
        app.changed();
        app
    }

    pub fn error(&mut self, msg: impl ToString) {
        let msg = msg.to_string();
        if !self.errors.contains(&msg) {
            self.errors.push(msg);
        }
    }

    fn say(&mut self, text: &str) {
        self.notice = Some((text.to_owned(), Instant::now() + Duration::from_secs(3)));
    }

    fn changed(&mut self) {
        match self.db.catalog() {
            Ok(catalog) => self.catalog = catalog,
            Err(e) => self.error(e),
        }
        self.refresh();
    }

    pub fn refresh(&mut self) {
        let selected_id = self.rows.get(self.selected).map(|e| e.id);
        match self
            .db
            .search(&self.query, self.starred_only, self.limit + 1)
        {
            Ok(mut rows) => {
                self.more = rows.len() > self.limit;
                rows.truncate(self.limit);
                let index = rows.iter().position(|e| Some(e.id) == selected_id);
                if index.is_none() && self.page != Page::Compose {
                    self.navigate(Page::List);
                }
                self.selected = index.unwrap_or(0);
                self.rows = rows;
            }
            Err(e) => self.error(e),
        }
    }

    pub fn filter_changed(&mut self) {
        self.navigate(Page::List);
        self.limit = PAGE_SIZE;
        self.refresh();
        self.selected = 0;
        self.scroll = true;
    }

    pub fn load_more(&mut self) {
        self.limit += PAGE_SIZE;
        self.refresh();
    }

    pub fn navigate(&mut self, page: Page) {
        self.confirm = None;
        self.help = false;
        self.previews.clear();
        self.edit_tags = false;
        self.raw_view = false;
        self.page = page;
        self.focus = true;
        self.scroll = true;
        if page == Page::Detail {
            self.focus = false;
        }
    }

    fn any_draft(&self) -> bool {
        self.has_draft() || self.quick.has_draft()
    }

    pub fn has_draft(&self) -> bool {
        !self.draft.body.is_empty()
            || !self.draft.files.is_empty()
            || !self.draft_tags.is_empty()
            || self.draft.starred
    }

    pub fn star(&mut self, index: usize) {
        let item = &self.rows[index];
        match self.db.set_starred(item.id, !item.starred) {
            Ok(()) => self.changed(),
            Err(err) => self.error(err),
        }
    }

    pub fn update_tags(&mut self) {
        let id = self.rows[self.selected].id;
        match self.db.set_tags(id, &parse_tags(&self.detail_tags)) {
            Ok(()) => {
                self.edit_tags = false;
                self.changed();
                self.say("Теги обновлены");
            }
            Err(err) => self.error(err),
        }
    }

    fn reset_draft(&mut self, ctx: &Context) {
        for field in ["draft", "draft_tags"] {
            // A new draft must never undo into the previous one.
            egui::text_edit::TextEditState::default().store(ctx, egui::Id::new(field));
        }
        self.errors
            .retain(|error| !error.starts_with("Запись не сохранена."));
        self.draft = Draft::default();
        self.draft_tags.clear();
        self.previews.clear();
    }

    pub fn save(&mut self, ctx: &Context) {
        self.draft.tags = parse_tags(&self.draft_tags);
        match self.db.insert(&self.draft) {
            Ok(_) => {
                self.reset_draft(ctx);
                self.query.clear();
                self.starred_only = false;
                self.limit = PAGE_SIZE;
                self.navigate(Page::List);
                self.changed();
                self.selected = 0;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("query")));
                self.say("Запись сохранена");
            }
            Err(err) => self.error(format!("Запись не сохранена. {err:#}")),
        }
    }

    pub fn copy_selected(&mut self, ctx: &Context) {
        let Some(entry) = self.rows.get(self.selected) else {
            return;
        };
        if !entry.body.is_empty() {
            ctx.copy_text(entry.body.clone());
            self.say("Текст скопирован");
        } else {
            #[cfg(windows)]
            {
                let files: Vec<_> = entry.files.iter().map(|f| &f.path).collect();
                match arboard::Clipboard::new().and_then(|mut c| c.set().file_list(&files)) {
                    Ok(()) => self.say("Файлы скопированы"),
                    Err(_) => self.error("Не удалось скопировать файлы"),
                }
            }
        }
    }

    pub fn attach(&mut self, files: Vec<Incoming>) {
        if !files.is_empty() {
            if self.page != Page::Compose {
                self.navigate(Page::Compose);
            }
            self.draft.files.extend(files);
        }
    }

    fn hide(&mut self, ctx: &Context) {
        self.notice = None;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    pub fn back(&mut self, ctx: &Context) {
        if self.edit_tags {
            self.edit_tags = false;
        } else if self.page != Page::List {
            self.navigate(Page::List);
        } else if self.tray {
            self.hide(ctx);
        }
    }

    pub fn confirm_action(&mut self, ctx: &Context, action: Confirm) {
        self.confirm = None;
        match action {
            Confirm::Delete => {
                if self.page == Page::Compose || self.rows.is_empty() {
                    return;
                }
                match self.db.delete(self.rows[self.selected].id) {
                    Ok(()) => {
                        self.navigate(Page::List);
                        self.thumbnails.clear();
                        self.changed();
                        self.say("Запись удалена");
                    }
                    Err(err) => self.error(err),
                }
            }
            Confirm::Clear => self.reset_draft(ctx),
            Confirm::Quit => {
                self.tray = false;
                self.reset_draft(ctx);
                self.quick = ui::Quick::default();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    #[cfg(windows)]
    fn show(&mut self, ctx: &Context, page: Page) {
        self.navigate(page);
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        crate::shell::activate(self.hwnd);
    }

    #[cfg(windows)]
    fn shell_events(&mut self, ctx: &Context) {
        use crate::shell::Action;
        while let Some(action) = self.shell.as_ref().and_then(|s| s.rx.try_recv().ok()) {
            match action {
                Action::Compose => self.quick.open(),
                Action::Search => {
                    self.quick.dismiss(ctx);
                    self.query.clear();
                    self.starred_only = false;
                    self.show(ctx, Page::List);
                    self.filter_changed();
                }
                Action::Capture(data) => {
                    let result = data.and_then(|draft| {
                        self.db.insert(&draft).map_err(|_| {
                            "Не удалось сохранить запись. Проверьте место на диске.".to_owned()
                        })
                    });
                    let message = match result {
                        Ok(_) => {
                            self.changed();
                            "Сохранено в Stash".to_owned()
                        }
                        Err(e) => e,
                    };
                    if let Some(shell) = &self.shell {
                        shell.notify(&message);
                    }
                    self.say(&message);
                }
                Action::Warning(message) => self.error(message),
                Action::Unavailable(message) => {
                    self.tray = false;
                    self.show(ctx, self.page);
                    self.error(message);
                }
                Action::Available => self.tray = true,
                Action::Quit => {
                    self.quick.dismiss(ctx);
                    if self.any_draft() {
                        self.show(ctx, self.page);
                        self.confirm = Some(Confirm::Quit);
                    } else {
                        self.confirm_action(ctx, Confirm::Quit);
                    }
                }
            }
        }
        if let Some(result) = crate::desktop::take_paste() {
            match result {
                Ok(files) => self.attach(files),
                Err(err) => self.error(err),
            }
        }
    }

    fn keyboard(&mut self, ctx: &Context) {
        let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let ctrl = |k| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, k));
        if key(Key::Escape) {
            if self.confirm.take().is_none() && !std::mem::take(&mut self.help) {
                self.back(ctx);
            }
            return;
        }
        if self.confirm.is_some() || self.help {
            return;
        }
        if ctrl(Key::N) {
            self.navigate(Page::Compose);
        } else if ctrl(Key::F) {
            self.navigate(Page::List);
        } else if self.page != Page::Compose && !self.edit_tags && !self.rows.is_empty() {
            if key(Key::ArrowDown) {
                if self.selected + 1 == self.rows.len() && self.more {
                    self.load_more();
                }
                self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1));
                self.previews.clear();
                self.scroll = true;
            } else if key(Key::ArrowUp) {
                self.selected = self.selected.saturating_sub(1);
                self.previews.clear();
                self.scroll = true;
            } else if key(Key::Enter) {
                self.navigate(Page::Detail);
            } else if self.page == Page::List
                && ctx.input(|i| i.events.contains(&egui::Event::Copy))
            {
                let id = egui::Id::new("query");
                let selecting = ctx.memory(|m| m.has_focus(id))
                    && egui::TextEdit::load_state(ctx, id)
                        .and_then(|s| s.cursor.char_range())
                        .is_some_and(|range| range.primary.index != range.secondary.index);
                if !selecting {
                    self.copy_selected(ctx);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.tray {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide(ctx);
            } else if self.any_draft() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.confirm = Some(Confirm::Quit);
            }
        }
        #[cfg(windows)]
        self.shell_events(ctx);
        if self.confirm.is_none() {
            let files = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone().map(Incoming::File))
                    .collect()
            });
            self.attach(files);
        }
        self.keyboard(ctx);
        ui::render(self, ctx);
        if ui::quick_window(&mut self.quick, &mut self.db, ctx) {
            self.changed();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        #[cfg(windows)]
        crate::desktop::editor_window(
            if self.page == Page::Compose && self.confirm.is_none() && !self.help {
                self.hwnd
            } else {
                0
            },
        );
    }
}

pub fn parse_tags(tags: &str) -> Vec<String> {
    tags.split(|c: char| c.is_whitespace() || c == ',')
        .map(|t| t.trim_start_matches('#'))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests;
