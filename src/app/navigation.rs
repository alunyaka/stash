use super::*;
use stash::store::links::Target;

#[derive(Clone)]
pub(crate) enum Origin {
    Tag(String, bool),
    Search(String),
    Item(Target, String),
}

impl App {
    pub(crate) fn tag_clicked(&mut self, ctx: &Context, query: String) {
        if self.editing() || self.edit_tags || self.moving() {
            return;
        }
        let path = query.trim_start_matches('#');
        if stash::snippets::is_snippet(path)
            || crate::store::tasks::builtin(path)
            || ctx.input(|i| i.modifiers.command || i.modifiers.ctrl)
        {
            self.toggle_tag(query);
        } else if ctx.input(|i| i.modifiers.alt) {
            self.show_tag(query, true);
        } else {
            let clear = matches!(self.page, Page::List | Page::Detail)
                && self.filter == Filter::All
                && self.query.to_lowercase() == query.to_lowercase();
            self.filter = Filter::All;
            self.query = if clear { String::new() } else { query };
            self.include_nested = true;
            self.filter_changed();
            // A label assigned exclusively to attachments has no parent
            // rows in the feed. Go straight to the matching files instead.
            if self.rows.is_empty()
                && self
                    .query
                    .strip_prefix('#')
                    .is_some_and(|path| self.catalog.contains_tag(path))
            {
                self.open_files();
                self.file_browser.set_query(self.query.clone());
            }
        }
    }

    fn show_tag(&mut self, query: String, nested: bool) {
        self.end_selection();
        self.overview.reset();
        self.filter = Filter::Notes;
        self.include_nested = nested;
        expand_ancestors(&mut self.expanded_tags, query.trim_start_matches('#'));
        self.query = query;
        self.navigate(Page::Tag);
        self.focus = false;
    }

    pub(crate) fn open_tag_section(&mut self, filter: Option<Filter>, tasks: bool) {
        let origin = Origin::Tag(self.query.clone(), self.include_nested);
        if let Some(filter) = filter {
            self.filter = filter;
            self.filter_changed();
        } else if tasks {
            self.tasks.reset_filters();
            self.tasks.tag = self.query.trim_start_matches('#').to_owned();
            self.tasks.exact_tag = !self.include_nested;
            self.navigate(Page::Tasks);
        } else {
            // Only the section heading of a tag overview requests a filtered library.
            self.open_files();
            self.file_browser.set_query(self.query.clone());
            self.file_browser.exact_tag = !self.include_nested;
        }
        self.trail.push(origin);
    }

    pub(crate) fn create_linked_note(&mut self, source: Option<Target>, label: &str) {
        if !self.links.can_create(label) {
            return;
        }
        let result = self.db.lock().unwrap().insert(&Draft {
            body: format!("# {label}"),
            ..Default::default()
        });
        match result {
            Ok(id) => {
                self.changed();
                if source.is_some() {
                    self.follow_link(source, Target::Note(id));
                } else {
                    self.open_target(Target::Note(id));
                }
                self.say("Заметка создана · Ctrl+E для редактирования");
            }
            Err(err) => self.error(err),
        }
    }

    pub(crate) fn current_target(&self) -> Option<Target> {
        if matches!(self.page, Page::List | Page::Detail) {
            let row = self.rows.get(self.selected)?;
            let id = row.id;
            if let Some(task) = self.primary_task(row) {
                return Some(Target::Task(id, task.marker));
            }
            let primary = if row.syntax.is_some() {
                Target::Snippet(id)
            } else {
                Target::Note(id)
            };
            if self.links.get(primary).is_some() {
                return Some(primary);
            }
            // The quick picker also shows standalone files and checklists.
            // Attribute the visit only if this row identifies a single object.
            match (row.files.len(), self.tasks.for_entry(id).as_slice()) {
                (1, []) => Some(Target::File(id, 0)),
                (0, [task]) => Some(Target::Task(id, task.marker)),
                _ => None,
            }
        } else if self.page == Page::Tasks {
            self.tasks.current_target()
        } else if self.page == Page::Files {
            self.file_browser.current_file()
        } else {
            self.destination
        }
    }

    pub(crate) fn open_target(&mut self, target: Target) {
        self.follow_link(self.current_target(), target);
    }

