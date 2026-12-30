use super::*;

impl App {
    pub(super) fn draft_paths(&self) -> impl Iterator<Item = &Path> {
        self.draft
            .files
            .iter()
            .chain(self.quick.files())
            .chain(self.edit.iter().flat_map(|edit| edit.draft.files.iter()))
            .filter_map(|input| match input {
                Incoming::File(path) => Some(path.as_path()),
                Incoming::Png(_) => None,
            })
    }

    pub(crate) fn target_ids(&self) -> Vec<i64> {
        if let Some(selected) = &self.selection {
            self.rows
                .iter()
                .filter(|e| selected.contains(&e.id))
                .map(|e| e.id)
                .collect()
        } else {
            self.rows
                .get(self.selected)
                .map(|e| e.id)
                .into_iter()
                .collect()
        }
    }

    pub(crate) fn shelf_action(&mut self, action: ShelfAction) {
        if matches!(self.page, Page::List | Page::Detail) || self.task_in_reader() {
            self.shelf_targets(self.target_ids(), action);
        }
    }

    pub(crate) fn shelf_targets(&mut self, ids: Vec<i64>, action: ShelfAction) {
        if ids.is_empty() || self.editing() || self.edit_tags || self.moving() {
            return;
        }
        if matches!(action, ShelfAction::Trash | ShelfAction::Purge) {
            self.confirm = Some(Confirm::Delete(ids, action == ShelfAction::Purge));
        } else {
            self.apply_shelf(&ids, action);
        }
    }

    pub(super) fn apply_shelf(&mut self, ids: &[i64], action: ShelfAction) {
        if action == ShelfAction::Purge
            && self.draft_paths().any(|path| {
                self.rows.iter().any(|entry| {
                    ids.contains(&entry.id) && entry.files.iter().any(|f| f.path.as_path() == path)
                })
            })
        {
            self.error("Вложение используется в черновике. Сначала сохраните черновик.");
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let result = self.db.lock().unwrap().change_shelf(ids, action, now);
        match result {
            Ok(()) => {
                self.end_selection();
                if self.page != Page::Tasks {
                    self.navigate(Page::List);
                }
                self.thumbnails.clear();
                self.reader_images.clear();
                self.changed();
                self.undo = match action {
                    ShelfAction::Archive => Some(ShelfAction::Unarchive),
                    ShelfAction::Unarchive => Some(ShelfAction::Archive),
                    ShelfAction::Trash => Some(ShelfAction::Restore),
                    ShelfAction::Restore => Some(ShelfAction::Trash),
                    ShelfAction::Purge => None,
                }
                .map(|inverse| Undo::Shelf(ids.to_vec(), inverse));
                self.say(match action {
                    ShelfAction::Archive => "Перемещено в архив",
                    ShelfAction::Unarchive => "Возвращено в записи",
                    ShelfAction::Trash => "Перемещено в корзину на 30 дней",
                    ShelfAction::Restore => "Восстановлено на прежнем месте",
                    ShelfAction::Purge => "Удалено навсегда",
                });
            }
            Err(err) => self.error(err),
        }
    }

    pub(super) fn poll_trash(&mut self, ctx: &Context) {
        let Some(deadline) = self.catalog.next_purge else {
            return;
        };
        let now = chrono::Utc::now().timestamp();
        if deadline > now {
            ctx.request_repaint_after(Duration::from_secs((deadline - now).min(60) as u64));
            return;
        }
        let result = {
            let held: Vec<_> = self.draft_paths().collect();
            self.db.lock().unwrap().purge_expired_except(now, &held)
        };
        match result {
            Ok(_) => {
                if self.filter == Filter::Trash {
                    self.viewer = None;
                    self.previews.clear();
                    self.confirm = self
                        .confirm
                        .take()
                        .filter(|c| !matches!(c, Confirm::Delete(..)));
                }
                self.thumbnails.clear();
                self.reader_images.clear();
                self.changed();
            }
            Err(err) => self.error(err),
        }
        // Retry held attachments and transient failures without a busy loop.
        if self.catalog.next_purge.is_some_and(|t| t <= now) {
            self.catalog.next_purge = Some(now + 60);
            ctx.request_repaint_after(Duration::from_secs(60));
            #[cfg(windows)]
            self.schedule_reminder();
        }
    }
}
