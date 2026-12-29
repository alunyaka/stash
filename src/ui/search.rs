//! A full-library search is independent of each section's local filter and of
//! the quick picker. Only the worker opens files or executes a search query.
mod collections;
mod origins;
use super::*;
use crate::store::{
    global_search::{self, Hit, Update, QUERY_LIMIT},
    links::{Links, Target},
};
pub(super) use collections::pinned;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    time::{Duration, Instant},
};

struct Job {
    cancel: Arc<AtomicBool>,
    updates: Receiver<Result<Update, String>>,
}

impl Job {
    fn start(root: PathBuf, links: Arc<Links>, query: String) -> std::io::Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (sender, updates) = mpsc::sync_channel(64);
        std::thread::Builder::new()
            .name("stash-library-search".into())
            .spawn(move || {
                let now = chrono::Local::now().naive_local();
                if let Err(e) = global_search::run(&root, &links, &query, now, &stop, |update| {
                    sender.send(Ok(update)).is_ok()
                }) {
                    let _ = sender.send(Err(e.to_string()));
                }
            })?;
        Ok(Self { cancel, updates })
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

const TITLES: [&str; 4] = ["Заметки", "Задачи", "Сниппеты", "Файлы"];

#[derive(Default)]
struct Results {
    groups: [Vec<Hit>; 4],
    filter: Option<usize>,
    selected: usize,
    files: usize,
    scanned: usize,
    fresh: bool,
    unreadable: usize,
}

impl Results {
    fn add(&mut self, hit: Hit) {
        let index = match hit.target {
            Target::Note(_) => 0,
            Target::Task(..) => 1,
            Target::Snippet(_) => 2,
            Target::File(..) => 3,
        };
        self.groups[index].push(hit);
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Initial { hits, files } => {
                self.files = files;
                self.fresh = true;
                for hit in hits {
                    self.add(hit);
                }
            }
            Update::Scanned { hit, unreadable } => {
                self.scanned += 1;
                self.unreadable += usize::from(unreadable);
                if let Some(hit) = hit {
                    self.add(hit);
                }
            }
        }
    }

    fn visible(&self) -> impl Iterator<Item = (usize, &Vec<Hit>)> {
        self.groups
            .iter()
            .enumerate()
            .filter(|(index, group)| !group.is_empty() && self.filter.is_none_or(|f| f == *index))
    }

