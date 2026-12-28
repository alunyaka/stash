//! Storage checks and snapshots run outside the UI thread, against a separate
//! connection. Closing Settings neither cancels work nor discards its result.
use super::*;
use stash::store::backup::{self, Report, Snapshot};

pub(crate) enum Operation {
    Inspect,
    Create,
    Verify(PathBuf),
    Restore { source: PathBuf, parent: PathBuf },
}

enum Outcome {
    Inspected(Report),
    Created(Snapshot),
    Verified(PathBuf),
    Restored,
}

impl Operation {
    fn label(&self) -> &'static str {
        match self {
            Self::Inspect => "Проверяем базу и вложения…",
            Self::Create => "Копируем базу и вложения…",
            Self::Verify(_) => "Проверяем резервную копию…",
            Self::Restore { .. } => "Проверяем и восстанавливаем копию…",
        }
    }

    fn run(self, root: &Path, directory: &Path, location: &Location) -> anyhow::Result<Outcome> {
        match self {
            Self::Inspect => backup::inspect(root).map(Outcome::Inspected),
            Self::Create => backup::create(root, directory, false).map(Outcome::Created),
            Self::Restore { source, parent } => {
                backup::restore(location, root, &source, &parent)?;
                Ok(Outcome::Restored)
            }
            Self::Verify(path) => {
                backup::verify(&path)?;
                Ok(Outcome::Verified(path))
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Backups {
    job: Option<JoinHandle<anyhow::Result<Outcome>>>,
    restoring: bool,
    pub(super) close_after_restore: bool,
    pub directory: PathBuf,
    pub snapshots: Vec<Snapshot>,
    pub selected: Option<PathBuf>,
    pub report: Option<Report>,
    pub status: String,
    pub error: Option<String>,
}

impl Backups {
    pub fn new(location: &Location) -> Self {
        let directory = location.default_dir().join("backups");
        let mut result = Self {
            directory,
            ..Default::default()
        };
        result.refresh();
        result
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn restoring(&self) -> bool {
        self.restoring
    }

    pub fn refresh(&mut self) {
        match backup::list(&self.directory) {
            Ok(items) => {
                self.selected = items.first().map(|s| s.path.clone());
                self.snapshots = items;
                self.error = None;
            }
            Err(err) => self.error = Some(format!("Папка копий недоступна. {err:#}")),
        }
    }
}

impl App {
    pub(crate) fn storage_operation(&mut self, operation: Operation) {
        if self.moving() || self.backups.running() {
            return;
        }
        let restoring = matches!(operation, Operation::Restore { .. });
        if restoring && self.any_draft() {
            self.backups.error = Some("Сохраните или отмените незавершённые правки и быстрые записи перед восстановлением.".into());
            return;
        }
        let location = self.location.clone();
        let root = self.root.clone();
        let directory = self.backups.directory.clone();
        self.backups.error = None;
        self.backups.report = None;
        self.backups.status = operation.label().into();
        match thread::Builder::new()
            .name("stash-storage".into())
            .spawn(move || operation.run(&root, &directory, &location))
        {
            Ok(job) => {
                self.backups.job = Some(job);
                self.backups.restoring = restoring;
            }
            Err(err) => {
                self.backups.status.clear();
                self.backups.error = Some(format!("Операция не запущена. {err}"));
            }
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
        self.backups.restoring = false;
        let job = self.backups.job.take().unwrap();
        let result = job
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Операция прервана.")));
        self.backups.status.clear();
        match result {
            Ok(Outcome::Inspected(report)) => self.backups.report = Some(report),
            Ok(Outcome::Created(snapshot)) => {
                self.backups.refresh();
                self.backups.status =
                    format!("Резервная копия создана. {}", snapshot.path.display());
                self.backups.selected = Some(snapshot.path);
            }
            Ok(Outcome::Restored) => {
                // Storage.txt now points at the new library. Exit before the
                // tray or the editor can accept any more work on the old one.
                self.tray = false;
                self.backups.close_after_restore = true;
            }
            Ok(Outcome::Verified(path)) => {
                self.backups.status = format!(
                    "База и вложения проверены. Контрольная сумма совпадает. {}",
                    path.display()
                );
            }
            Err(err) => self.backups.error = Some(format!("Ошибка операции с хранилищем. {err:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(app: &mut App, ctx: &Context) {
        let start = Instant::now();
        while app.backups.running() {
            app.poll_backups(ctx);
            thread::sleep(Duration::from_millis(5));
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn restore_waits_for_drafts_and_exits_only_after_verified_switch() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let profile = Location::new(&dir.path().join("library")).unwrap();
        let mut app = App::new(&cc, Store::open_profile(&profile).unwrap(), profile.clone());
        app.storage_operation(Operation::Create);
        wait(&mut app, &ctx);
        let source = app.backups.selected.clone().unwrap();
        let operation = || Operation::Restore {
            source: source.clone(),
            parent: dir.path().into(),
        };
        app.draft.body = "Ещё работаю".into();
        app.storage_operation(operation());
        assert!(!app.moving());
        assert!(app.backups.error.is_some());
        assert_eq!(profile.resolve().unwrap(), app.root);
        app.draft.body.clear();
        app.storage_operation(operation());
        assert!(app.moving());
        wait(&mut app, &ctx);
        assert!(app.backups.close_after_restore);
        assert_ne!(profile.resolve().unwrap(), app.root);
        assert!(backup::inspect(&app.root).is_ok());
    }

    #[test]
    fn backup_worker_survives_closed_settings_and_does_not_race_a_move() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &cc,
            Store::open(dir.path()).unwrap(),
            Location::new(dir.path()).unwrap(),
        );
        app.open_settings();
        app.storage_operation(Operation::Create);
        app.settings.destination = Some(dir.path().join("move"));
        app.start_move();
        assert!(!app.moving());
        assert!(app.settings.error.is_some());
        app.settings = ui::Settings::default();
        wait(&mut app, &ctx);
        let path = app.backups.selected.clone().unwrap();
        assert_eq!(app.backups.snapshots.len(), 1);
        app.storage_operation(Operation::Verify(path));
        wait(&mut app, &ctx);
        assert!(app.backups.status.contains("совпадает"));
        app.storage_operation(Operation::Inspect);
        wait(&mut app, &ctx);
        assert_eq!(app.backups.report.as_ref().unwrap().entries, 0);
    }
}