    pub(crate) fn follow_link(&mut self, source: Option<Target>, target: Target) {
        if self.editing() || self.edit_tags || self.moving() || self.tasks.editing() {
            return;
        }
        let mut trail = std::mem::take(&mut self.trail);
        if self.page == Page::Tag {
            trail.push(Origin::Tag(self.query.clone(), self.include_nested));
        } else if self.page == Page::Search {
            trail.push(Origin::Search(self.library_search.query.clone()));
        } else if let Some(item) = source
            .filter(|s| *s != target)
            .and_then(|s| self.links.get(s))
        {
            trail.push(Origin::Item(item.target, item.label.clone()));
        }
        if trail.len() > 32 {
            trail.remove(0);
        }
        self.go_to(target);
        self.trail = trail;
    }

    fn go_to(&mut self, target: Target) {
        self.end_selection();
        match target {
            Target::Note(id) | Target::Snippet(id) => {
                self.go_to_entry(id);
            }
            Target::Task(id, marker) => {
                // A standalone task has its own row. A checklist item
                // needs a marker as well as the parent entry's ID.
                if self
                    .tasks
                    .first_for_entry(id)
                    .is_some_and(|task| task.marker == marker)
                    && self.links.get(Target::Note(id)).is_none()
                    && self.select_feed_entry(id)
                    && self
                        .rows
                        .get(self.selected)
                        .and_then(|e| self.primary_task(e))
                        .is_some()
                {
                    self.navigate(Page::Detail);
                } else {
                    self.navigate(Page::Tasks);
                    self.tasks.show_target(id, marker);
                }
            }
            Target::File(id, index) => {
                self.navigate(Page::Files);
                self.file_browser.show_target(id, index);
            }
        }
        self.focus = false;
        self.destination = Some(target);
        self.visit(target);
    }

    fn go_to_entry(&mut self, id: i64) {
        if self.select_feed_entry(id) {
            self.navigate(Page::Detail);
        } else {
            self.say("Запись больше недоступна");
        }
    }

    pub(crate) fn select_feed_entry(&mut self, id: i64) -> bool {
        // A tag, search or a page of older entries can stay in place if it
        // already contains the destination, regardless of the entry type.
        if matches!(self.page, Page::List | Page::Detail | Page::Tasks)
            && !self.filter.hidden()
            && self.rows.iter().any(|row| row.id == id)
        {
            return self.select_by_id(id);
        }
        if self.page != Page::Tasks || self.filter != Filter::All || !self.query.is_empty() {
            self.select_filter(Filter::All);
        }
        self.select_by_id(id)
    }

    pub(crate) fn visit(&mut self, target: Target) {
        if self.links.get(target).is_some() {
            let result = self.db.lock().unwrap().record_visit(target);
            if let Err(e) = result {
                self.error(e);
            }
        }
    }

    pub(crate) fn previous_link(&mut self) {
        self.move_in_history(false);
    }

    pub(crate) fn next_link(&mut self) {
        self.move_in_history(true);
    }

    fn move_in_history(&mut self, forward: bool) {
        if self.editing() || self.edit_tags || self.moving() || self.tasks.editing() {
            return;
        }
        let current = if self.page == Page::Search {
            Some(Origin::Search(self.library_search.query.clone()))
        } else if self.page == Page::Tag {
            Some(Origin::Tag(self.query.clone(), self.include_nested))
        } else {
            self.current_target()
                .and_then(|t| self.links.get(t))
                .map(|item| Origin::Item(item.target, item.label.clone()))
        };
        let mut trail = std::mem::take(&mut self.trail);
        let mut future = std::mem::take(&mut self.future);
        let (from, to) = if forward {
            (&mut future, &mut trail)
        } else {
            (&mut trail, &mut future)
        };
        while let Some(previous) = from.pop() {
            match previous {
                Origin::Tag(query, nested) => self.show_tag(query, nested),
                Origin::Search(query) => self.open_search(query),
                Origin::Item(target, label) => {
                    let Some(item) = self.links.get(target) else {
                        continue;
                    };
                    if item.label != label {
                        continue;
                    }
                    self.go_to(target);
                }
            }
            if let Some(origin) = current {
                to.push(origin);
            }
            break;
        }
        self.trail = trail;
        self.future = future;
    }
}
