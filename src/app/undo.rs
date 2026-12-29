use super::*;
use stash::store::Change;

pub(super) enum Undo {
    Library(Change),
    Star(i64, bool, bool),
    Shelf(Vec<i64>, ShelfAction),
    Merge(Vec<i64>, i64),
    Triage(Change, i64),
}

impl App {
    pub(crate) fn can_undo(&self) -> bool {
        self.undo.is_some()
    }
    pub(crate) fn undo_action(&mut self) {
        let Some(command) = self.undo.take() else {
            return;
        };
        let target = match &command {
            Undo::Triage(_, id) => Some(*id),
            Undo::Merge(ids, _) | Undo::Shelf(ids, _) => ids.first().copied(),
            _ => None,
        };
        let result = match command {
            Undo::Merge(ids, id) => {
                self.db
                    .lock()
                    .unwrap()
                    .undo_merge(&ids, id, chrono::Utc::now().timestamp())
            }
            Undo::Library(change) | Undo::Triage(change, _) => {
                self.db.lock().unwrap().undo_change(change)
            }
            Undo::Star(id, value, active) => {
                let result = self.db.lock().unwrap().set_starred(id, value);
                match result {
                    Ok(()) => {
                        self.end_selection();
                        self.star_changed(id, value, active);
                        self.say("Действие отменено");
                    }
                    Err(err) => self.error(err),
                }
                return;
            }
            Undo::Shelf(ids, action) => {
                self.db
                    .lock()
                    .unwrap()
                    .change_shelf(&ids, action, chrono::Utc::now().timestamp())
            }
        };
        match result {
            Ok(()) => {
                self.end_selection();
                self.changed();
                if let Some(id) = target.filter(|_| self.reviewing()) {
                    self.select_by_id(id);
                }
                self.say("Действие отменено");
            }
            Err(err) => self.error(err),
        }
    }

    pub(super) fn undo_shortcut(&mut self, ctx: &Context) -> bool {
        if self.undo.is_none() || self.edit_tags || self.page == Page::Compose || self.moving() {
            return false;
        }
        if ctx.wants_keyboard_input()
            && !(self.query.is_empty() && ctx.memory(|m| m.has_focus(egui::Id::new("query"))))
        {
            return false;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Z)) {
            self.undo_action();
            return true;
        }
        false
    }
}
