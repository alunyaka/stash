//! One editing session can publish many revisions without changing the text
//! widget's selection, undo stack or destination. A checkpoint is independent
//! of publication so that a failed write never becomes an implicit discard.
use super::*;
use egui::{
    text::{CCursor, CCursorRange},
    Event, Id, Rect, TextEdit,
};
use std::sync::atomic::AtomicBool;

#[derive(Default)]
pub(crate) struct Live {
    pub area: Option<Rect>,
    pub from_new: bool,
    pub direct: bool,
    first: Option<Instant>,
    deadline: Option<Instant>,
    history: Option<Instant>,
    job: Option<imports::ImportJob>,
    failed: bool,
    saved: bool,
}

impl Live {
    pub(super) fn edited(&mut self) {
        let now = Instant::now();
        self.stop();
        self.failed = false;
        self.saved = false;
        let first = *self.first.get_or_insert(now);
        self.deadline =
            Some((now + Duration::from_millis(750)).min(first + Duration::from_secs(4)));
    }

    pub(super) fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel();
        }
        self.deadline = None;
    }

    pub(crate) fn status(&self) -> &'static str {
        if self.failed {
            "Не сохранено"
        } else if self.pending() {
            "Сохранение…"
        } else if self.saved {
            "Сохранено"
        } else {
            ""
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.job.is_some() || self.deadline.is_some()
    }

    pub(super) fn locked(&self) -> bool {
        self.failed
    }
    pub(super) fn saved(&self) -> bool {
        self.saved
    }
}

