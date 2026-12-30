use super::*;

#[derive(Default)]
pub(crate) struct Review {
    pub enabled: bool,
    pub last: Vec<String>,
    pub dialog: Option<Dialog>,
}

impl Review {
    pub(super) fn remember(&mut self, tags: &[String]) {
        let ordinary: Vec<_> = tags
            .iter()
            .filter(|s| !stash::tags::builtin(s))
            .cloned()
            .collect();
        if !ordinary.is_empty() {
            self.last = ordinary;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Tag,
    Repeat,
    Task,
    Snippet,
    Merge,
    Archive,
    Trash,
}

pub(crate) struct Dialog {
    pub action: Action,
    pub ids: Vec<i64>,
    pub title: String,
    pub tags: String,
    pub syntax: &'static str,
    pub original: String,
    pub focus: bool,
}

impl App {
    pub(crate) fn review_available(&self) -> bool {
        self.filter == Filter::Untagged
            && matches!(self.page, Page::List | Page::Detail)
            && !self.edit_tags
            && !self.editing()
            && !self.moving()
    }

    pub(crate) fn reviewing(&self) -> bool {
        self.review.enabled && self.review_available()
    }

    pub(crate) fn toggle_review(&mut self, ctx: &Context) {
        self.review.enabled = !self.review.enabled;
        self.focus = false;
        ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("query")));
    }

    pub(super) fn review_keys(&mut self, ctx: &Context) -> bool {
        if !self.review_available() || ctx.memory(|m| m.any_popup_open()) {
            return false;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::R)) {
            self.toggle_review(ctx);
            return true;
        }
        if !self.reviewing() || ctx.wants_keyboard_input() || self.focus_mode {
            return false;
        }
        // Holding A or R must not operate on a succession of unseen notes.
        if ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        pressed: true,
                        repeat: true,
                        ..
                    }
                )
            })
        }) {
            return false;
        }
        use Action::*;
        for (key, action) in [
            (Key::T, Tag),
            (Key::R, Repeat),
            (Key::S, Snippet),
            (Key::D, Task),
            (Key::M, Merge),
            (Key::A, Archive),
            (Key::Delete, Trash),
        ] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                // A printable shortcut must not type its own letter in the new field.
                ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
                self.review_action(ctx, action);
                return true;
            }
        }
        false
    }

    pub(crate) fn review_action(&mut self, ctx: &Context, action: Action) {
        use Action::*;
        if !self.reviewing() || self.modal_open() {
            return;
        }
        let ids = self.target_ids();
        if ids.is_empty() {
            self.say("Выберите запись");
            return;
        }
        let mut d = Dialog {
            action,
            ids,
            title: String::new(),
            tags: String::new(),
            syntax: "auto",
            original: String::new(),
            focus: true,
        };
        match action {
            Archive => return self.shelf_action(ShelfAction::Archive),
            Trash => return self.shelf_action(ShelfAction::Trash),
            Repeat => {
                if self.review.last.is_empty() {
                    self.say("Сначала назначьте теги");
                    return;
                }
                return self.review_apply(ctx, d);
            }
            Merge => {
                if d.ids.len() < 2 {
                    self.say("Выберите хотя бы две записи");
                    return;
                }
                d.title = "Объединённая заметка".into();
            }
            Task => {
                if d.ids.len() != 1 {
                    self.say("Выберите одну запись");
                    return;
                }
                if !self.select_by_id(d.ids[0]) {
                    return;
                }
                let item = &self.rows[self.selected];
                if !crate::store::tasks::is_note(&item.body) && !item.body.trim().is_empty() {
                    self.say("Запись уже в задачах");
                    return;
                }
                let line = item.body.trim_start().lines().next().unwrap_or_default();
                if crate::store::tasks::lines(line).next().is_some() {
                    self.say("Первая строка уже содержит задачу");
                    return;
                }
                d.title = line.trim_start_matches("# ").trim().to_owned();
                d.original = item.body.clone();
            }
            Tag | Snippet => {}
        }
        self.review.dialog = Some(d);
    }

    pub(crate) fn review_apply(&mut self, ctx: &Context, d: Dialog) {
        use Action::*;
        let tags = match d.action {
            Repeat => self.review.last.clone(),
            Snippet => vec![stash::snippets::path(d.syntax)],
            _ => parse_tags(&d.tags),
        };
        if d.action == Merge {
            let plan = self.db.lock().unwrap().plan_merge(&d.ids, &d.title, tags);
            match plan.and_then(|plan| {
                imports::ImportJob::launch(ctx, SaveTo::New, plan).map_err(|(_, e)| e)
            }) {
                Ok(job) => self.import = Some((imports::Source::Merge(d.ids), job)),
                Err(err) => self.error(err),
            }
            return;
        }
        let id = d.ids[0];
        let result = self.db.lock().unwrap().reversible(|db| {
            if d.action == Task {
                let mut task = ui::task_input::prepare(
                    &format!("- [ ] {}", d.title.trim()),
                    None,
                    false,
                    chrono::Local::now().naive_local(),
                );
                if let Some(i) = d.original.trim_start().find(['\n', '\r']) {
                    task.push_str(&d.original.trim_start()[i..]);
                }
                db.convert_untagged_task(id, &d.original, &task, &tags)
            } else {
                db.tag_untagged(&d.ids, &tags)
            }
        });
        match result {
            Ok(((), point)) => {
                self.end_selection();
                self.review.remember(&tags);
                self.changed();
                self.undo = point.map(|p| Undo::Triage(p, id));
                // Type tags do not remove an item from the untagged queue.
                if matches!(d.action, Task | Snippet)
                    && self.rows.get(self.selected).is_some_and(|e| e.id == id)
                {
                    if self.selected + 1 == self.rows.len() && self.more {
                        self.load_more();
                    }
                    if self.rows.len() > 1 {
                        self.choose_row((self.selected + 1) % self.rows.len());
                    }
                }
                self.scroll = true;
                self.previews.clear();
                self.say(match d.action {
                    Task => "Задача создана",
                    Snippet => "Сохранено в сниппетах",
                    _ => "Теги назначены",
                });
            }
            Err(err) => self.error(err),
        }
    }
}
