//! Named searches and the history of explicit searches share a single panel.
//! Its cache contains definitions only, so a click always re-runs the query.
use super::*;
use crate::store::{
    global_search::{Collection, SavedSearches, NAME_LIMIT},
    Store,
};
use std::sync::Mutex;

type Db = Arc<Mutex<Store>>;

#[derive(Default)]
pub(super) struct Panel {
    cache: Option<SavedSearches>,
    pub opened: bool,
    filter: String,
    edit: Option<Editor>,
    confirm: Option<i64>,
    error: Option<String>,
}

struct Editor {
    id: Option<i64>,
    name: String,
    query: String,
    pinned: bool,
    focus: bool,
}

enum Action {
    Open(String),
    Edit(Collection),
    Pin(i64, bool),
    Delete(i64),
    Clear(bool),
}

impl Panel {
    pub fn close(&mut self) {
        self.opened = false;
        self.filter.clear();
        self.edit = None;
        self.confirm = None;
        self.error = None;
    }

    fn load(&mut self, db: &Db) {
        if self.cache.is_none() {
            self.cache = Some(match db.lock().unwrap().saved_searches() {
                Ok(data) => data,
                Err(e) => {
                    self.error = Some(e.to_string());
                    SavedSearches::default()
                }
            });
        }
    }

    pub fn remember(&mut self, db: &Db, query: &str) -> anyhow::Result<()> {
        if global_search::uses_sources(query) {
            return Ok(());
        }
        self.load(db);
        if self.cache.as_ref().is_some_and(|data| {
            data.remember && data.recent.first().is_none_or(|s| s != query.trim())
        }) {
            db.lock().unwrap().remember_search(query)?;
            self.cache = None;
        }
        Ok(())
    }

    pub fn header(&mut self, ui: &mut Ui, query: &str) {
        if tab_button(
            ui,
            &format!("{}  Подборки", icon::BOOKMARKS_SIMPLE),
            self.opened,
        )
        .on_hover_text("Сохранённые запросы и история")
        .clicked()
        {
            let open = !self.opened;
            self.close();
            self.opened = open;
        }
        if !query.trim().is_empty()
            && compact_button(ui, format!("{}  Сохранить", icon::BOOKMARK_SIMPLE))
                .on_hover_text("Сохранить текущий запрос как подборку")
                .clicked()
        {
            self.close();
            self.opened = true;
            self.edit = Some(Editor {
                id: None,
                name: String::new(),
                query: query.trim().into(),
                pinned: true,
                focus: true,
            });
        }
    }