    // Keep headings out of keyboard selection and map only visible rows,
    // including the headings, into the scroll area.
    fn list(&mut self, ui: &mut Ui, links: &Links, keys: Keys) -> Option<(Target, Option<usize>)> {
        let c = palette(ui.ctx());
        let total: usize = self.groups.iter().map(Vec::len).sum();
        if total == 0 {
            return None;
        }
        let mut reset = std::mem::take(&mut self.fresh);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            let mut active = self.filter;
            if tab_button(ui, &format!("Все  {total}"), active.is_none()).clicked() {
                active = None;
            }
            for (i, group) in self.groups.iter().enumerate() {
                if !group.is_empty()
                    && tab_button(
                        ui,
                        &format!("{}  {}", TITLES[i], group.len()),
                        active == Some(i),
                    )
                    .clicked()
                {
                    active = Some(i);
                }
            }
            if self.filter != active {
                self.filter = active;
                self.selected = 0;
                reset = true;
            }
        });
        ui.add_space(6.);
        let count = self.visible().map(|(_, g)| g.len()).sum::<usize>();
        if keys.down {
            self.selected = (self.selected + 1).min(count.saturating_sub(1));
        }
        if keys.up {
            self.selected = self.selected.saturating_sub(1);
        }
        if keys.enter {
            return self
                .visible()
                .flat_map(|(_, g)| g)
                .nth(self.selected)
                .map(|hit| (hit.target, hit.line));
        }
        let mut open = None;
        const H: f32 = 52.;
        ui.spacing_mut().item_spacing.y = 1.;
        let mut scroll = ScrollArea::vertical()
            .id_salt("library-results")
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, H, count + self.visible().count(), |ui, range| {
            let mut first = 0;
            let mut base = 0;
            let origin = ui.next_widget_position();
            for (index, group) in self.visible() {
                let end = first + group.len() + 1;
                if range.contains(&first) {
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), H));
                    let title = ui.painter().text(
                        rect.left_center() + vec2(8., 4.),
                        Align2::LEFT_CENTER,
                        TITLES[index],
                        bold_font(15.),
                        c.muted,
                    );
                    ui.painter().hline(
                        title.right() + 12. ..=rect.right(),
                        title.center().y,
                        Stroke::new(1_f32, c.line),
                    );
                }
                if (keys.up || keys.down) && (base..base + group.len()).contains(&self.selected) {
                    let row = first + 1 + self.selected - base;
                    let top = origin
                        + vec2(
                            0.,
                            (row as f32 - range.start as f32) * (H + ui.spacing().item_spacing.y),
                        );
                    ui.scroll_to_rect(Rect::from_min_size(top, vec2(1., H)), None);
                }
                for row in (first + 1).max(range.start)..end.min(range.end) {
                    let within = row - first - 1;
                    let hit = &group[within];
                    let selected = base + within == self.selected;
                    let (area, r) =
                        ui.allocate_exact_size(vec2(ui.available_width(), H), Sense::click());
                    let Some(item) = links.get(hit.target) else {
                        continue;
                    };
                    r.widget_info(|| {
                        WidgetInfo::selected(
                            WidgetType::Button,
                            ui.is_enabled(),
                            selected,
                            &item.title,
                        )
                    });
                    let p = ui.painter();
                    if selected || r.hovered() {
                        p.rect_filled(area, 9, if selected { c.selected } else { c.hover });
                    }
                    p.text(
                        area.left_center() + vec2(20., 0.),
                        Align2::CENTER_CENTER,
                        links::kind(hit.target).0,
                        FontId::proportional(19.),
                        if selected { c.accent } else { c.muted },
                    );
                    let mut text = area.shrink2(vec2(10., 6.));
                    text.min.x += 31.;
                    list::line(
                        p,
                        text.translate(vec2(0., -10.)),
                        &item.title,
                        bold_font(15.),
                        c.ink,
                    );
                    let detail = match hit.line {
                        Some(n) => format!("Строка {n}  ·  {}", hit.detail),
                        None if hit.detail.is_empty() => item.context.clone(),
                        None => hit.detail.clone(),
                    };
                    list::line(
                        p,
                        text.translate(vec2(0., 10.)),
                        &detail,
                        FontId::proportional(13.),
                        c.muted,
                    );
                    if r.on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(&item.label)
                        .clicked()
                    {
                        open = Some((hit.target, hit.line));
                    }
                }
                first = end;
                base += group.len();
            }
        });
        open
    }
}

#[derive(Default)]
pub(crate) struct LibrarySearch {
    pub(crate) query: String,
    job: Option<Job>,
    pending_open: bool,
    due: Option<Instant>,
    results: Results,
    error: Option<String>,
    help: bool,
    picker: Option<origins::Picker>,
    collections: collections::Panel,
}

impl LibrarySearch {
    pub(crate) fn dismiss_panel(&mut self) -> bool {
        if self.picker.take().is_some() {
            true
        } else if self.collections.opened {
            self.collections.close();
            true
        } else {
            std::mem::take(&mut self.help)
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.picker = None;
        self.pending_open = false;
        self.job = None;
        self.results = Results::default();
        self.error = None;
        self.due = (!self.query.trim().is_empty()).then(Instant::now);
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(worker) = &self.job {
            for _ in 0..128 {
                match worker.updates.try_recv() {
                    Ok(Ok(update)) => self.results.update(update),
                    Ok(Err(message)) => self.error = Some(message),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.job = None;
                        break;
                    }
                }
            }
            if self.job.is_some() {
                ctx.request_repaint_after(Duration::from_millis(32));
            }
        }
    }
}

impl App {
    pub(crate) fn open_search(&mut self, query: String) {
        if self.editing() || self.edit_tags || self.moving() || self.tasks.editing() {
            return;
        }
        self.end_selection();
        self.library_search.collections.close();
        self.library_search.help = false;
        self.library_search.query = query;
        self.library_search.invalidate();
        self.navigate(Page::Search);
    }
}