impl App {
    pub(crate) fn begin_at(&mut self, ctx: &Context, offset: usize) {
        self.edit_selected();
        if !self.editing() {
            return;
        }
        self.live.direct = true;
        let id = Id::new("edit-body");
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(offset))));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }

    pub(super) fn accepts_typing(&self, ctx: &Context) -> bool {
        self.page == Page::Detail
            && self.filter != Filter::Trash
            && !self.edit_tags
            && self.selection.is_none()
            && !self.raw_view
            && !self.rows.is_empty()
            && !ctx.wants_keyboard_input()
            && !ui::fragments::has_selection(ctx)
    }

    pub(super) fn before_editor_input(&mut self, ctx: &Context) {
        if self.modal_open()
            || self.tag_menu.is_some()
            || self.note_menu.is_some()
            || ctx.memory(|m| m.any_popup_open())
        {
            return;
        }
        if self.accepts_typing(ctx)
            && ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, Event::Text(s) | Event::Paste(s) if !s.is_empty()))
            })
        {
            self.append_at_end(ctx);
            return;
        }
        if self.page != Page::Compose {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S)) {
            self.flush_live(ctx);
            return;
        }
        // Finish on press, before the sidebar handles its click on release.
        // This lets the original click go to the intended note or filter.
        let leave = ctx.input(|i| {
            (i.pointer.any_pressed()
                && self
                    .live
                    .area
                    .zip(i.pointer.interact_pos())
                    .is_some_and(|(r, p)| p.x < r.left() || (self.editing() && p.y < r.top())))
                || ((i.modifiers.command
                    && [Key::N, Key::F, Key::Num0, Key::Tab, Key::H, Key::T, Key::W]
                        .iter()
                        .any(|k| i.key_pressed(*k))
                    || i.modifiers.alt
                        && (i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowRight)))
                    && (self.live.direct || self.live.pending() || self.live.saved))
        });
        if leave {
            self.leave_editor(ctx);
        }
    }

    pub(super) fn append_at_end(&mut self, ctx: &Context) {
        if let Some(row) = self.rows.get(self.selected) {
            self.begin_at(ctx, row.body.chars().count());
        }
    }

    pub(crate) fn leave_editor(&mut self, ctx: &Context) {
        if self.live.failed {
            return;
        }
        if let Some(edit) = &self.edit {
            if self.live.saved || !edit.dirty() {
                self.finish_edit(ctx);
                return;
            }
        } else if self.live.deadline.is_none() && self.live.job.is_none() {
            return;
        }
        // Never publish an empty document in place of the existing note.
        if self
            .edit
            .as_ref()
            .is_some_and(|e| e.draft.body.trim().is_empty() && e.draft.files.is_empty())
        {
            self.confirm = Some(Confirm::DiscardEdit);
            return;
        }
        if self.editing() || !self.draft.body.trim().is_empty() || !self.draft.files.is_empty() {
            // Reuse the transactional editor write when no copying is needed.
            // A foreground import takes ownership of outstanding files on exit.
            if self.edit.as_ref().map_or(self.draft.files.is_empty(), |e| {
                !e.files_changed() || e.draft.files.is_empty()
            }) {
                self.flush_live(ctx);
                if self.live.saved {
                    self.finish_edit(ctx);
                }
                return;
            }
            self.save(ctx);
            if self.page == Page::Compose && !self.importing() {
                self.live.failed = true;
            }
        }
    }

    pub(super) fn poll_live(&mut self, ctx: &Context, now: Instant) {
        if self.page != Page::Compose || self.moving() {
            return;
        }
        if self.modal_open() {
            return;
        }
        if let Some(job) = &self.live.job {
            if let Some(staged) = job.staged() {
                self.live.job = None;
                self.published(ctx, now, staged);
            }
        } else if let Some(deadline) = self.live.deadline {
            if !self.hidden && now < deadline {
                ctx.request_repaint_after(deadline - now);
            } else {
                self.publish(ctx, now);
            }
        }
    }

    pub(super) fn flush_live(&mut self, ctx: &Context) {
        if self.live.job.is_some() {
            self.poll_live(ctx, Instant::now());
        } else if !self.live.saved {
            self.publish(ctx, Instant::now());
        }
    }

    fn publish(&mut self, ctx: &Context, now: Instant) {
        self.live.stop();
        self.live.first = None;
        let (mut draft, destination, copy) = match &self.edit {
            Some(e) => {
                if self.blocked_replacement() {
                    self.live.failed = true;
                    self.error("Изменения не сохранены. Вложение используется в другом черновике.");
                    return;
                }
                let mut d = e.draft.clone();
                d.tags = parse_tags(&e.tags);
                (d, SaveTo::Edit(e.original.id), e.files_changed())
            }
            None => {
                let mut d = self.draft.clone();
                d.tags = parse_tags(&self.draft_tags);
                (d, SaveTo::New, true)
            }
        };
        if draft.body.trim().is_empty() && draft.files.is_empty() {
            return;
        }
        if stash::snippets::language(&draft.body, &draft.tags).is_none() {
            draft.body = ui::task_input::prepare(
                &draft.body,
                self.edit.as_ref().map(|e| e.original.body.as_str()),
                (!self.editing() || self.live.from_new) && !self.disable_schedule,
                chrono::Local::now().naive_local(),
            );
        }
        let copy = copy && !draft.files.is_empty();
        let plan = self
            .db
            .lock()
            .unwrap()
            .plan_import(destination, Arc::new(draft))
            .map(|p| p.record_paths(self.source_prefs.files));
        let result = if copy {
            match plan
                .and_then(|p| imports::ImportJob::launch(ctx, destination, p).map_err(|(_, e)| e))
            {
                Ok(job) => {
                    self.live.job = Some(job);
                    return;
                }
                Err(e) => Err(e),
            }
        } else {
            plan.and_then(|p| p.stage(&AtomicBool::new(false)))
        };
        self.published(ctx, now, result);
    }

    fn published(
        &mut self,
        ctx: &Context,
        now: Instant,
        result: anyhow::Result<crate::store::ReadyImport>,
    ) {
        ctx.request_repaint();
        let remember = self
            .live
            .history
            .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(60));
        let loaded = result.and_then(|ready| {
            ready.commit_editor(
                &mut self.db.lock().unwrap(),
                self.edit.as_ref().map(|e| &e.original),
                remember,
            )
        });
        let mut row = match loaded {
            Ok(entry) => entry,
            Err(e) => {
                self.live.failed = true;
                self.error(format!("Изменения не сохранены. {e:#}"));
                return;
            }
        };
        self.autosave = Default::default();
        self.live.saved = true;
        self.live.failed = false;
        self.errors.retain(|e| {
            !e.starts_with("Изменения не сохранены.") && !e.starts_with("Запись не сохранена.")
        });
        let id = row.id;
        let section = entry_section(&row.body, &row.tags);
        let mut edit = if let Some(mut edit) = self.edit.take() {
            if remember
                && (edit.original.body != row.body
                    || edit.original.tags != row.tags
                    || edit.original.snippet_title != row.snippet_title)
            {
                self.live.history = Some(now);
            }
            row.pinned = edit.original.pinned;
            if edit.files_changed() {
                self.thumbnails.clear();
                self.previews.clear();
            }
            if let Some(slot) = self.rows.iter_mut().find(|e| e.id == id) {
                *slot = row.clone();
            }
            edit.original = row;
            edit
        } else {
            self.live.from_new = true;
            self.preset_snippet = None;
            if self.keeps_snippet_filter(&row.tags) {
                self.reveal_tag = self.snippet_scope().map(str::to_lowercase);
            } else {
                self.query.clear();
            }
            self.first_row = None;
            self.filter = section;
            self.limit = PAGE_SIZE;
            self.refresh();
            self.select_by_id(id);
            for (old, new) in [
                ("draft", "edit-body"),
                ("draft_tags", "edit-tags"),
                ("draft_title", "edit-title"),
            ] {
                let (old, new) = (Id::new(old), Id::new(new));
                TextEdit::load_state(ctx, old)
                    .unwrap_or_default()
                    .store(ctx, new);
                egui::text_edit::TextEditState::default().store(ctx, old);
                ctx.memory_mut(|m| {
                    if m.has_focus(old) {
                        m.request_focus(new)
                    }
                });
            }
            Edit {
                original: row,
                draft: std::mem::take(&mut self.draft),
                tags: std::mem::take(&mut self.draft_tags),
            }
        };
        edit.draft.files = edit
            .original
            .files
            .iter()
            .map(|f| Incoming::File(f.path.clone()))
            .collect();
        self.edit = Some(edit);
        self.undo = None;
        #[cfg(windows)]
        self.recognition.invalidate();
        self.reload_catalog();
    }
}
