//! Storage checks run outside the UI thread, against a separate connection.
use super::*;
use stash::store::backup::{self, Report};

#[derive(Default)]
pub(crate) struct Backups {
    job: Option<JoinHandle<anyhow::Result<Report>>>,
    pub report: Option<Report>,
    pub error: Option<String>,
}

impl Backups {
    pub fn running(&self) -> bool {
        self.job.is_some()
    }
}

impl App {
    pub(crate) fn inspect_storage(&mut self) {
        if self.moving() || self.backups.running() {
            return;
        }
        let root = self.root.clone();
        self.backups.error = None;
        self.backups.report = None;
        match thread::Builder::new()
            .name("stash-storage".into())
            .spawn(move || backup::inspect(&root))
        {
            Ok(job) => self.backups.job = Some(job),
            Err(err) => self.backups.error = Some(format!("Проверка не запущена. {err}")),
        }
    }

    pub(super) fn poll_backups(&mut self, ctx: &Context) {
        let Some(job) = self.backups.job.as_ref() else {
            return;
        };
        if !job.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let job = self.backups.job.take().unwrap();
        let result = job
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Проверка прервана.")));
        match result {
            Ok(report) => self.backups.report = Some(report),
            Err(err) => self.backups.error = Some(format!("Ошибка проверки. {err:#}")),
        }
    }
}