#[derive(Default)]
struct Keys {
    up: bool,
    down: bool,
    enter: bool,
}

impl Keys {
    fn read(ui: &Ui, id: Id) -> Self {
        if !ui.memory(|m| m.has_focus(id)) {
            return Self::default();
        }
        ui.input_mut(|i| Self {
            up: i.consume_key(Modifiers::NONE, Key::ArrowUp),
            down: i.consume_key(Modifiers::NONE, Key::ArrowDown),
            enter: i.consume_key(Modifiers::NONE, Key::Enter),
        })
    }
}

fn field(
    search: &mut LibrarySearch,
    ui: &mut Ui,
    focus: &mut bool,
    root: impl FnOnce() -> PathBuf,
) -> Keys {
    let c = palette(ui.ctx());
    let id = Id::new("library-search");
    let keys = Keys::read(ui, id);
    ui.horizontal(|ui| {
        ui.label(bold("Поиск по библиотеке", 22.));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if tool(
                ui,
                icon::QUESTION,
                "Как искать",
                if search.help { c.accent } else { c.muted },
            )
            .clicked()
            {
                search.help = !search.help;
                search.picker = None;
            }
            search.collections.header(ui, &search.query);
            if search.collections.opened {
                search.picker = None;
            }
        });
    });
    ui.add_space(8.);
    let focused = ui.memory(|m| m.has_focus(id)) || *focus;
    Frame::new()
        .fill(if focused { c.panel } else { c.pale })
        .corner_radius(11)
        .stroke(Stroke::new(1_f32, if focused { c.accent } else { c.line }))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(icon::MAGNIFYING_GLASS)
                        .size(19.)
                        .color(if focused { c.accent } else { c.muted }),
                );
                let mut toggle = false;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = format!("{}  Источники", icon::FUNNEL_SIMPLE);
                    toggle = tab_button(ui, &label, search.picker.is_some())
                        .on_hover_text("Выбрать сайт или приложение")
                        .clicked();
                    if !search.query.is_empty()
                        && tool(ui, icon::X, "Очистить запрос", c.muted).clicked()
                    {
                        search.query.clear();
                        search.collections.close();
                        search.invalidate();
                        *focus = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let width = ui.available_width().max(60.);
                        let input = ui.add(
                            TextEdit::singleline(&mut search.query)
                                .id(id)
                                .char_limit(QUERY_LIMIT)
                                .desired_width(width)
                                .font(FontId::proportional(16.))
                                .frame(false)
                                .margin(Margin::symmetric(0, 6))
                                .hint_text("Слова, #теги, имена и содержимое файлов"),
                        );
                        if std::mem::take(focus) {
                            input.request_focus();
                        }
                        if input.changed() {
                            search.collections.close();
                            search.invalidate();
                            if let Some(due) = &mut search.due {
                                *due += Duration::from_millis(180);
                            }
                        }
                    });
                });
                if toggle {
                    if search.picker.take().is_none() {
                        search.help = false;
                        search.collections.close();
                        search.picker = Some(origins::Picker::new(root(), ui.ctx().clone()));
                    } else {
                        *focus = true;
                    }
                }
            });
        });
    if search.help {
        ScrollArea::vertical().id_salt("search-help").max_height((ui.available_height()*0.4).max(64.)).show(ui, |ui| {
            for line in [
                "Слова можно сочетать с фильтрами. Фразу для точного поиска возьмите в двойные кавычки.",
                "Виды   type:note   type:task   type:snippet   type:file   type:image",
                "Теги включают подкатегории   #работа   #работа/отчёты   no:tags",
                "Свойства   is:starred   is:pinned   is:broken   lang:yara   ext:log",
                "Источники   site:example.org   app:chrome   app:\"Google Chrome\"   has:source",
                "Для поиска в приложении, заголовке окна, адресе или пути файла используйте source:\"часть текста\".",
                "Сайт включает поддомены. Запросы по источникам не попадают в историю.",
                "Создано   date:today   after:7d   after:2026-03-01   before:2026-04-01",
                "Задачи   due:today   no:date   overdue   is:open   is:done",
                "Используйте ↑ и ↓ для выбора, Enter для перехода. Архив и корзина исключены.",
            ] {
                ui.label(small(line));
            }
        });
    }
    keys
}

