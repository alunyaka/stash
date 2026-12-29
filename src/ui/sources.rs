//! Read metadata only for the item being viewed. Nothing here visits the web
//! or checks the original file path in the background.
use super::*;
use crate::app::Origin;
use crate::store::{global_search, Entry, EntrySources, GalleryItem, Store};
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct Sources {
    entry: Option<(i64, EntrySources)>,
    file: Option<(i64, usize, Option<String>)>,
    dialog: Option<Dialog>,
}

struct Dialog {
    id: i64,
    file: Option<usize>,
    data: EntrySources,
    names: Vec<String>,
    confirm: bool,
    error: Option<String>,
}

impl Sources {
    pub(crate) fn open(&self) -> bool {
        self.dialog.is_some()
    }

    pub(crate) fn close(&mut self) {
        self.dialog = None;
    }

    pub(super) fn entry_button(&mut self, ui: &mut Ui, db: &Mutex<Store>, entry: &Entry) {
        if self.entry.as_ref().map(|(id, _)| *id) != Some(entry.id) {
            let Ok(data) = db.lock().unwrap().sources(entry.id) else {
                return;
            };
            self.entry = Some((entry.id, data));
        }
        let Some((_, data)) = &self.entry else {
            return;
        };
        if data.is_empty() {
            return;
        }
        let summary = if !data.capture.app.is_empty() {
            data.capture.app.as_str()
        } else if !data.capture.url.is_empty() {
            "Веб-страница"
        } else if !data.capture.title.is_empty() {
            "Окно"
        } else {
            "Вложения"
        };
        if source_button(ui, summary) {
            self.dialog = Some(Dialog {
                id: entry.id,
                file: None,
                data: data.clone(),
                names: entry.files.iter().map(|f| f.name.clone()).collect(),
                confirm: false,
                error: None,
            });
        }
    }

    pub(super) fn file_button(&mut self, ui: &mut Ui, db: &Mutex<Store>, item: &GalleryItem) {
        if self.file.as_ref().map(|(id, pos, _)| (*id, *pos))
            != Some((item.entry_id, item.position))
        {
            let Ok(path) = db.lock().unwrap().file_source(item.entry_id, item.position) else {
                return;
            };
            self.file = Some((item.entry_id, item.position, path));
        }
        if let Some((_, _, Some(path))) = &self.file {
            if source_button(ui, "Исходный путь") {
                self.show_file(item, path.clone());
            }
        }
    }

    pub(super) fn show_file(&mut self, item: &GalleryItem, path: String) {
        self.dialog = Some(Dialog {
            id: item.entry_id,
            file: Some(item.position),
            data: EntrySources {
                files: vec![(0, path)],
                ..Default::default()
            },
            names: vec![item.file.name.clone()],
            confirm: false,
            error: None,
        });
    }
}

fn source_button(ui: &mut Ui, summary: &str) -> bool {
    let c = palette(ui.ctx());
    ui.add(
        Button::new(small(format!("{}  Источник  ·  {summary}", icon::INFO)).color(c.muted))
            .frame(false)
            .truncate(),
    )
    .on_hover_text("Показать источник")
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

fn field(ui: &mut Ui, name: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    let c = palette(ui.ctx());
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 22.),
        Layout::right_to_left(Align::Center),
        |ui| {
            if small_tool(ui, icon::COPY, "Скопировать", c.muted).clicked() {
                ui.ctx().copy_text(value.to_owned());
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(bold(name, 13.).color(c.muted)).truncate())
                    .on_hover_text(name);
            });
        },
    );
    ui.add(Label::new(value).wrap().selectable(true));
    ui.add_space(7.);
}

