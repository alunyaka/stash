//! Copy a selection without changing the open note, editor draft or clipboard.
mod reader;
use super::*;
use crate::store::{
    links::{Anchor, Links, Target},
    tasks, Draft, Store,
};
use anyhow::{ensure, Result};
pub(crate) use reader::has_selection;
pub(crate) use reader::read_selection;
pub(super) use reader::{clicked_offset, folded, label};
use std::sync::Arc;

struct Selection {
    text: String,
    line: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Note,
    Task,
    Snippet,
    Append,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Note => "Новая заметка",
            Self::Task => "Новая задача",
            Self::Snippet => "Новый сниппет",
            Self::Append => "Дописать в заметку",
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Source {
    target: Option<Target>,
    entry: Option<i64>,
}

impl Source {
    fn link(self, catalog: &Links, line: Option<usize>) -> Option<String> {
        let target = self.target?;
        let label = &catalog.get(target)?.label;
        if let Some(line) = line {
            let name = format!("{label}:{line}");
            let (item, anchor) = catalog.destination(&name)?;
            if item.target != target || anchor != Anchor::Line(line) {
                return None;
            }
            return Some(format!("[[{name}]]"));
        }
        Some(format!("[[{label}]]"))
    }
}

fn source_id() -> Id {
    Id::new("fragment-source")
}

pub(super) fn begin(app: &App, ctx: &Context) {
    let source = if app.modal_open() || app.moving() {
        None
    } else {
        match app.page {
            Page::Compose => Some(app.edit.as_ref().map_or_else(Source::default, |edit| {
                let row = &edit.original;
                let target = if row.syntax.is_some() {
                    Target::Snippet(row.id)
                } else if let Some(task) = app.primary_task(row) {
                    Target::Task(row.id, task.marker)
                } else {
                    Target::Note(row.id)
                };
                Source {
                    target: Some(target),
                    entry: Some(row.id),
                }
            })),
            Page::List | Page::Detail | Page::Tasks => {
                app.rows.get(app.selected).map(|row| Source {
                    target: app.current_target(),
                    entry: Some(row.id),
                })
            }
            Page::Files => app.file_browser.current_file().map(|t| Source {
                target: Some(t),
                entry: match t {
                    Target::File(id, _) => Some(id),
                    _ => None,
                },
            }),
            _ => None,
        }
    };
    ctx.data_mut(|d| d.insert_temp(source_id(), source));
    let owner = source
        .filter(|_| app.page != Page::Compose)
        .map(|s| Id::new((s.target, s.entry, app.raw_view, Arc::as_ptr(&app.links))));
    reader::begin(ctx, owner);
}

pub(crate) fn editor(ui: &mut Ui, text: &str) {
    menu(ui, text, None);
}

fn menu(ui: &mut Ui, text: &str, line: Option<usize>) {
    if ui.ctx().viewport_id() != ViewportId::ROOT || text.trim().is_empty() {
        return;
    }
    let Some(source) = ui
        .ctx()
        .data(|d| d.get_temp::<Option<Source>>(source_id()).flatten())
    else {
        return;
    };
    ui.separator();
    let catalog = links::catalog(ui.ctx());
    for (kind, icon) in [
        (Kind::Note, icon::NOTE),
        (Kind::Task, icon::CHECK_SQUARE),
        (Kind::Snippet, icon::CODE_BLOCK),
        (Kind::Append, icon::PLUS),
    ] {
        if ui.button(format!("{icon}   {}…", kind.title())).clicked() {
            let mut dialog = Dialog::new(kind, text, source, source.link(&catalog, line));
            dialog.line = line;
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::new("new-fragment"), Some(dialog)));
            ui.close_menu();
        }
    }
    if let Some(link) = source.link(&catalog, None) {
        ui.separator();
        if ui
            .button(format!("{}   Скопировать ссылку на источник", icon::LINK))
            .on_hover_text(&link)
            .clicked()
        {
            ui.ctx().copy_text(link);
            ui.close_menu();
        }
        if let Some(n) = line {
            if let Some(link) = source.link(&catalog, Some(n)) {
                if ui
                    .button(format!("{}   Скопировать ссылку на строку {n}", icon::LINK))
                    .on_hover_text(&link)
                    .clicked()
                {
                    ui.ctx().copy_text(link);
                    ui.close_menu();
                }
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Dialog {
    kind: Kind,
    source: Source,
    line: Option<usize>,
    link: Option<String>,
    attach_link: bool,
    text: String,
    field: String,
    language: &'static str,
    rows: Vec<(i64, String, i64)>,
    cursor: usize,
    limit: usize,
    first: bool,
    error: Option<String>,
}

impl Dialog {
    fn new(kind: Kind, text: &str, source: Source, link: Option<String>) -> Self {
        let field = if kind == Kind::Task {
            let title = text.trim();
            let title = tasks::lines(title)
                .next()
                .filter(|(range, _)| matches!(title[..range.start].trim(), "-" | "*" | "+"))
                .map_or(title, |(range, _)| title[range.start + 3..].trim_start());
            title.lines().map(str::trim).collect::<Vec<_>>().join(" ")
        } else {
            String::new()
        };
        Self {
            kind,
            source,
            line: None,
            link,
            attach_link: false,
            text: text.into(),
            field,
            language: "auto",
            rows: Vec::new(),
            cursor: 0,
            limit: 40,
            first: true,
            error: None,
        }
    }

    fn draft(&self) -> Result<Draft> {
        let mut draft = Draft::default();
        let link = self.link.as_ref().filter(|_| self.attach_link);
        match self.kind {
            Kind::Snippet => {
                draft.body = self.text.clone();
                draft.snippet_title = self.field.trim().to_owned();
                draft.tags.push(stash::snippets::path(self.language));
                return Ok(draft);
            }
            Kind::Task => {
                let title = self.field.trim();
                ensure!(
                    !title.is_empty() && !title.contains(['\n', '\r']),
                    "Введите название задачи в одну строку"
                );
                let body = format!("- [ ] {title}");
                draft.body =
                    task_input::prepare(&body, None, false, chrono::Local::now().naive_local());
                let parsed = tasks::parse(0, &draft.body, &[]);
                ensure!(
                    parsed.len() == 1 && !parsed[0].title.is_empty(),
                    "Введите название задачи"
                );
                if let Some(link) = link {
                    let at = parsed[0]
                        .metadata_range()
                        .map_or(draft.body.len(), |r| r.start);
                    draft.body.insert_str(at, &format!(" {link}"));
                }
            }
            Kind::Note | Kind::Append => {
                draft.body = self.text.clone();
                if let Some(link) = link {
                    draft.body.push_str(&format!("\n\nИсточник — {link}"));
                }
                if self.kind == Kind::Note && !tasks::is_note(&draft.body) {
                    draft.body.insert_str(0, "# Список задач\n\n");
                }
            }
        }
        ensure!(
            stash::snippets::language(&draft.body, &[]).is_none(),
            "Для заметки или задачи выделите текст без тега #snippets."
        );
        Ok(draft)
    }

    fn save(&self, db: &mut Store) -> Result<&'static str> {
        let draft = self.draft()?;
        if self.kind == Kind::Append {
            let Some(&(id, _, _)) = self.rows.get(self.cursor) else {
                anyhow::bail!("Выберите заметку");
            };
            ensure!(self.source.entry != Some(id), "Выберите другую заметку");
            db.append_quick(id, &draft)?;
            return Ok("Фрагмент добавлен в заметку");
        }
        if self.kind == Kind::Snippet && self.attach_link {
            let target = self
                .source
                .target
                .ok_or_else(|| anyhow::anyhow!("Источник больше недоступен"))?;
            db.insert_linked_snippet(&draft, target, self.line)?;
        } else {
            db.insert(&draft)?;
        }
        match self.kind {
            Kind::Snippet => Ok("Сниппет создан"),
            Kind::Task => Ok("Задача создана"),
            _ => Ok("Заметка создана"),
        }
    }

    fn search(&mut self, db: &Store) {
        self.rows.clear();
        self.error = None;
        match db.quick_targets(&self.field, None, self.limit + 2) {
            Ok(rows) => {
                self.rows = rows
                    .into_iter()
                    .filter(|row| Some(row.0) != self.source.entry)
                    .collect()
            }
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    fn picker(&mut self, ui: &mut Ui, app: &App, reset: bool) {
        let key = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let (up, down) = (key(Key::ArrowUp), key(Key::ArrowDown));
        if reset {
            self.cursor = 0;
            self.limit = 40;
            self.search(&app.db.lock().unwrap());
        }
        if up {
            self.cursor = self.cursor.saturating_sub(1);
        }
        if down {
            self.cursor = (self.cursor + 1).min(self.rows.len().saturating_sub(1));
        }
        if self.rows.is_empty() && self.error.is_none() {
            ui.label(small("Других заметок не найдено"));
        }
        ScrollArea::vertical().max_height(190.).show(ui, |ui| {
            for (i, (_, title, date)) in self.rows.iter().take(self.limit).enumerate() {
                let response = ui.add_sized(
                    [ui.available_width(), 26.],
                    Button::new(format!("{}   ·   {title}", list::date(*date)))
                        .selected(self.cursor == i)
                        .truncate(),
                );
                if response.clicked() {
                    self.cursor = i;
                }
                if self.cursor == i && (up || down || reset) {
                    response.scroll_to_me(None);
                }
            }
            if self.rows.len() > self.limit
                && (self.cursor >= self.limit || ui.button("Показать ещё").clicked())
            {
                self.limit += 40;
                self.search(&app.db.lock().unwrap());
            }
        });
    }

    fn draw(&mut self, ui: &mut Ui, app: &App) -> (bool, bool) {
        let c = palette(ui.ctx());
        ui.set_width(440.);
        ui.heading(self.kind.title());
        let enter = !ui.memory(|m| m.any_popup_open())
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::CTRL, Key::Enter)
            });
        if let Some(line) = self.line {
            ui.label(small(format!("Начало фрагмента — строка {line}")).color(c.muted));
        }
        if self.kind != Kind::Task {
            let preview = self
                .text
                .chars()
                .take(240)
                .collect::<String>()
                .replace(['\n', '\r'], " ");
            ui.add(Label::new(small(preview).color(c.muted)).truncate());
        }
        if self.kind != Kind::Note {
            let hint = match self.kind {
                Kind::Task => "Название задачи, срок и #теги",
                Kind::Append => "Найти заметку по тексту или #тегу",
                _ => "Название сниппета (необязательно)",
            };
            let id = Id::new("fragment-field");
            if self.first {
                text_edit::TextEditState::default().store(ui.ctx(), id);
            }
            let response = ui.add(
                TextEdit::singleline(&mut self.field)
                    .id(id)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY),
            );
            if self.first {
                response.request_focus();
            }
            match self.kind {
                Kind::Append => self.picker(ui, app, self.first || response.changed()),
                Kind::Snippet => {
                    ComboBox::from_label("Язык")
                        .selected_text(note_syntax::label(self.language))
                        .show_ui(ui, |ui| {
                            for &(key, title) in stash::snippets::SYNTAXES {
                                ui.selectable_value(&mut self.language, key, title);
                            }
                        });
                }
                _ => {}
            }
        }
        self.first = false;
        if let Some(link) = &self.link {
            let title = if self.kind == Kind::Snippet {
                "Связать с источником без изменения кода".into()
            } else {
                format!("Добавить ссылку {link}")
            };
            ui.checkbox(&mut self.attach_link, title);
        }
        if let Some(err) = &self.error {
            ui.colored_label(c.red, err);
        }
        let allowed = self.kind != Kind::Append || !self.rows.is_empty();
        ui.horizontal(|ui| {
            let title = if self.kind == Kind::Append {
                "Дописать"
            } else {
                "Создать"
            };
            let save = ui
                .add_enabled_ui(allowed, |ui| primary(ui, title).clicked())
                .inner;
            (save || (allowed && enter), button(ui, "Отмена").clicked())
        })
        .inner
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    reader::finish(ctx);
    if let Some(dialog) = ctx.data_mut(|d| {
        d.remove_temp::<Option<Dialog>>(Id::new("new-fragment"))
            .flatten()
    }) {
        app.fragment = Some(dialog);
    }
    let Some(mut dialog) = app.fragment.take() else {
        return;
    };
    let modal = Modal::new(Id::new("fragment")).show(ctx, |ui| dialog.draw(ui, app));
    let (save, cancel) = modal.inner;
    if cancel || modal.should_close() {
        return;
    }
    if save {
        let result = dialog.save(&mut app.db.lock().unwrap());
        match result {
            Ok(message) => {
                app.changed();
                app.say(message);
                return;
            }
            Err(err) => dialog.error = Some(err.to_string()),
        }
    }
    app.fragment = Some(dialog);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ShelfAction;

    fn note(text: &str) -> Draft {
        Draft {
            body: text.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn snippet_keeps_code_exact_with_a_separate_title_language_and_manual_link() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let id = db.insert(&note("Образец"))?;
        let source = Source {
            entry: Some(id),
            target: Some(Target::Note(id)),
        };
        let code = "  rule demo {\n    condition: true\n  }\n";
        let mut dialog = Dialog::new(Kind::Snippet, code, source, source.link(&db.links()?, None));
        dialog.field = "Пример".into();
        dialog.language = "yara";
        dialog.attach_link = true;
        dialog.save(&mut db)?;
        let saved = db.search("Пример", false, 10)?.remove(0);
        assert_eq!(saved.syntax.as_deref(), Some("yara"));
        assert_eq!(saved.snippet_title, "Пример");
        assert_eq!(saved.body, code);
        assert!(db
            .links()?
            .manual(Target::Snippet(saved.id), Target::Note(id)));
        Ok(())
    }

    #[test]
    fn selection_creates_one_open_task_and_source_link_does_not_break_metadata() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let id = db.insert(&note("Исходник"))?;
        let source = Source {
            entry: Some(id),
            target: Some(Target::Note(id)),
        };
        let mut dialog = Dialog::new(
            Kind::Task,
            "- [x] завтра в 10:00\n  встреча #отдел",
            source,
            source.link(&db.links()?, None),
        );
        assert_eq!(dialog.field, "завтра в 10:00 встреча #отдел");
        dialog.attach_link = true;
        dialog.save(&mut db)?;
        let tasks = db.tasks()?;
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0];
        assert!(!task.done);
        assert_eq!(task.time, chrono::NaiveTime::from_hms_opt(10, 0, 0));
        assert_eq!(task.tags, ["отдел"]);
        assert_eq!(
            db.links()?.backlinks(Target::Note(id))[0].target,
            Target::Task(task.entry_id, task.marker)
        );
        Ok(())
    }

    #[test]
    fn cannot_append_to_live_source_or_a_destination_that_left_the_library() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path())?;
        let other = db.insert(&note("Другая"))?;
        let id = db.insert(&note("Правка"))?;
        let source = Source {
            entry: Some(id),
            target: Some(Target::Note(id)),
        };
        let mut dialog = Dialog::new(Kind::Append, "данные", source, None);
        dialog.search(&db);
        assert_eq!(dialog.rows.len(), 1);
        assert_eq!(dialog.rows[0].0, other);
        db.change_shelf(&[other], ShelfAction::Trash, 0)?;
        assert!(dialog.save(&mut db).is_err());
        dialog.rows[0].0 = id;
        assert!(dialog.save(&mut db).is_err());
        assert_eq!(db.search("", false, 10)?[0].body, "Правка");
        assert_eq!(dialog.text, "данные");
        Ok(())
    }

    #[test]
    fn ordinary_note_uses_no_implicit_deadline_or_snippet_conversion() -> Result<()> {
        let new_note = |t| Dialog::new(Kind::Note, t, Source::default(), None).draft();
        let body = "завтра в 10:00 написать";
        assert_eq!(new_note(body)?.body, body);
        assert!(tasks::is_note(&new_note("- [ ] задача")?.body));
        assert!(new_note("код #snippets/yara").is_err());
        Ok(())
    }
}
