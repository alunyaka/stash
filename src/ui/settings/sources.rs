use super::*;

pub(super) fn show(ui: &mut Ui, app: &mut App, c: Palette) {
    let reserved = if app.settings.error.is_some() {
        276.
    } else {
        228.
    };
    ScrollArea::vertical()
        .id_salt("source-options")
        .auto_shrink([false, true])
        .max_height((ui.ctx().screen_rect().height() - reserved).max(108.))
        .show(ui, |ui| {
            options(ui, app, c);
            ui.add_space(10.);
            ui.separator();
            ui.add_space(5.);
            saved_sources(ui, app, c);
            #[cfg(windows)]
            clipper(ui, app, c);
        });
}

fn options(ui: &mut Ui, app: &mut App, c: Palette) {
    ui.add_space(10.);
    ui.label(bold("Сохранение источника", 17.).color(c.ink));
    let shortcut = app
        .hotkeys
        .get(Command::Capture)
        .map(|key| format!(" ({key})"))
        .unwrap_or_default();
    let hint = format!("При быстром захвате{shortcut} Stash может запомнить, откуда взят выделенный текст. При обычном копировании и вставке текста источник не сохраняется.");
    ui.label(small(hint).color(c.muted));
    ui.add_space(8.);
    let prefs = &mut app.settings.source_prefs;
    ui.checkbox(&mut prefs.window, "Приложение и заголовок окна");
    ui.checkbox(&mut prefs.url, "Адрес страницы");
    ui.label(
        small("Если браузер передал адрес, Stash отбросит параметры запроса и фрагмент после #.")
            .color(c.muted),
    );
    ui.add_space(8.);
    ui.checkbox(&mut prefs.files, "Исходные пути импортированных файлов");
    ui.label(
        small(
            "Сохранять путь к каждому новому вложению при импорте, в том числе в быстрой записи.",
        )
        .color(c.muted),
    );
}

#[cfg(windows)]
fn clipper(ui: &mut Ui, app: &mut App, c: Palette) {
    use crate::clipper::setup::{self, Status};

    let status = *app
        .settings
        .clipper
        .get_or_insert_with(|| setup::status(&app.location));
    ui.add_space(10.);
    ui.separator();
    ui.add_space(5.);
    ui.label(bold("Статьи из Chrome и Edge", 15.).color(c.ink));
    ui.label(small("Нажатие значка расширения сразу сохранит статью. Для адреса страницы, браузера и заголовка действуют применённые настройки выше.").color(c.muted));
    ui.add_space(4.);
    if status == Status::OtherProfile {
        ui.label(
            small("Сейчас подключён другой профиль. При подключении его заменит текущий.")
                .color(c.red),
        );
    }
    let mut result = None;
    ui.horizontal_wrapped(|ui| {
        if status == Status::Connected {
            ui.label(small("Stash Clipper подключён").color(c.accent));
        } else {
            let label = if status == Status::Incomplete {
                "Восстановить подключение Stash Clipper"
            } else {
                "Подключить Stash Clipper"
            };
            if button(ui, label).clicked() {
                result = Some(setup::connect(&app.location));
            }
        }
        if matches!(status, Status::Connected | Status::Incomplete)
            && compact_button(ui, "Отключить Stash Clipper").clicked()
        {
            result = Some(setup::disconnect(&app.location));
        }
    });
    ui.label(
        small("Подключение и отключение действуют сразу для текущего пользователя Windows.")
            .color(c.muted),
    );
    if let Some(result) = result {
        app.settings.clipper = None;
        app.settings.error = result.err().map(|e| format!("Stash Clipper. {e:#}"));
        ui.ctx().request_repaint();
    }
}

fn saved_sources(ui: &mut Ui, app: &mut App, c: Palette) {
    ui.label(bold("Уже сохранённые источники", 15.).color(c.ink));
    ui.label(small("Заголовки, адреса и пути могут содержать личные данные. Они хранятся в библиотеке и её резервных копиях. Отключение сбора действует только на новые записи и вложения.").color(c.muted));
    if app.settings.clear_sources {
        ui.label("Удалить сведения об источниках из всех записей, включая архив и корзину? Сами записи, файлы и созданные ранее резервные копии останутся. Отменить удаление нельзя.");
        ui.horizontal_wrapped(|ui| {
            if destructive(ui, "Удалить все источники").clicked() {
                let result = app.db.lock().unwrap().forget_all_sources();
                match result {
                    Ok(()) => {
                        app.sources_forgotten();
                        app.settings.clear_sources = false;
                        app.settings.cleared_sources = true;
                        app.settings.error = None;
                    }
                    Err(e) => {
                        app.settings.error = Some(format!("Не удалось удалить источники. {e:#}"))
                    }
                }
            }
            if button(ui, "Оставить").clicked() {
                app.settings.clear_sources = false;
            }
        });
    } else if app.settings.cleared_sources {
        ui.label(small("Сведения об источниках удалены из библиотеки.").color(c.muted));
    } else if compact_danger(ui, "Очистить сведения об источниках…").clicked()
    {
        app.settings.clear_sources = true;
    }
}

pub(super) fn actions(ui: &mut Ui, app: &mut App) -> bool {
    ui.separator();
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 35.),
        Layout::right_to_left(Align::Center),
        |ui| {
            let apply = primary(ui, "Применить").clicked();
            let cancel = button(ui, "Отмена").clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if compact_button(ui, "Снять флажки")
                    .on_hover_text("Снять все флажки сохранения источников")
                    .clicked()
                {
                    app.settings.source_prefs = Default::default();
                }
            });
            cancel || (apply && app.save_source_prefs())
        },
    )
    .inner
}