fn page_url(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

impl App {
    /// Cancel any search still reading the previous snapshot, including
    /// the on-demand source picker. The ordinary content index is unchanged.
    pub(crate) fn sources_forgotten(&mut self) {
        self.sources = Default::default();
        self.library_search.invalidate();
        self.finder.invalidate();
        if global_search::uses_sources(&self.query) {
            self.refresh();
        }
    }

    fn search_origin(&mut self, query: String) {
        let mut trail = std::mem::take(&mut self.trail);
        if let Some(item) = self.current_target().and_then(|t| self.links.get(t)) {
            trail.push(Origin::Item(item.target, item.label.clone()));
            if trail.len() > 32 {
                trail.remove(0);
            }
        }
        self.open_search(query);
        self.trail = trail;
    }
}

pub(super) fn dialog(app: &mut App, ctx: &Context) {
    let Some(mut d) = app.sources.dialog.take() else {
        return;
    };
    let c = palette(ctx);
    let mut close = false;
    let mut forget = false;
    let mut search = None;
    let response = Modal::new(Id::new("source-details"))
        .frame(border(c).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 90.).clamp(280., 530.));
            ui.horizontal(|ui| {
                ui.label(bold(
                    if d.file.is_some() {
                        "Источник файла"
                    } else {
                        "Источник записи"
                    },
                    19.,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = tool(ui, icon::X, "Закрыть", c.muted).clicked();
                });
            });
            ui.separator();
            let reserved = if d.confirm { 246. } else { 170. };
            ScrollArea::vertical()
                .id_salt(("source-fields", d.id, d.file))
                .max_height((ctx.screen_rect().height() - reserved).clamp(90., 405.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let source = &d.data.capture;
                    field(ui, "Приложение", &source.app);
                    if !d.confirm
                        && !source.app.is_empty()
                        && compact_button(
                            ui,
                            format!("{}  Все из этого приложения", icon::MAGNIFYING_GLASS),
                        )
                        .on_hover_text("Найти в библиотеке без архива и корзины")
                        .clicked()
                    {
                        search = Some(global_search::with_source_filter("", "app", &source.app));
                    }
                    field(ui, "Заголовок окна", &source.title);
                    if let Some(url) = page_url(&source.url) {
                        field(ui, "Адрес страницы", url.as_str());
                        ui.horizontal_wrapped(|ui| {
                            if !d.confirm {
                                if let Some(site) = global_search::site_host(url.as_str()) {
                                    if compact_button(
                                        ui,
                                        format!("{}  Все с этого сайта", icon::MAGNIFYING_GLASS),
                                    )
                                    .on_hover_text(format!("Найти в библиотеке · {site}"))
                                    .clicked()
                                    {
                                        search = Some(global_search::with_source_filter(
                                            "", "site", &site,
                                        ));
                                    }
                                }
                            }
                            if compact_button(
                                ui,
                                format!("{}  Открыть в браузере", icon::ARROW_UP_RIGHT),
                            )
                            .clicked()
                            {
                                ctx.open_url(OpenUrl::new_tab(url.to_string()));
                            }
                        });
                    }
                    for (pos, path) in &d.data.files {
                        let name = d.names.get(*pos).map_or("Вложение", String::as_str);
                        field(ui, &format!("Исходный путь · {name}"), path);
                    }
                });
            ui.separator();
            if let Some(err) = &d.error {
                ui.colored_label(c.red, err);
            }
            if d.confirm {
                let prompt = if d.file.is_some() {
                    "Удалить исходный путь? Файл останется в Stash."
                } else {
                    "Удалить все сведения об источниках этой записи? Текст и вложения сохранятся."
                };
                ui.label(prompt);
                ui.horizontal(|ui| {
                    forget = destructive(ui, "Удалить сведения").clicked();
                    if button(ui, "Отмена").clicked() {
                        d.confirm = false;
                    }
                });
            } else if compact_danger(ui, "Забыть источник…").clicked() {
                d.confirm = true;
            }
        });
    if close || response.should_close() {
        return;
    }
    if let Some(query) = search.filter(|q| !q.is_empty()) {
        app.search_origin(query);
        return;
    }
    if forget {
        let result = {
            let db = app.db.lock().unwrap();
            match d.file {
                Some(pos) => db.forget_file_source(d.id, pos),
                None => db.forget_sources(d.id),
            }
        };
        match result {
            Ok(()) => {
                app.sources_forgotten();
                app.say("Сведения об источнике удалены");
                return;
            }
            Err(err) => d.error = Some(format!("Не удалось удалить источник. {err:#}")),
        }
    }
    app.sources.dialog = Some(d);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_valid_sanitized_page_can_be_opened_from_restored_data() {
        for value in [
            "file:///C:/test",
            "javascript:void(0)",
            "https://example.test?token=1",
            "https://example.test/#secret",
            "http://name:password@example.test/",
            "//example.test",
        ] {
            assert!(page_url(value).is_none());
        }
        assert_eq!(
            page_url("https://example.test/guide").unwrap().as_str(),
            "https://example.test/guide"
        );
    }
}