    pub fn show(&mut self, ui: &mut Ui, db: &Db) -> Option<String> {
        self.load(db);
        ui.add_space(12.);
        if let Some(err) = &self.error {
            ui.colored_label(palette(ui.ctx()).red, err);
        }
        if let Some(form) = &mut self.edit {
            ui.label(bold(
                if form.id.is_some() {
                    "Изменить подборку"
                } else {
                    "Новая подборка"
                },
                17.,
            ));
            let name = ui.add(
                TextEdit::singleline(&mut form.name)
                    .id(Id::new("collection-name"))
                    .char_limit(NAME_LIMIT)
                    .desired_width(f32::INFINITY)
                    .hint_text("Название подборки"),
            );
            if std::mem::take(&mut form.focus) {
                name.request_focus();
            }
            let query = ui.add(
                TextEdit::singleline(&mut form.query)
                    .char_limit(QUERY_LIMIT)
                    .desired_width(f32::INFINITY)
                    .hint_text("Поисковый запрос"),
            );
            if global_search::uses_sources(&form.query) {
                ui.label(small(
                    "Запрос останется в подборке даже после удаления источников.",
                ));
            }
            ui.checkbox(&mut form.pinned, "Закрепить в боковой панели");
            let mut save = (name.lost_focus() || query.lost_focus())
                && ui.input(|i| i.key_pressed(Key::Enter));
            let mut cancel = false;
            ui.horizontal(|ui| {
                save |= primary(ui, "Сохранить подборку").clicked();
                cancel = compact_button(ui, "Отмена").clicked();
            });
            if cancel {
                self.close();
            } else if save {
                let result =
                    db.lock()
                        .unwrap()
                        .save_search(form.id, &form.name, &form.query, form.pinned);
                match result {
                    Ok(()) => {
                        let query = form.query.trim().to_owned();
                        self.cache = None;
                        self.close();
                        return Some(query);
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
            return None;
        }
        let data = self.cache.as_ref()?;
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(bold("Мои подборки", 16.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !data.collections.is_empty() || !data.recent.is_empty() {
                    ui.add(
                        TextEdit::singleline(&mut self.filter)
                            .char_limit(100)
                            .desired_width(240.)
                            .hint_text("Найти подборку или запрос"),
                    );
                }
            });
        });
        if data.collections.is_empty() {
            ui.label(small(
                "Введите запрос и нажмите «Сохранить». Подборка обновляется при каждом открытии.",
            ));
        }
        let term = self.filter.trim().to_lowercase();
        let mut matched = false;
        for item in &data.collections {
            if item.name.to_lowercase().contains(&term) || item.query.to_lowercase().contains(&term)
            {
                matched = true;
                ui.push_id(item.id, |ui| {
                    if self.confirm == Some(item.id) {
                        ui.horizontal(|ui| {
                            if compact_danger(ui, "Удалить подборку").clicked() {
                                action = Some(Action::Delete(item.id));
                            }
                            if compact_button(ui, "Отмена").clicked() {
                                self.confirm = None;
                            }
                            ui.add(Label::new(small(&item.name)).truncate());
                        });
                    } else {
                        ui.horizontal(|ui| {
                            let (icon, hint, ink) = if item.pinned {
                                (icon::PUSH_PIN_SLASH, "Открепить", palette(ui.ctx()).accent)
                            } else {
                                (icon::PUSH_PIN, "Закрепить", palette(ui.ctx()).muted)
                            };
                            if small_tool(ui, icon, hint, ink).clicked() {
                                action = Some(Action::Pin(item.id, !item.pinned));
                            }
                            let width = ui.available_width() - 70.;
                            if row(ui, &item.name, Some(&item.query), width) {
                                action = Some(Action::Open(item.query.clone()));
                            }
                            let c = palette(ui.ctx());
                            if small_tool(ui, icon::PENCIL_SIMPLE, "Изменить", c.muted).clicked()
                            {
                                action = Some(Action::Edit(item.clone()));
                            }
                            if small_tool(ui, icon::TRASH, "Удалить подборку", c.muted).clicked()
                            {
                                self.confirm = Some(item.id);
                            }
                        });
                    }
                });
            }
        }
        ui.add_space(10.);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(bold("Недавние запросы", 16.));
            let mut remember = data.remember;
            if ui.checkbox(&mut remember, "Запоминать").on_hover_text(
                "Только подтверждённые запросы в этой библиотеке. При отключении история очищается."
            ).changed() {
                action = Some(Action::Clear(remember));
            }
            if !data.recent.is_empty() && compact_button(ui, "Очистить историю").clicked()
            {
                action = Some(Action::Clear(data.remember));
            }
        });
        for query in &data.recent {
            if query.to_lowercase().contains(&term) {
                matched = true;
                ui.horizontal(|ui| {
                    ui.label(small(icon::CLOCK_COUNTER_CLOCKWISE));
                    if row(ui, query, None, ui.available_width()) {
                        action = Some(Action::Open(query.clone()));
                    }
                });
            }
        }
        if !matched && !term.is_empty() {
            ui.label(small("Нет совпадений"));
        } else if data.recent.is_empty() && data.remember {
            ui.label(small(
                "Здесь появятся последние 20 запросов после Enter или открытия результата.",
            ));
        }
        let result = match action? {
            Action::Open(query) => {
                self.close();
                return Some(query);
            }
            Action::Edit(item) => {
                self.opened = true;
                self.edit = Some(Editor {
                    id: Some(item.id),
                    name: item.name,
                    query: item.query,
                    pinned: item.pinned,
                    focus: true,
                });
                ui.ctx().request_repaint();
                return None;
            }
            Action::Pin(id, pinned) => db.lock().unwrap().pin_search(id, pinned),
            Action::Delete(id) => db.lock().unwrap().delete_search(id),
            Action::Clear(remember) => db.lock().unwrap().clear_search_history(remember),
        };
        self.cache = None;
        self.confirm = None;
        self.error = result.err().map(|e| e.to_string());
        ui.ctx().request_repaint();
        None
    }
}

