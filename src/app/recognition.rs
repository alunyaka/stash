use super::*;
use crate::store::OcrJob;
use std::collections::HashMap;

type Text = Result<String, String>;

#[derive(Default)]
pub(crate) struct Recognition {
    worker: Option<JoinHandle<(OcrJob, Text)>>,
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

    pub(super) fn poll_ocr(&mut self, ctx: &Context) {
        if self.recognition.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            let worker = self.recognition.worker.take().unwrap();
            match worker.join() {
                Ok((job, text)) => {
                    // Ignore a failed read if the library was relocated while decoding.
                    if job.path.starts_with(&self.root) {
                        let result = self.db.lock().unwrap().save_ocr(&job, text);
                        match result {
                            Ok(true) => {
                                self.recognition.invalidate();
                                self.finder.invalidate();
                                if !self.query.trim().is_empty() && self.confirm.is_none()
                                    && !self.edit_tags && !self.editing() {
                                    self.refresh();
                                }
                            }
                            Ok(false) => {}
                            Err(err) => {
                                self.recognition.scan = false;
                                self.error(err);
                            }
                        }
                    }
                }
                Err(_) => {
                    self.recognition.scan = false;
                    self.error("Не удалось запустить распознавание текста");
                }
            }
        }
        if self.recognition.worker.is_none() && self.recognition.scan {
            let next = self.db.lock().unwrap().next_image();
            match next {
                Ok(Some(job)) => {
                    let wake = ctx.clone();
                    let worker = thread::Builder::new().name("stash-ocr".into()).spawn(move || {
                        let result = std::panic::catch_unwind(|| crate::ocr::recognize(&job.path))
                            .unwrap_or_else(|_| Err("Ошибка распознавания изображения".to_owned()));
                        wake.request_repaint_of(egui::ViewportId::ROOT);
                        (job, result)
                    });
                    match worker {
                        Ok(handle) => self.recognition.worker = Some(handle),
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
        if self.recognition.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
    }
}
