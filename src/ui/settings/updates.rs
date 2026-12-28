use super::*;
use crate::update::{State, Updates};
use stash::location::UpdatePolicy;

fn pick_folder() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Выберите локальную папку для новых версий Stash")
        .pick_folder()
}

fn policy(ui: &mut Ui, updates: &mut Updates, c: Palette) {
    let mut automatic = updates.policy != UpdatePolicy::Manual;
    if ui
        .checkbox(&mut automatic, "Проверять GitHub при запуске и раз в сутки")
        .changed()
    {
        updates.set_policy(
            ui.ctx(),
            if automatic {
                UpdatePolicy::Check
            } else {
                UpdatePolicy::Manual
            },
        );
    }
    if updates.policy != UpdatePolicy::Manual {
        ui.indent("download-policy", |ui| {
            let mut download = matches!(updates.policy, UpdatePolicy::Download(_));
            if ui
                .checkbox(&mut download, "Скачивать новые версии в фоне без запуска")
                .changed()
            {
                if download {
                    if let Some(path) = pick_folder() {
                        updates.set_policy(ui.ctx(), UpdatePolicy::Download(path));
                    }
                } else {
                    updates.set_policy(ui.ctx(), UpdatePolicy::Check);
                }
            }
            if let UpdatePolicy::Download(path) = &updates.policy {
                let path = path.display().to_string();
                ui.horizontal(|ui| {
                    if compact_button(ui, "Другая папка…").clicked() {
                        if let Some(path) = pick_folder() {
                            updates.set_policy(ui.ctx(), UpdatePolicy::Download(path));
                        }
                    }
                    ui.add(Label::new(small(&path).color(c.muted)).truncate())
                        .on_hover_text(path);
                });
            }
        });
    }
    ui.label(small("Проверка обращается к GitHub Releases. Заметки и вложения остаются на компьютере. Изменения настроек сохраняются сразу.").color(c.muted));
}

fn status(ui: &mut Ui, app: &mut App, c: Palette) {
    match &app.updates.state {
        State::Current => {
            ui.colored_label(c.accent, "Установлена последняя стабильная версия.");
        }
        State::Available(release) => {
            let release = release.clone();
            ui.horizontal_wrapped(|ui| {
                ui.label(bold(format!("Доступна версия {}", release.version), 16.).color(c.accent));
                if primary(ui, "Скачать и проверить…").clicked() {
                    if let Some(path) = pick_folder() {
                        app.updates.start(ui.ctx(), Some((release, path)));
                    }
                }
            });
            ui.label(
                small(
                    "Выберите локальный диск NTFS. Stash создаст отдельную папку для новой версии.",
                )
                .color(c.muted),
            );
        }
        State::Ready(package) => {
            let caption = format!(
                "Stash {} скачана · SHA-256 проверена",
                package.release.version
            );
            ui.label(bold(caption, 16.).color(c.accent))
                .on_hover_text(&package.hash);
            let path = package.path.clone();
            ui.add(
                Label::new(small(path.display().to_string()).color(c.muted))
                    .wrap()
                    .selectable(true),
            );
            let blocked = app.update_blocked();
            ui.horizontal_wrapped(|ui| {
                if button(ui, "Показать в Проводнике").clicked() {
                    if let Err(e) = attachment::reveal(&path) {
                        app.updates.error = Some(e.to_string());
                    }
                }
                let launch = ui.add_enabled_ui(!blocked, |ui| {
                    primary(ui, "Закрыть Stash и запустить новую версию")
                });
                if launch.inner.clicked() {
                    app.launch_update(ui.ctx());
                }
            });
            if blocked {
                ui.label(small("Перед запуском сохраните черновики и дождитесь завершения операций с хранилищем.").color(c.red));
            }
            ui.label(
                small(concat!(
                "Текущий EXE останется на месте. Чтобы заменить его, выйдите из Stash через трей, ",
                "перенесите новый EXE на место старого и при необходимости переименуйте. ",
                "Windows может запросить подтверждение запуска."
            ))
                .color(c.muted),
            );
        }
        State::Idle => (),
    }
}

pub(super) fn show(ui: &mut Ui, app: &mut App, c: Palette) {
    let height = (ui.ctx().screen_rect().height() - 225.).max(125.);
    ScrollArea::vertical()
        .id_salt("update-settings")
        .auto_shrink([false, true])
        .max_height(height)
        .show(ui, |ui| {
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                let title = concat!("Stash ", env!("CARGO_PKG_VERSION"), " · Windows x64");
                ui.label(bold(title, 17.));
                if let Some(progress) = app.updates.progress() {
                    ui.spinner();
                    ui.label(small(progress).color(c.muted));
                    if compact_button(ui, "Отменить").clicked() {
                        app.updates.cancel();
                    }
                } else if button(ui, "Проверить обновления").clicked() {
                    app.updates.start(ui.ctx(), None);
                }
            });
            if app.updates.progress().is_none() {
                status(ui, app, c);
            }
            if let Some(message) = &app.updates.error {
                ui.label(small(message).color(c.red));
            }
            ui.separator();
            policy(ui, &mut app.updates, c);
            ui.hyperlink_to(
                "История версий на GitHub",
                "https://github.com/alunyaka/stash/releases",
            );
            ui.add_space(4.);
        });
}