pub(super) fn choice_row(ui: &mut Ui, title: &str, active: bool) -> bool {
    search_row(ui, title, None, ui.available_width(), active)
}

fn row(ui: &mut Ui, title: &str, query: Option<&str>, width: f32) -> bool {
    search_row(ui, title, query, width, false)
}

fn search_row(ui: &mut Ui, title: &str, query: Option<&str>, width: f32, active: bool) -> bool {
    let c = palette(ui.ctx());
    let height = if query.is_some() { 45. } else { 28. };
    let (area, r) = ui.allocate_exact_size(vec2(width.max(50.), height), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    let p = ui.painter();
    if active || r.hovered() || r.has_focus() {
        p.rect_filled(area, 7, if active { c.selected } else { c.hover });
    }
    let area = area.shrink2(vec2(8., 0.));
    if let Some(query) = query {
        list::line(
            p,
            area.translate(vec2(0., -9.)),
            title,
            bold_font(15.),
            c.ink,
        );
        list::line(
            p,
            area.translate(vec2(0., 10.)),
            query,
            FontId::proportional(13.),
            c.muted,
        );
    } else {
        list::line(p, area, title, FontId::proportional(14.), c.ink);
    }
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(query.unwrap_or(title))
        .clicked()
}

pub(in crate::ui) fn pinned(app: &mut App, ui: &mut Ui, c: Palette) {
    if app.moving() || ui.available_height() < 130. {
        return;
    }
    let panel = &mut app.library_search.collections;
    panel.load(&app.db);
    let Some(data) = &panel.cache else { return };
    if !data.collections.first().is_some_and(|item| item.pinned) {
        return;
    }
    let mut open = None;
    let h = ui.spacing().interact_size.y;
    ui.add_space(8.);
    let height = (((ui.available_height() - 94.) / (h + 1.))
        .floor()
        .clamp(1., 4.))
        * (h + 1.);
    ScrollArea::vertical()
        .id_salt("pinned-searches")
        .max_height(height)
        .min_scrolled_height(0.)
        .show(ui, |ui| {
            for item in data.collections.iter().take_while(|item| item.pinned) {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), h));
                let id = Id::new(("pinned-search", item.id));
                let hit = ui.interact(rect, id, Sense::click());
                let active =
                    app.page == Page::Search && app.library_search.query.trim() == item.query;
                hit.widget_info(|| {
                    WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), active, &item.name)
                });
                list::rail_highlight(ui, id, rect, active, hit.hovered(), c);
                let ink = if active || hit.hovered() {
                    c.rail_title
                } else {
                    c.rail_text
                };
                ui.painter().text(
                    rect.left_center() + vec2(27., 0.),
                    Align2::CENTER_CENTER,
                    icon::BOOKMARK_SIMPLE,
                    FontId::proportional(17.),
                    if active { c.rail_accent } else { ink },
                );
                let mut area = rect;
                area.min.x += 44.;
                area.max.x -= 8.;
                list::line(
                    ui.painter(),
                    area,
                    &item.name,
                    FontId::proportional(14.),
                    ink,
                );
                if hit
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(&item.query)
                    .clicked()
                {
                    open = Some(item.query.clone());
                }
            }
        });
    if let Some(query) = open {
        app.open_search(query);
    }
}
