//! All operations, including Drop, run on the thread that owns the tray window.
use super::{Bindings, Chord, Command};
use anyhow::{Context, Result};
use std::io;

pub trait Backend {
    fn register(&mut self, chord: Chord) -> io::Result<()>;
    fn unregister(&mut self, chord: Chord) -> io::Result<()>;
}

pub struct Registry<B: Backend> {
    backend: B,
    active: Bindings,
    // May also include an inert registration if OS cleanup failed.
    held: Vec<Chord>,
}

impl<B: Backend> Registry<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            active: Bindings::OFF,
            held: Vec::new(),
        }
    }

    fn reserve(&mut self, chord: Chord) -> io::Result<()> {
        if !self.held.contains(&chord) {
            self.backend.register(chord)?;
            self.held.push(chord);
        }
        Ok(())
    }

    // A conflict during startup should not disable unrelated actions.
    pub fn start(&mut self, saved: Bindings) -> Result<Bindings> {
        saved.validate()?;
        for (cmd, chord) in saved.enabled() {
            if self.reserve(chord).is_ok() {
                self.active.0[cmd as usize] = Some(chord);
            }
        }
        Ok(self.active)
    }

    pub fn lookup(&self, id: usize) -> Option<(Command, Chord)> {
        self.active.enabled().find(|(_, chord)| chord.id() == id)
    }

    // Keep every old registration until both reservation and persistence succeed.
    // On either error, cleanup below releases just the new reservations.
    pub fn apply(
        &mut self,
        next: Bindings,
        save: impl FnOnce(Bindings) -> Result<()>,
    ) -> (Result<Bindings>, Vec<String>) {
        let result = self.commit(next, save);
        (result, self.release_unused())
    }

    fn commit(
        &mut self,
        next: Bindings,
        save: impl FnOnce(Bindings) -> Result<()>,
    ) -> Result<Bindings> {
        next.validate()?;
        for (cmd, chord) in next.enabled() {
            self.reserve(chord).with_context(|| {
                format!(
                    "«{}» — не удалось включить {chord}. Возможно, сочетание занято.",
                    cmd.label()
                )
            })?;
        }
        save(next)?;
        self.active = next;
        Ok(next)
    }

    // Called after either outcome. Retry failed releases on the next change
    // and at shutdown. Never dispatch messages for uncommitted keys.
    fn release_unused(&mut self) -> Vec<String> {
        let mut errors = Vec::new();
        self.held.retain(|&key| {
            if self.active.0.contains(&Some(key)) {
                return true;
            }
            if let Err(err) = self.backend.unregister(key) {
                errors.push(format!("Не удалось освободить {key}. {err}"));
                return true;
            }
            false
        });
        errors
    }
}

impl<B: Backend> Drop for Registry<B> {
    fn drop(&mut self) {
        for &key in &self.held {
            let _ = self.backend.unregister(key);
        }
    }
}
