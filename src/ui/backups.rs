use super::*;
use crate::{
    app::backups::Operation,
    store::backup::{Report, Snapshot},
};

pub(crate) fn show(app: &mut App, ui: &mut Ui) {
    ui.separator();
    ui.label(bold("Резервные копии", 15.));
    ui.add_enabled_ui(!app.backups.running(), |ui| {
        ui.horizontal_wrapped(|ui| {
            if compact_button(ui, "Создать копию").clicked() {
                app.storage_operation(Operation::Create);
            }
            if compact_button(ui, "Открыть папку").clicked() {
                let folder = &app.backups.directory;
                let opener = if cfg!(windows) {
                    "explorer.exe"
                } else {
                    "xdg-open"
                };
                if let Err(err) = std::fs::create_dir_all(folder)
                    .and_then(|_| std::process::Command::new(opener).arg(folder).spawn())
                {
                    app.backups.error = Some(format!("Не удалось открыть папку. {err}"));
                }
            }
            if compact_button(ui, "Обновить список").clicked() {
                app.backups.refresh();
            }
            if compact_button(ui, "Проверить хранилище")
                .on_hover_text(
                    "Проверить базу и размеры вложений, показать занятое место по форматам",
                )
                .clicked()
            {
                app.storage_operation(Operation::Inspect);
            }
        });
        ui.add(
            Label::new(small(app.backups.directory.to_string_lossy()))
                .wrap()
                .selectable(true),
        );
        choose(app, ui);
    });
    if !app.backups.status.is_empty() {
        ui.horizontal_wrapped(|ui| {
            if app.backups.running() {
                ui.spinner();
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            ui.add(
                Label::new(small(&app.backups.status))
                    .wrap()
                    .selectable(true),
            );
        });
    }
    if let Some(message) = &app.backups.error {
        ui.add(
            Label::new(RichText::new(message).color(palette(ui.ctx()).red))
                .wrap()
                .selectable(true),
        );
    }
    if let Some(report) = &app.backups.report {
        usage(ui, report);
    }
}

fn label(snapshot: &Snapshot) -> String {
    let kind = if snapshot.automatic {
        "Авто"
    } else {
        "Вручную"
    };
    let date = chrono::DateTime::from_timestamp(snapshot.created, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%d.%m.%Y %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default();
    format!("{date} · {kind}")
}

fn choose(app: &mut App, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        let state = &mut app.backups;
        let selected = state.selected.as_deref();
        let text = state
            .snapshots
            .iter()
            .find(|s| selected == Some(s.path.as_path()))
            .map(label)
            .unwrap_or_else(|| {
                if selected.is_some() {
                    "Другая копия".into()
                } else {
                    "Копий пока нет".into()
                }
            });
        ComboBox::from_id_salt("saved-backups")
            .width(238.)
            .selected_text(text)
            .show_ui(ui, |ui| {
                for snapshot in &state.snapshots {
                    ui.selectable_value(
                        &mut state.selected,
                        Some(snapshot.path.clone()),
                        label(snapshot),
                    )
                    .on_hover_text(snapshot.path.display().to_string());
                }
            });
        #[cfg(windows)]
        if compact_button(ui, "Другая копия…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Выберите папку с файлом stash-backup.txt")
                .pick_folder()
            {
                state.selected = Some(path);
            }
        }
        if let Some(path) = state.selected.clone() {
            if compact_button(ui, "Проверить копию")
                .on_hover_text(path.display().to_string())
                .clicked()
            {
                app.storage_operation(Operation::Verify(path));
            }
        }
    });
}

fn usage(ui: &mut Ui, report: &Report) {
    use attachment::size;
    ui.label(small(format!(
        "Проверка пройдена. Записей — {}, вложений — {}. Всего {} с архивом и корзиной.",
        report.entries,
        report.files,
        size(report.total)
    )));
    Grid::new("storage-check")
        .num_columns(3)
        .spacing([20., 4.])
        .striped(true)
        .show(ui, |ui| {
            ui.label(bold("На диске", 13.));
            ui.label(bold("Файлов", 13.));
            ui.label(bold("Размер", 13.));
            ui.end_row();
            ui.label("База данных");
            ui.label("1");
            ui.label(size(report.database));
            ui.end_row();
            for group in &report.formats {
                let name = if group.format.is_empty() {
                    "Без расширения"
                } else {
                    &group.format
                };
                ui.label(name.chars().take(24).collect::<String>());
                ui.label(group.count.to_string());
                ui.label(size(group.bytes));
                ui.end_row();
            }
        });
}
