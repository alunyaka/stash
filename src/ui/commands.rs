//! Keyboard-first actions. Only build the menu on demand. A reader selection
//! may live in the open palette. Commands never persist it or read the clipboard.
use super::*;
use stash::store::{links::Target, Filter, ShelfAction};

#[derive(Clone)]
enum Action {
    Transform(Option<transforms::Op>),
    Focus,
    Top,
    Density,
    Tab(i64),
    Recent,
    New,
    #[cfg(windows)]
    ImportArticle,
    Task,
    Settings,
    Search(String),
    Theme(&'static Preset),
    Tag(String),
    Assign(String),
    Open(Target),
    Insert(Target),
    Link(String),
    Edit,
    Undo,
    Archive,
    History,
    Section(Filter),
    Files,
    Gallery,
    Tasks,
    Star,
    Pin,
}
struct Choice {
    text: String,
    key: String,
    hint: &'static str,
    glyph: &'static str,
    action: Action,
}
#[derive(Default)]
pub(crate) struct Menu {
    query: String,
    options: Vec<Choice>,
    hits: Vec<usize>,
    selected: usize,
    fresh: bool,
    focus: Option<Id>,
    recent: Option<bool>,
    read_only: Option<String>,
}

impl Menu {
    fn filter(&mut self) {
        self.selected = 0;
        let needle = self.query.trim().to_lowercase();
        let words = needle.split_whitespace().collect::<Vec<_>>();
        let mut starts = Vec::new();
        let mut rest = Vec::new();
        self.hits.clear();
        for (i, c) in self.options.iter().enumerate() {
            if needle.is_empty() || c.key == needle {
                self.hits.push(i);
            } else if c.key.starts_with(&needle) {
                starts.push(i);
            } else if words.iter().all(|word| c.key.contains(word)) {
                rest.push(i);
            }
        }
        self.hits.extend(starts);
        self.hits.extend(rest);
    }
    fn add(
        &mut self,
        glyph: &'static str,
        text: impl Into<String>,
        hint: &'static str,
        action: Action,
    ) {
        let text = text.into();
        let key = text.to_lowercase();
        self.options.push(Choice {
            text,
            key,
            hint,
            glyph,
            action,
        });
    }
}
impl App {
    pub(crate) fn recent(&mut self, ctx: &Context) {
        let result = self.db.lock().unwrap().recent_items();
        let (items, enabled) = match result {
            Ok(v) => v,
            Err(e) => {
                self.error(e);
                return;
            }
        };
        let mut menu = Menu {
            fresh: true,
            focus: ctx.memory(|m| m.focused()),
            recent: Some(enabled),
            ..Default::default()
        };
        for t in items {
            if let Some(item) = self.links.get(t) {
                let (glyph, kind) = links::kind(t);
                menu.add(glyph, &item.label, kind, Action::Open(t));
            }
        }
        menu.filter();
        self.commands = Some(menu);
        ctx.request_repaint();
    }
    pub(crate) fn commands(&mut self, ctx: &Context) {
        if self.moving() || self.confirm.is_some() || self.tasks.editing() || self.edit_tags {
            return;
        }
        suggest::dismiss_suggestions(ctx);
        let mut menu = Menu {
            fresh: true,
            focus: ctx.memory(|m| m.focused()),
            ..Default::default()
        };
        if self.page != Page::Compose {
            menu.add(
                icon::PLUS,
                if self.has_draft() {
                    "Продолжить черновик"
                } else {
                    "Новая заметка"
                },
                "Ctrl+N",
                Action::New,
            );
            menu.add(icon::CHECK_SQUARE, "Новая задача", "", Action::Task);
            menu.add(
                icon::MAGNIFYING_GLASS,
                "Поиск по библиотеке",
                "Ctrl+Shift+F",
                Action::Search(String::new()),
            );
            menu.add(
                icon::CLOCK_COUNTER_CLOCKWISE,
                "Недавние",
                "Ctrl+H",
                Action::Recent,
            );
            #[cfg(windows)]
            menu.add(
                icon::GLOBE,
                "Импортировать веб-статью",
                ".stashpage",
                Action::ImportArticle,
            );
            if self.can_undo() {
                menu.add(
                    icon::ARROW_BEND_UP_LEFT,
                    "Отменить действие",
                    "Ctrl+Z",
                    Action::Undo,
                );
            }
            if matches!(self.page, Page::Detail | Page::List)
                && !self.filter.hidden()
                && self.rows.get(self.selected).is_some()
            {
                if self.selection.is_none() {
                    menu.add(icon::PENCIL, "Редактировать", "Ctrl+E", Action::Edit);
                    menu.add(
                        icon::CLOCK_COUNTER_CLOCKWISE,
                        "История изменений",
                        "",
                        Action::History,
                    );
                    let item = &self.rows[self.selected];
                    menu.add(
                        icon::TABS,
                        "Открыть во вкладке",
                        "Ctrl+T",
                        Action::Tab(item.id),
                    );
                    menu.add(
                        icon::STAR,
                        if item.starred {
                            "Убрать из важных"
                        } else {
                            "Добавить в важные"
                        },
                        "",
                        Action::Star,
                    );
                    if stash::store::can_pin(&self.query, self.filter) {
                        menu.add(
                            icon::PUSH_PIN,
                            if item.pinned {
                                "Открепить запись"
                            } else {
                                "Закрепить запись"
                            },
                            "",
                            Action::Pin,
                        );
                    }
                }
                menu.add(icon::ARCHIVE, "Переместить в архив", "", Action::Archive);
                for (tag, _) in &self.catalog.tags {
                    menu.add(
                        icon::TAG,
                        format!("Назначить #{tag}"),
                        "Выбранным",
                        Action::Assign(tag.clone()),
                    );
                }
            }
            menu.add(
                icon::SLIDERS_HORIZONTAL,
                "Настройки",
                "Ctrl+0",
                Action::Settings,
            );
            for (name, filter) in [
                ("Заметки", Filter::Notes),
                ("Сниппеты", Filter::Snippets),
                ("Важные", Filter::Starred),
                ("Без тегов", Filter::Untagged),
                ("Архив", Filter::Archive),
                ("Корзина", Filter::Trash),
            ] {
                menu.add(icon::NOTE, name, "Раздел", Action::Section(filter));
            }
            menu.add(icon::FILE, "Файлы", "Раздел", Action::Files);
            menu.add(icon::IMAGE, "Галерея", "Раздел", Action::Gallery);
            menu.add(icon::CHECK_SQUARE, "Задачи", "Раздел", Action::Tasks);
            if let Ok(saved) = self.db.lock().unwrap().saved_searches() {
                for collection in saved.collections {
                    menu.add(
                        icon::MAGNIFYING_GLASS,
                        collection.name,
                        "Подборка",
                        Action::Search(collection.query),
                    );
                }
            }
            for (tag, _) in &self.catalog.tags {
                menu.add(
                    icon::TAG,
                    format!("#{tag}"),
                    "Тег",
                    Action::Tag(tag.clone()),
                );
            }
            for item in self.links.items() {
                let (glyph, kind) = links::kind(item.target);
                menu.add(glyph, &item.label, kind, Action::Open(item.target));
            }
        } else {
            for item in self
                .links
                .items()
                .iter()
                .filter(|i| matches!(i.target, Target::Snippet(_)))
            {
                menu.add(
                    icon::CODE_BLOCK,
                    format!("Вставить сниппет · {}", item.label),
                    "Код",
                    Action::Insert(item.target),
                );
            }
            for item in self.links.items() {
                menu.add(
                    icon::LINK,
                    format!("Вставить ссылку · {}", item.label),
                    links::kind(item.target).1,
                    Action::Link(item.label.clone()),
                );
            }
        }
        if matches!(self.page, Page::List | Page::Detail | Page::Files) {
            menu.read_only = fragments::read_selection(ctx);
        }
        if transforms::available(self) || menu.read_only.is_some() {
            menu.add(
                icon::MAGIC_WAND,
                "Преобразовать текст…",
                "Текст",
                Action::Transform(None),
            );
            for &op in transforms::Op::ALL {
                menu.add(
                    icon::MAGIC_WAND,
                    op.title(),
                    "Текст",
                    Action::Transform(Some(op)),
                );
            }
        }
        menu.add(
            icon::SIDEBAR,
            if self.focus_mode {
                "Выйти из режима фокуса"
            } else {
                "Режим фокуса"
            },
            "F11",
            Action::Focus,
        );
        menu.add(
            icon::PUSH_PIN,
            if self.on_top {
                "Отключить поверх всех окон"
            } else {
                "Поверх всех окон"
            },
            "",
            Action::Top,
        );
        menu.add(
            icon::LIST,
            if self.compact_list {
                "Обычный список записей"
            } else {
                "Компактный список записей"
            },
            "",
            Action::Density,
        );
        for &preset in theme::THEMES.iter().chain(theme::COLLECTION) {
            menu.add(
                icon::PALETTE,
                format!("Тема · {}", preset.name),
                if self.theme.id == preset.id {
                    "Активна"
                } else {
                    ""
                },
                Action::Theme(preset),
            );
        }
        menu.filter();
        self.commands = Some(menu);
        ctx.request_repaint();
    }

