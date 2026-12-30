use super::*;
use crate::{ocr::Mode, store::OcrJob};
use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc,
};

type Text = Result<String, String>;

#[derive(Default)]
pub(crate) struct Recognition {
    worker: Option<mpsc::Receiver<(OcrJob, Text)>>,
    manual: Option<(i64, usize)>,
    retries: VecDeque<OcrJob>,
    scan: bool,
    loaded: Option<i64>,
    items: HashMap<usize, Text>,
}

impl Recognition {
    fn retrying(&self, id: i64, position: usize) -> bool {
        self.manual == Some((id, position))
            || self
                .retries
                .iter()
                .any(|job| (job.entry_id, job.position) == (id, position))
    }

    pub(crate) fn result(&self, id: i64, position: usize) -> Option<&Text> {
        if self.loaded != Some(id) || self.retrying(id, position) {
            return None;
        }
        self.items.get(&position)
    }

    pub(super) fn invalidate(&mut self) {
        self.scan = true;
        self.loaded = None;
        self.items.clear();
    }
}

impl App {
    pub(crate) fn load_ocr(&mut self, id: i64) {
        if self.recognition.loaded == Some(id) {
            return;
        }
        let result = self.db.lock().unwrap().ocr_results(id);
        self.recognition.items.clear();
        self.recognition.loaded = Some(id);
        match result {
            Ok(items) => self.recognition.items = items,
            Err(err) => self.error(err),
        }
    }

    pub(crate) fn retry_ocr(&mut self, id: i64, position: usize, mode: Mode) {
        if self.recognition.retrying(id, position) {
            return;
        }
        if mode == Mode::Russian {
            let result = self.db.lock().unwrap().recognized_image(id, position);
            match result {
                Ok(job) => self.recognition.retries.push_back(job),
                Err(err) => self.error(err),
            }
            return;
        }
        let result = self.db.lock().unwrap().retry_ocr(id, position);
        match result {
            Ok(()) => self.recognition.invalidate(),
            Err(err) => self.error(err),
        }
    }

    pub(super) fn poll_ocr(&mut self) {
        let Some(worker) = &self.recognition.worker else {
            return;
        };
        let result = worker.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return;
        }
        self.recognition.worker = None;
        let manual = self.recognition.manual.take().is_some();
        let Ok((job, text)) = result else {
            self.recognition.scan = false;
            self.error("Не удалось завершить распознавание текста");
            return;
        };
        // A storage move can invalidate the reader's path while decoding.
        if !job.path.starts_with(&self.root) {
            return;
        }
        let searchable = text.as_ref().is_ok_and(|s| !s.is_empty());
        let result = if manual {
            let text = match text {
                Ok(text) => text,
                Err(err) => {
                    self.error(err);
                    return;
                }
            };
            self.db.lock().unwrap().replace_ocr(&job, &text)
        } else {
            self.db.lock().unwrap().save_ocr(&job, text)
        };
        match result {
            Ok(true) => {
                if manual {
                    self.say("Текст распознан по-русски");
                }
                if self.recognition.loaded == Some(job.entry_id) {
                    self.recognition.invalidate();
                }
                if searchable {
                    self.finder.image_indexed();
                    self.library_search.invalidate();
                    self.gallery.dirty |= !self.gallery.query.trim().is_empty();
                    if !self.query.trim().is_empty()
                        && self.confirm.is_none()
                        && !self.edit_tags
                        && !self.editing()
                    {
                        self.refresh();
                    }
                }
            }
            Ok(false) => {}
            Err(err) => {
                if !manual {
                    self.recognition.scan = false;
                }
                self.error(err);
            }
        }
    }

    /// Called after the tray, quick capture and editor have finished saving.
    pub(super) fn start_ocr(&mut self, ctx: &Context) {
        if self.recognition.worker.is_some() || self.moving() {
            return;
        }
        let (mode, next) = if let Some(job) = self.recognition.retries.pop_front() {
            (Mode::Russian, Ok(Some(job)))
        } else if self.recognition.scan {
            (Mode::Auto, self.db.lock().unwrap().next_image())
        } else {
            return;
        };
        match next {
            Ok(Some(job)) => {
                let (tx, rx) = mpsc::channel();
                let wake = ctx.clone();
                let hwnd = self.hwnd;
                let manual = (mode == Mode::Russian).then_some((job.entry_id, job.position));
                let worker = crate::ocr::submit(job.path.clone(), mode, move |result| {
                    // Publish before waking. The tray may not receive any other frames.
                    if tx.send((job, result)).is_ok() {
                        crate::shell::wake_main(&wake, hwnd, false);
                    }
                });
                match worker {
                    Ok(()) => {
                        self.recognition.manual = manual;
                        self.recognition.worker = Some(rx);
                    }
                    Err(err) => {
                        self.recognition.scan = false;
                        self.error(err);
                    }
                }
            }
            Ok(None) => self.recognition.scan = false,
            Err(err) => {
                self.recognition.scan = false;
                self.error(err);
            }
        }
    }
}
