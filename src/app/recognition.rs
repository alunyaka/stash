use super::*;
use crate::store::OcrJob;
use std::{collections::HashMap, sync::mpsc};

type Text = Result<String, String>;

#[derive(Default)]
pub(crate) struct Recognition {
    worker: Option<mpsc::Receiver<(OcrJob, Text)>>,
    scan: bool,
    loaded: Option<i64>,
    pub(crate) items: HashMap<usize, Text>,
}

impl Recognition {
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

    pub(crate) fn retry_ocr(&mut self, id: i64, position: usize) {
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
        let result = self.db.lock().unwrap().save_ocr(&job, text);
        match result {
            Ok(true) => {
                if self.recognition.loaded == Some(job.entry_id) {
                    self.recognition.invalidate();
                }
                if searchable {
                    self.finder.image_indexed();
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
                self.recognition.scan = false;
                self.error(err);
            }
        }
    }

    /// Called after the tray, quick capture and editor have finished saving.
    pub(super) fn start_ocr(&mut self, ctx: &Context) {
        if self.recognition.worker.is_some() || !self.recognition.scan || self.moving() {
            return;
        }
        let next = self.db.lock().unwrap().next_image();
        match next {
            Ok(Some(job)) => {
                let (tx, rx) = mpsc::channel();
                let wake = ctx.clone();
                let hwnd = self.hwnd;
                let worker = thread::Builder::new()
                    .name("stash-ocr".into())
                    .spawn(move || {
                        let result = std::panic::catch_unwind(|| crate::ocr::recognize(&job.path))
                            .unwrap_or_else(|_| Err("Ошибка распознавания изображения".to_owned()));
                        // Publish before waking. The tray may not receive any other frames.
                        if tx.send((job, result)).is_ok() {
                            crate::shell::wake_main(&wake, hwnd, false);
                        }
                    });
                match worker {
                    Ok(_) => self.recognition.worker = Some(rx),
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
