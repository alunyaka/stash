//! Storage checks and snapshots run outside the UI thread, against a separate
//! connection. Closing Settings neither cancels work nor discards its result.
use super::*;
use stash::store::backup::{self, Report, Snapshot};

pub(crate) enum Operation {
    Inspect,
    Create,
    Verify(PathBuf),
}

enum Outcome {
    Inspected(Report),
    Created(Snapshot),
    Verified(PathBuf),
}

impl Operation {
    fn label(&self) -> &'static str {
        match self {
            Self::Inspect => "Проверяем базу и вложения…",
            Self::Create => "Копируем базу и вложения…",
            Self::Verify(_) => "Проверяем резервную копию…",
        }
    }

    fn run(self, root: &Path, directory: &Path) -> anyhow::Result<Outcome> {
        match self {
            Self::Inspect => backup::inspect(root).map(Outcome::Inspected),
            Self::Create => backup::create(root, directory, false).map(Outcome::Created),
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
        let root = self.root.clone();
        let directory = self.backups.directory.clone();
        self.backups.error = None;
        self.backups.report = None;
        self.backups.status = operation.label().into();
        match thread::Builder::new()
            .name("stash-storage".into())
            .spawn(move || operation.run(&root, &directory))
        {
            Ok(job) => self.backups.job = Some(job),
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