fn suggestions(ui: &mut Ui, search: &mut LibrarySearch, focus: &mut bool) {
    ui.add_space(14.);
    ui.label(bold("Быстрые фильтры", 16.));
    ui.add_space(4.);
    ui.horizontal_wrapped(|ui| {
        for (name, query) in [
            ("Важные", "is:starred"),
            ("Без тегов", "no:tags"),
            ("Закреплённые", "is:pinned"),
            ("Просроченные задачи", "type:task overdue"),
            ("Логи за неделю", "ext:log after:7d"),
            ("Сниппеты YARA", "lang:yara"),
            ("Изображения", "type:image"),
            ("Неразрешённые ссылки", "is:broken"),
            ("С источником", "has:source"),
        ] {
            if tag_chip(ui, name).on_hover_text(query).clicked() {
                search.query = format!("{query} ");
                search.invalidate();
                *focus = true;
            }
        }
    });
    ui.add_space(12.);
    ui.label(small(
        "Например, site:example.org #работа или app:chrome after:7d",
    ));
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let blocked = app.modal_open() || app.moving();
    let search = &mut app.library_search;
    let c = palette(ui.ctx());
    let mut keys = field(search, ui, &mut app.focus, || {
        app.db.lock().unwrap().root().to_owned()
    });
    if blocked
        || search.picker.is_some()
        || search.collections.opened
        || search.help
        || ui.input(|i| i.pointer.any_pressed())
    {
        search.pending_open = false;
    }
    if blocked {
        keys = Keys::default();
    }
    ui.add_space(8.);
    if let Some(picker) = &mut search.picker {
        if let Some(query) = picker.show(ui, &search.query) {
            search.query = query;
            search.invalidate();
            app.focus = true;
            ui.ctx().request_repaint();
        }
        return;
    }
    if search.collections.opened || search.query.trim().is_empty() {
        search.poll(ui.ctx());
        ScrollArea::vertical()
            .id_salt("library-collections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !search.collections.opened {
                    suggestions(ui, search, &mut app.focus);
                }
                if let Some(query) = search.collections.show(ui, &app.db) {
                    search.query = query;
                    search.invalidate();
                    app.focus = true;
                    ui.ctx().request_repaint();
                }
            });
        return;
    }
    if let Some(due) = search.due {
        let delay = due.saturating_duration_since(Instant::now());
        if keys.enter || delay.is_zero() {
            search.due = None;
            let root = app.db.lock().unwrap().root().to_owned();
            match Job::start(root, app.links.clone(), search.query.clone()) {
                Ok(job) => search.job = Some(job),
                Err(err) => search.error = Some(err.to_string()),
            }
        } else {
            ui.ctx().request_repaint_after(delay);
        }
    }
    search.poll(ui.ctx());
    if let Some(error) = &search.error {
        ui.colored_label(c.red, error);
        return;
    }
    let results = &mut search.results;
    if search.job.is_some() || search.due.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(small(if results.files == 0 {
                "Поиск…".to_owned()
            } else {
                format!("Проверено файлов {} из {}", results.scanned, results.files)
            }));
        });
    } else if results.groups.iter().all(Vec::is_empty) {
        ui.label(small("Совпадений нет. Попробуйте убрать часть фильтров."));
    }
    if results.unreadable > 0 {
        ui.label(small(format!(
            "Пропущено двоичных или недоступных файлов — {}",
            results.unreadable
        )));
    }
    let entered = keys.enter;
    // Enter immediately after typing must survive debounce and a slow disk.
    if search.pending_open && !blocked && results.visible().next().is_some() {
        keys.enter = true;
        search.pending_open = false;
    } else if search.job.is_none() {
        search.pending_open = false;
    } else if entered && results.visible().next().is_none() {
        search.pending_open = true;
    }
    let selected = results.list(ui, &app.links, keys);
    if entered || selected.is_some() {
        if let Err(e) = search.collections.remember(&app.db, &search.query) {
            app.error(e);
        }
    }
    if let Some((target, line)) = selected {
        app.open_target(target);
        if let Some(n) = line {
            app.file_browser.jump_to_line(n);
        }
    }
}
