use super::*;
use crate::store::backup::Report;

pub(crate) fn show(app: &mut App, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!app.backups.running(), Button::new("Проверить хранилище"))
            .clicked()
        {
            app.inspect_storage();
        }
        if app.backups.running() {
            ui.spinner();
            ui.label(small("Проверяем базу и вложения…"));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    });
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