    fn perform(&mut self, ctx: &Context, action: Action, read_only: Option<String>) {
        match action {
            Action::Transform(op) => transforms::open(self, ctx, op, read_only),
            Action::New => {
                self.select_filter(Filter::Notes);
                self.navigate(Page::Compose);
            }
            Action::Task => {
                self.end_selection();
                self.navigate(Page::Tasks);
                self.tasks.new_task(ctx);
            }
            #[cfg(windows)]
            Action::ImportArticle => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Импортировать статью в Stash")
                    .add_filter("Статья Stash Clipper", &["stashpage"])
                    .pick_file()
                {
                    self.begin_article(ctx, path);
                }
            }
            Action::Settings => self.open_settings(),
            Action::History => self.show_versions(),
            Action::Search(query) => self.open_search(query),
            Action::Section(filter) => self.select_filter(filter),
            Action::Files => self.open_files(),
            Action::Gallery => self.open_gallery(),
            Action::Tasks => {
                self.end_selection();
                self.tasks.reset_filters();
                self.navigate(Page::Tasks);
            }
            Action::Tag(tag) => self.tag_clicked(ctx, format!("#{tag}")),
            Action::Assign(tag) => {
                let ids = self
                    .selection
                    .as_ref()
                    .map(|ids| ids.iter().copied().collect::<Vec<_>>())
                    .unwrap_or_else(|| {
                        self.rows
                            .get(self.selected)
                            .map(|r| vec![r.id])
                            .unwrap_or_default()
                    });
                self.add_tag_to_entries(&ids, &tag);
            }
            Action::Open(t) => self.open_target(t),
            Action::Edit => self.edit_selected(),
            Action::Archive => self.shelf_action(ShelfAction::Archive),
            Action::Star => self.star(self.selected),
            Action::Pin => self.toggle_note_pin(self.selected),
            Action::Tab(id) => self.open_tab(id),
            Action::Recent => self.recent(ctx),
            Action::Focus => self.toggle_focus(),
            Action::Top => self.toggle_top(ctx),
            Action::Density => {
                self.set_density(!self.compact_list);
            }
            Action::Undo => self.undo_action(),
            Action::Theme(preset) => {
                self.settings.preview = Some(preset);
                if !self.save_theme() {
                    if let Some(err) = self.settings.error.take() {
                        self.error(err);
                    }
                }
                self.settings.preview = None;
            }
            Action::Insert(_) | Action::Link(_) => {
                if self.page != Page::Compose {
                    return;
                }
                let text = match action {
                    Action::Insert(target) => {
                        let result = self
                            .db
                            .lock()
                            .unwrap()
                            .code_source(target)
                            .and_then(|s| s.read());
                        match result {
                            Ok(text) => templates::insert(self, ctx, target, text),
                            Err(e) => self.error(e),
                        }
                        return;
                    }
                    Action::Link(label) => format!("[[{label}]]"),
                    _ => unreachable!(),
                };
                let id = Id::new(if self.editing() { "edit-body" } else { "draft" });
                suggest::insert_at(ctx, id, &mut self.active_draft().body, &text);
                self.draft_changed();
            }
        }
        ctx.request_repaint();
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    let Some(mut menu) = app.commands.take() else {
        return;
    };
    if app.moving() || app.settings.open || app.confirm.is_some() {
        return;
    }
    let c = palette(ctx);
    let mut go = false;
    let mut cancel = false;
    let modal = Modal::new(Id::new("commands"))
        .frame(border(c).corner_radius(17).inner_margin(14))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 70.).clamp(275., 570.));
            let (up, down, enter) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                )
            });
            go = enter;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icon::MAGNIFYING_GLASS)
                        .size(21.)
                        .color(c.accent),
                );
                let w = ui.available_width() - 36.;
                let edit = ui.add(
                    TextEdit::singleline(&mut menu.query)
                        .desired_width(w)
                        .frame(false)
                        .font(FontId::proportional(18.))
                        .hint_text(if menu.recent.is_some() {
                            "Недавние · поиск по названию"
                        } else {
                            "Команда, тег или название…"
                        }),
                );
                if menu.fresh {
                    edit.request_focus();
                    menu.fresh = false;
                }
                if edit.changed() {
                    menu.filter();
                }
                cancel = small_tool(ui, icon::X, "Закрыть", c.muted).clicked();
            });
            ui.separator();
            if let Some(mut enabled) = menu.recent {
                ui.horizontal_wrapped(|ui| {
                    let changed = ui
                        .checkbox(&mut enabled, "Запоминать открытые записи")
                        .changed();
                    if changed || compact_button(ui, "Очистить список").clicked() {
                        let result = app.db.lock().unwrap().clear_visits(enabled);
                        match result {
                            Ok(()) => {
                                menu.recent = Some(enabled);
                                menu.options.clear();
                                menu.filter();
                            }
                            Err(err) => app.error(err),
                        }
                    }
                });
            }
            let n = menu.hits.len();
            if n > 0 {
                if up {
                    menu.selected = (menu.selected + n - 1) % n;
                }
                if down {
                    menu.selected = (menu.selected + 1) % n;
                }
                let visible =
                    (((ctx.screen_rect().height() - 190.) / 36.).floor() as usize).clamp(2, 9);
                let height = visible.min(menu.options.len()) as f32 * 36.;
                let start = menu
                    .selected
                    .saturating_sub(visible / 2)
                    .min(n.saturating_sub(visible));
                let mut list = ScrollArea::vertical()
                    .id_salt("commands")
                    .max_height(height)
                    .auto_shrink([false, false]);
                if up
                    || down
                    || menu.selected == 0
                        && ui.input(|i| {
                            i.events
                                .iter()
                                .any(|e| matches!(e, Event::Text(_) | Event::Key { .. }))
                        })
                {
                    list = list.vertical_scroll_offset(start as f32 * 36.);
                }
                ui.spacing_mut().item_spacing.y = 0.;
                list.show_rows(ui, 36., n, |ui, range| {
                    for i in range {
                        let item = &menu.options[menu.hits[i]];
                        let (r, response) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::click());
                        let p = ui.painter();
                        let selected = menu.selected == i;
                        if selected || response.hovered() {
                            p.rect_filled(r.shrink(1.), 7, if selected { c.tint } else { c.hover });
                        }
                        p.text(
                            r.left_center() + vec2(18., 0.),
                            Align2::CENTER_CENTER,
                            item.glyph,
                            FontId::proportional(18.),
                            c.accent,
                        );
                        let info = p.text(
                            r.right_center() - vec2(12., 0.),
                            Align2::RIGHT_CENTER,
                            item.hint,
                            FontId::proportional(12.),
                            c.muted,
                        );
                        let mut area = r;
                        area.min.x += 38.;
                        area.max.x = info.left() - 10.;
                        list::line(
                            p,
                            area,
                            &item.text,
                            FontId::proportional(15.),
                            if selected { c.accent } else { c.ink },
                        );
                        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            menu.selected = i;
                            go = true;
                        }
                    }
                });
            } else {
                ui.label(small("Совпадений нет"));
            }
            ui.spacing_mut().item_spacing.y = 6.;
            ui.add_space(5.);
            ui.separator();
            ui.label(small(format!(
                "↑ ↓  Выбор      Enter  Выполнить      Esc  Закрыть      ·  {n}"
            )));
        });
    if cancel || modal.should_close() {
        if let Some(id) = menu.focus {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    } else if let Some(i) = menu.hits.get(menu.selected).filter(|_| go) {
        app.perform(ctx, menu.options[*i].action.clone(), menu.read_only);
    } else {
        app.commands = Some(menu);
    }
}
