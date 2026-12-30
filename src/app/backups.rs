//! Storage checks and snapshots run outside the UI thread, against a separate
//! connection. Closing Settings neither cancels work nor discards its result.
use super::*;
use stash::location::BackupPolicy;
use stash::store::backup::{self, Report, Snapshot};

pub(crate) enum Operation {
    Inspect,
    Create,
    Automatic(usize),
    Verify(PathBuf),
    Restore { source: PathBuf, parent: PathBuf },
}

enum Outcome {
    Inspected(Report),
    Created(Snapshot, Option<String>),
    Verified(PathBuf),
    Restored,
}

impl Operation {
    fn label(&self) -> &'static str {
        match self {
            Self::Inspect => "Проверяем базу и вложения…",
            Self::Create => "Копируем базу и вложения…",
            Self::Automatic(_) => "Создаём автоматическую копию…",
            Self::Verify(_) => "Проверяем резервную копию…",
            Self::Restore { .. } => "Проверяем и восстанавливаем копию…",
        }
    }

    fn run(self, root: &Path, directory: &Path, location: &Location) -> anyhow::Result<Outcome> {
        match self {
            Self::Inspect => backup::inspect(root).map(Outcome::Inspected),
            Self::Create => {
                backup::create(root, directory, false).map(|s| Outcome::Created(s, None))
            }
            Self::Automatic(keep) => backup::automatic(root, directory, keep)
                .map(|(snapshot, warning)| Outcome::Created(snapshot, warning)),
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
struct Worker {
    handle: Option<JoinHandle<anyhow::Result<Outcome>>>,
    writing: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // A normal process exit must not detach a copy or interrupt rotation
        // halfway through. Read-only checks need not delay shutdown.
        if self.writing {
            if let Some(job) = self.handle.take() {
                let _ = job.join();
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Backups {
    job: Worker,
    restoring: bool,
    automatic: bool,
    last_auto: Option<i64>,
    retry_at: i64,
    pub policy: BackupPolicy,
    pub edited: BackupPolicy,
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
        let policy = location.backup_policy();
        let mut result = Self {
            directory,
            policy,
            edited: policy,
            ..Default::default()
        };
        result.refresh();
        result
    }

    pub fn running(&self) -> bool {
        self.job.handle.is_some()
    }

    pub fn restoring(&self) -> bool {
        self.restoring
    }

    pub fn refresh(&mut self) {
        match backup::list(&self.directory) {
            Ok(items) => {
                self.selected = items.first().map(|s| s.path.clone());
                self.last_auto = items.iter().find(|s| s.automatic).map(|s| s.created);
                self.snapshots = items;
                self.error = None;
            }
            Err(err) => self.error = Some(format!("Папка копий недоступна. {err:#}")),
        }
    }
}

impl App {
    pub(crate) fn save_backup_policy(&mut self) {
        let plan = self.backups.edited;
        if let Err(err) = self.location.save_backup_policy(plan) {
            self.backups.error = Some(format!("Расписание не сохранено. {err:#}"));
            return;
        }
        self.backups.policy = plan;
        self.backups.retry_at = 0;
        self.backups.error = None;
        self.backups.status = "Расписание сохранено.".into();
    }

    fn schedule_backup(&mut self, ctx: &Context, now: i64) {
        let state = &self.backups;
        if !state.policy.enabled
            || self.moving()
            || state.running()
            || state.close_after_restore
            || self.settings.restore_copy.is_some()
        {
            return;
        }
        let interval = i64::from(state.policy.hours) * 3600;
        let due = state
            .last_auto
            .filter(|&t| t <= now)
            .map_or(now, |last| last.saturating_add(interval))
            .max(state.retry_at);
        if due > now {
            // Re-evaluate the wall clock on wake or after a time-zone change.
            ctx.request_repaint_after(Duration::from_secs((due - now).min(60) as u64));
            return;
        }
        // Avoid a tight retry loop on a missing drive or a full disk.
        let keep = state.policy.keep;
        self.backups.retry_at = now.saturating_add(15 * 60);
        self.storage_operation(Operation::Automatic(keep));
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    pub(crate) fn storage_operation(&mut self, operation: Operation) {
        if self.moving() || self.backups.running() {
            return;
        }
        let writing = !matches!(operation, Operation::Inspect | Operation::Verify(_));
        let restoring = matches!(operation, Operation::Restore { .. });
        let automatic = matches!(operation, Operation::Automatic(_));
        #[cfg(windows)]
        if restoring && self.clip.is_some() {
            self.backups.error = Some("Дождитесь сохранения статьи.".into());
            return;
        }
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
                self.backups.job = Worker {
                    handle: Some(job),
                    writing,
                };
                self.backups.restoring = restoring;
                self.backups.automatic = automatic;
            }
            Err(err) => {
                self.backups.status.clear();
                self.backups.error = Some(format!("Операция не запущена. {err}"));
            }
        }
    }

    pub(super) fn poll_backups(&mut self, ctx: &Context) {
        let Some(job) = self.backups.job.handle.as_ref() else {
            self.schedule_backup(ctx, chrono::Utc::now().timestamp());
            return;
        };
        if !job.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        self.backups.restoring = false;
        let automatic = std::mem::take(&mut self.backups.automatic);
        let job = self.backups.job.handle.take().unwrap();
        let result = job
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Операция прервана.")));
        self.backups.status.clear();
        match result {
            Ok(Outcome::Inspected(report)) => self.backups.report = Some(report),
            Ok(Outcome::Created(snapshot, warning)) => {
                self.backups.refresh();
                if automatic {
                    self.backups.last_auto = Some(snapshot.created);
                    self.backups.retry_at = 0;
                }
                if let Some(message) = warning {
                    self.backups.error = Some(message);
                }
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
            Err(err) => {
                let message = if automatic {
                    format!("Автокопия не создана. Повторим через 15 минут. {err:#}")
                } else {
                    format!("Ошибка операции с хранилищем. {err:#}")
                };
                self.backups.error = Some(message);
            }
        }
        if automatic {
            if let Some(message) = self.backups.error.clone() {
                self.error(message);
            }
        }
        ctx.request_repaint();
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
    fn schedule_is_opt_in_survives_restart_and_waits_until_a_period_elapses() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let profile = Location::new(dir.path()).unwrap();
        let mut app = App::new(&cc, Store::open_profile(&profile).unwrap(), profile.clone());
        let now = chrono::Utc::now().timestamp();
        app.schedule_backup(&ctx, now);
        assert!(!app.backups.running());
        app.backups.edited = BackupPolicy {
            enabled: true,
            hours: 2,
            keep: 1,
        };
        app.save_backup_policy();
        app.schedule_backup(&ctx, now);
        wait(&mut app, &ctx);
        let first = app.backups.snapshots[0].clone();
        assert!(first.automatic);
        app.backups = Backups::new(&profile);
        app.schedule_backup(&ctx, first.created + 7199);
        assert!(!app.backups.running());
        app.schedule_backup(&ctx, first.created + 7200);
        wait(&mut app, &ctx);
        assert!(!first.path.exists());
        assert_eq!(app.backups.snapshots.len(), 1);
        app.backups.edited.enabled = false;
        app.save_backup_policy();
        app.schedule_backup(&ctx, first.created + 7201);
        assert!(!app.backups.running());
    }

    #[test]
    fn an_unavailable_backup_folder_does_not_trigger_a_busy_loop() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let profile = Location::new(dir.path()).unwrap();
        let mut app = App::new(&cc, Store::open_profile(&profile).unwrap(), profile);
        std::fs::write(&app.backups.directory, b"file").unwrap();
        app.backups.edited.enabled = true;
        app.save_backup_policy();
        let now = chrono::Utc::now().timestamp();
        app.schedule_backup(&ctx, now);
        wait(&mut app, &ctx);
        assert!(app.backups.error.is_some());
        app.schedule_backup(&ctx, now + 60);
        assert!(!app.backups.running());
        app.schedule_backup(&ctx, now + 900);
        assert!(app.backups.running());
        wait(&mut app, &ctx);
    }

    #[test]
    fn closing_the_app_waits_until_a_started_backup_is_complete() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let profile = Location::new(dir.path()).unwrap();
        let mut app = App::new(&cc, Store::open_profile(&profile).unwrap(), profile);
        app.storage_operation(Operation::Create);
        let directory = app.backups.directory.clone();
        drop(app);
        let saved = backup::list(&directory).unwrap();
        assert_eq!(saved.len(), 1);
        backup::verify(&saved[0].path).unwrap();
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
