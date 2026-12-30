//! Keep the editable portion separate from accepted filters. The store and
//! the full-library search both receive the same ordinary Stash query.
use super::*;
use crate::store::{global_search, query_chunks, query_tokens};

pub(super) struct Suggestions {
    query: String,
    tags: Vec<(String, usize)>,
}

#[derive(Clone, Copy)]
pub(super) struct Hit {
    entry: usize,
    file: Option<usize>,
}

impl Finder {
    pub(super) fn empty(&self) -> bool {
        self.filters.is_empty() && self.query.trim().is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.hits.len() + self.tags.len()
    }

    pub(super) fn result(&self, index: usize) -> Option<&Entry> {
        self.results.get(self.hits.get(index)?.entry)
    }

    pub(super) fn file_index(&self, index: usize) -> Option<usize> {
        self.hits.get(index)?.file
    }

    pub(super) fn search_text(&self) -> String {
        self.filters
            .iter()
            .map(|t| format!("#{t} "))
            .collect::<String>()
            + self.query.trim()
    }

    pub(super) fn prefix(&self) -> Option<&str> {
        let last = query_chunks(&self.query).last()?;
        last.strip_prefix('#')
            .filter(|s| !s.ends_with(char::is_whitespace))
    }

    pub(super) fn set_text(&mut self, ctx: &Context, text: String) {
        self.query = text;
        self.dirty = true;
        let id = Id::new("finder-input");
        let mut state = text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(text::CCursorRange::one(text::CCursor::new(
                self.query.chars().count(),
            ))));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }

    pub(super) fn cancel_prefix(&mut self, ctx: &Context) {
        if let Some(prefix) = self.prefix() {
            let end = self.query.len() - prefix.len() - 1;
            self.set_text(ctx, self.query[..end].trim_end().to_owned());
        }
    }

    fn push_filter(&mut self, tag: String) {
        let lower = tag.to_lowercase();
        if !self.filters.iter().any(|t| t.to_lowercase() == lower) {
            self.filters.push(tag);
        }
    }

    pub(super) fn complete(&mut self, ctx: &Context) {
        if let Some((tag, _)) = self.tags.get(self.selected) {
            self.push_filter(tag.clone());
            self.cancel_prefix(ctx);
        }
    }

    // A partial path must stay editable, even when its parent is itself
    // a valid filter. Only commit an unambiguous leaf without a delimiter.
    pub(super) fn take_tags(&mut self, ctx: &Context, catalog: &[(String, usize)]) {
        if !self.query.contains('#') {
            return;
        }
        let mut text = String::new();
        let mut found = Vec::new();
        for chunk in query_chunks(&self.query) {
            let word = chunk.trim_end();
            let Some(tag) = word.strip_prefix('#').filter(|s| !s.is_empty()) else {
                text.push_str(chunk);
                continue;
            };
            let key = tag.to_lowercase();
            let exact = catalog.iter().find(|(name, _)| name.to_lowercase() == key);
            let longer = word == chunk
                && (key == stash::snippets::ROOT
                    || catalog.iter().any(|(name, count)| {
                        (*count > 0 || stash::tags::builtin(name))
                            && name
                                .to_lowercase()
                                .strip_prefix(&key)
                                .is_some_and(|rest| !rest.is_empty())
                    }));
            if longer || (exact.is_none() && !stash::tags::builtin(&key)) {
                text.push_str(chunk);
            } else {
                found.push(exact.map_or(key, |(name, _)| name.clone()));
            }
        }
        if !found.is_empty() {
            for tag in found {
                self.push_filter(tag);
            }
            self.set_text(ctx, text.trim().to_owned());
        }
    }

    pub(super) fn update_results(&mut self, db: &Store, catalog: &[(String, usize)]) {
        self.dirty = false;
        self.error = None;
        self.preview = false;
        self.file_preview = None;
        self.results.clear();
        self.hits.clear();
        self.tags.clear();
        self.selected = 0;
        if self.empty() {
            self.suggestions = None;
            return;
        }
        if let Some(prefix) = self.prefix() {
            // While the last tag is being typed the rest of the query
            // stays fixed. Reuse its counts between successive keystrokes.
            let mut scope = self.search_text();
            scope.truncate(scope.len() - prefix.len() - 1);
            let prefix = prefix.to_lowercase();
            let catalog = if scope.trim().is_empty() {
                catalog
            } else {
                if self.suggestions.as_ref().is_none_or(|s| s.query != scope) {
                    match db.matching_tags(scope.trim()) {
                        Ok(tags) => self.suggestions = Some(Suggestions { query: scope, tags }),
                        Err(e) => {
                            self.error = Some(format!("Ошибка поиска. {e}"));
                            return;
                        }
                    }
                }
                &self.suggestions.as_ref().unwrap().tags
            };
            self.tags = catalog
                .iter()
                .filter(|(tag, count)| {
                    let key = tag.to_lowercase();
                    *count > 0
                        && key.starts_with(&prefix)
                        && !self.filters.iter().any(|f| f.to_lowercase() == key)
                })
                .cloned()
                .collect();
            self.tags.sort_by_key(|(name, _)| {
                if name.to_lowercase() == prefix {
                    0
                } else if crate::store::tasks::builtin(name) {
                    1
                } else if name.eq_ignore_ascii_case(stash::snippets::ROOT) {
                    2
                } else {
                    3
                }
            });
            return;
        }
        self.suggestions = None;
        match db.list_page(self.search_text().trim(), Filter::All, LIMIT, true, None) {
            Ok(notes) => {
                self.results = notes;
                self.index_hits();
                if !self.filters.is_empty() && self.hits.len() < LIMIT {
                    if let Err(e) = self.tagged_files(db) {
                        self.error = Some(format!("Ошибка поиска. {e}"));
                    }
                }
            }
            Err(e) => self.error = Some(format!("Ошибка поиска. {e}")),
        }
    }

    fn tagged_files(&mut self, db: &Store) -> anyhow::Result<()> {
        let mut previous = None;
        let ordinary = self.results.len();
        for (id, position) in db.matching_file_tags(self.search_text().trim(), LIMIT)? {
            if self.results[..ordinary].iter().any(|e| e.id == id) {
                // The parent matched all conditions, so index_hits already
                // chose the relevant siblings and applied type filters.
                continue;
            }
            if previous != Some(id) {
                // Reuse the bounded preview projection, not full editor bodies.
                let Some(note) = db
                    .list_page("", Filter::All, 1, true, Some(id))?
                    .pop()
                    .filter(|e| e.id == id)
                else {
                    continue;
                };
                self.results.push(note);
                previous = Some(id);
            }
            let entry = self.results.len() - 1;
            if self.results[entry].files.get(position).is_some() {
                self.hits.push(Hit {
                    entry,
                    file: Some(position),
                });
                if self.hits.len() == LIMIT {
                    break;
                }
            }
        }
        Ok(())
    }

    // One FTS row can represent a note and several attachments. Keep only
    // indexes into the bounded page, never copies of the body or file list.
    fn index_hits(&mut self) {
        let words: Vec<_> = query_tokens(&self.query)
            .filter(|t| !t.starts_with('#') && !global_search::uses_sources(t))
            .map(str::to_lowercase)
            .collect();
        let typed = self
            .filters
            .iter()
            .any(|tag| crate::store::tasks::builtin(tag) || stash::snippets::is_snippet(tag));
        let mut related = Vec::new();
        for (entry, note) in self.results.iter().enumerate() {
            // A truncated body can begin with a long run of whitespace.
            // It is never safe to substitute an attachment for that text.
            let bare = note.has_full_body()
                && note.syntax.is_none()
                && note.body.trim().is_empty()
                && !note.files.is_empty();
            let named = |name: &str| {
                let name = name.to_lowercase();
                words.iter().all(|word| name.contains(word))
            };
            let by_name = !typed && !words.is_empty() && note.files.iter().any(|f| named(&f.name));
            if !bare && !by_name {
                self.hits.push(Hit { entry, file: None });
            }
            let dest = if bare || by_name {
                &mut self.hits
            } else {
                &mut related
            };
            for (i, file) in note.files.iter().enumerate() {
                if dest.len() >= LIMIT || (typed && !bare) {
                    break;
                }
                if !by_name || named(&file.name) {
                    dest.push(Hit {
                        entry,
                        file: Some(i),
                    });
                }
            }
            if !bare && by_name {
                related.push(Hit { entry, file: None });
            }
            if self.hits.len() >= LIMIT {
                break;
            }
        }
        self.hits
            .extend(related.into_iter().take(LIMIT - self.hits.len()));
    }

    pub(super) fn load_selection(&mut self, db: &Store) -> bool {
        let Some(hit) = self.hits.get(self.selected) else {
            return false;
        };
        if hit.file.is_none() {
            if let Err(e) = db.load_body(&mut self.results[hit.entry]) {
                self.error = Some(format!("Не удалось открыть запись. {e}"));
                return false;
            }
        }
        true
    }

    pub(super) fn compact_selection(&mut self) {
        self.file_preview = None;
        if let Some(hit) = self.hits.get(self.selected) {
            self.results[hit.entry].compact_body();
        }
    }

    pub(super) fn step(&mut self, delta: isize) {
        if self.len() > 1 {
            self.compact_selection();
            self.selected =
                (self.selected as isize + delta).rem_euclid(self.len() as isize) as usize;
        }
    }
}
