//! Autosave editor text separately from the published entry. Restoring it is
//! reversible and never imports files, fires reminders or changes link targets.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(super) struct Autosave {
    pending: Option<Instant>,
    fingerprint: Option<(i64, u64)>,
}

impl App {
    pub(super) fn restore_drafts(&mut self) {
        self.recover_text(0);
        let id = self.db.lock().unwrap().interrupted_edit();
        if let Ok(Some(id)) = id {
            if let Some(item)=self.links.items().iter().find(|i|matches!(i.target,stash::store::links::Target::Note(n)|stash::store::links::Target::Snippet(n) if n==id)) {
                let target=item.target;
                self.open_target(target);
                if self.rows.get(self.selected).is_some_and(|e|e.id==id) {
                    self.edit_selected();
                }
            }
        }
    }

    pub(super) fn recover_text(&mut self, slot: i64) {
        let saved = self.db.lock().unwrap().checkpoint_text(slot);
        match saved {
            Ok(Some((value, starred))) => {
                let (draft, tags) = match &mut self.edit {
                    Some(edit) => (&mut edit.draft, &mut edit.tags),
                    None => (&mut self.draft, &mut self.draft_tags),
                };
                draft.body = value.body;
                draft.snippet_title = value.title;
                draft.starred = starred;
                *tags = value.tags;
                self.say("Восстановлен текст черновика. Проверьте вложения перед сохранением.");
            }
            Err(err) => self.error(err),
            _ => {}
        }
    }

    pub(super) fn forget_draft(&mut self, slot: i64) {
        self.autosave = Autosave::default();
        let cleared = self.db.lock().unwrap().forget_checkpoint(slot);
        if let Err(err) = cleared {
            self.error(err);
        }
    }

    // Keep the first deadline during continuous typing. A quiet editor
    // has no timer and never needs to hash the same body every second.
    pub(crate) fn draft_changed(&mut self) {
        self.live.edited();
        self.queue_checkpoint();
    }

    pub(super) fn queue_checkpoint(&mut self) {
        self.autosave
            .pending
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(400));
    }

    pub(super) fn autosave(&mut self, ctx: &Context, now: Instant) {
        let Some(deadline) = self.autosave.pending else {
            return;
        };
        if !self.hidden && self.page == Page::Compose && now < deadline {
            ctx.request_repaint_after(deadline - now);
            return;
        }
        self.autosave.pending = None;
        let (slot, draft, tags, changed) = if let Some(edit) = &self.edit {
            (edit.original.id, &edit.draft, &edit.tags, edit.dirty())
        } else {
            (
                0,
                &self.draft,
                &self.draft_tags,
                self.has_draft() || !self.draft_tags.is_empty(),
            )
        };
        let mut h = DefaultHasher::new();
        (
            &draft.body,
            &draft.snippet_title,
            tags,
            draft.starred,
            changed,
        )
            .hash(&mut h);
        let fingerprint = (slot, h.finish());
        if self.autosave.fingerprint == Some(fingerprint) {
            return;
        }
        let result = if changed {
            self.db.lock().unwrap().checkpoint(slot, draft, tags)
        } else {
            self.db.lock().unwrap().forget_checkpoint(slot)
        };
        match result {
            Ok(()) => self.autosave.fingerprint = Some(fingerprint),
            Err(err) => {
                if !self.hidden && self.page == Page::Compose {
                    let retry = Duration::from_secs(5);
                    self.autosave.pending = Some(now + retry);
                    ctx.request_repaint_after(retry);
                }
                self.error(format!("Не удалось сохранить черновик. {err}"));
            }
        }
    }
}

#[cfg(test)]
impl App {
    pub(super) fn autosave_pending(&self) -> bool {
        self.autosave.pending.is_some()
    }
}
