use super::{
    http::Client,
    package::{self, Launch, Package},
    Release,
};
use eframe::egui::Context;
use stash::location::{Location, UpdatePolicy};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) enum State {
    Idle,
    Current,
    Available(Release),
    Ready(Package),
}

struct Worker {
    inbox: mpsc::Receiver<Result<State, String>>,
    cancel: Arc<AtomicBool>,
    download: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Updates {
    location: Location,
    pub policy: UpdatePolicy,
    pub state: State,
    pub error: Option<String>,
    pub launch: Option<Launch>,
    pending: Option<Worker>,
    last_check: Option<Instant>,
}

impl Updates {
    pub fn new(location: &Location) -> Self {
        Self {
            location: location.clone(),
            policy: location.update_policy(),
            state: State::Idle,
            error: None,
            launch: None,
            pending: None,
            last_check: None,
        }
    }

    pub fn set_policy(&mut self, ctx: &Context, policy: UpdatePolicy) {
        let save = || -> anyhow::Result<()> {
            if let UpdatePolicy::Download(folder) = &policy {
                package::check_folder(folder)?;
            }
            self.location.save_update_policy(&policy)
        };
        if let Err(e) = save() {
            self.error = Some(format!("Настройка не сохранена. {e:#}"));
            return;
        }
        self.cancel();
        self.policy = policy;
        self.last_check = None;
        ctx.request_repaint();
    }

    pub fn progress(&self) -> Option<&'static str> {
        self.pending.as_ref().map(|w| {
            if w.download {
                "Скачиваем и проверяем SHA-256…"
            } else {
                "Проверяем релизы GitHub…"
            }
        })
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.error = None;
    }

    pub fn start(&mut self, ctx: &Context, download: Option<(Release, PathBuf)>) {
        if self.pending.is_some() {
            return;
        }
        if download.is_none() {
            self.last_check = Some(Instant::now());
        }
        self.error = None;
        let (sender, inbox) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let ctx = ctx.clone();
        let loading = download.is_some();
        let worker = std::thread::Builder::new()
            .name("stash-updates".into())
            .spawn(move || {
                let fetch = || -> anyhow::Result<State> {
                    let client = Client::new(&stop)?;
                    if let Some((release, folder)) = download {
                        Ok(State::Ready(Package::download(&client, release, &folder)?))
                    } else {
                        Ok(client.check()?.map_or(State::Current, State::Available))
                    }
                };
                let _ = sender.send(fetch().map_err(|e| format!("{e:#}")));
                ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
            });
        match worker {
            Ok(_) => {
                self.pending = Some(Worker {
                    inbox,
                    cancel,
                    download: loading,
                })
            }
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    // Only the explicit launch button may set self.launch. Neither polling nor
    // receiving a completed download can close the app or run the new file.
    pub fn poll(&mut self, ctx: &Context) -> Option<String> {
        if self.policy != UpdatePolicy::Manual && self.pending.is_none() {
            if let Some(wait) = self
                .last_check
                .and_then(|t| INTERVAL.checked_sub(t.elapsed()))
            {
                ctx.request_repaint_after(wait);
            } else {
                self.start(ctx, None);
            }
        }
        let worker = self.pending.as_ref()?;
        let result = match worker.inbox.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Проверка обновлений прервана".into()),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        self.pending = None;
        ctx.request_repaint();
        match result {
            Err(message) => self.error = Some(message),
            Ok(state) => {
                self.state = state;
                match &self.state {
                    State::Available(release) => {
                        if let UpdatePolicy::Download(folder) = &self.policy {
                            self.start(ctx, Some((release.clone(), folder.clone())));
                        } else {
                            return Some(format!(
                                "Вышла Stash {}. Откройте настройки обновлений.",
                                release.version
                            ));
                        }
                    }
                    State::Ready(package) => {
                        return Some(format!(
                        "Stash {} скачана и проверена. Запуск доступен в настройках обновлений.",
                        package.release.version
                    ))
                    }
                    _ => (),
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_default_stays_offline_and_cancellation_drops_late_replies() -> anyhow::Result<()> {
        let profile = tempfile::tempdir()?;
        let location = Location::new(profile.path())?;
        let ctx = Context::default();
        let mut updates = Updates::new(&location);
        assert!(updates.poll(&ctx).is_none());
        assert!(updates.last_check.is_none());
        assert!(updates.pending.is_none());
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, inbox) = mpsc::channel();
        updates.pending = Some(Worker {
            inbox,
            cancel: cancel.clone(),
            download: false,
        });
        updates.cancel();
        assert!(cancel.load(Ordering::Relaxed));
        assert!(sender.send(Ok(State::Current)).is_err());
        assert!(matches!(updates.state, State::Idle));
        assert!(updates.launch.is_none());
        Ok(())
    }
}
