use super::*;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Settings {
    pub open: bool,
    pub destination: Option<PathBuf>,
    pub error: Option<String>,
}

fn folder(ui: &mut Ui, label: &str, path: &Path) {
    ui.label(small(label));
    Frame::new()
        .fill(PALE)
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt((label, path))
                .max_height(40.)
                .show(ui, |ui| {
                    ui.add(Label::new(path.to_string_lossy()).wrap().selectable(true));
                });
        });
}

fn actions(ui: &mut Ui, app: &mut App) {
    ui.horizontal(|ui| {
        if button(ui, format!("{}  Открыть папку", icon::FOLDER_OPEN)).clicked() {
            let opener = if cfg!(windows) {
                "explorer.exe"
            } else {
                "xdg-open"
            };
            if let Err(err) = std::process::Command::new(opener)
                .arg(app.storage_path())
                .spawn()
            {
                app.settings.error = Some(format!("Не удалось открыть папку. {err}"));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            #[cfg(windows)]
            if primary(ui, "Выбрать папку…").clicked() {
                let current = app.storage_path();
                if let Some(path) = rfd::FileDialog::new()
                    .set_directory(current.parent().unwrap_or(current))
                    .set_title("Выберите папку для хранилища Stash")
                    .pick_folder()
                {
                    app.settings.destination = Some(path);
                    app.settings.error = None;
                }
            }
            #[cfg(not(windows))]
            ui.add_enabled_ui(false, |ui| primary(ui, "Выбрать папку…"))
                .response
                .on_disabled_hover_text("Перенос доступен в Windows");
        });
    });
}

pub fn settings_window(app: &mut App, ctx: &Context) {
    let moving = app.moving();
    if !app.settings.open && !moving {
        return;
    }
    let confirming = app.settings.destination.is_some();
    let mut close = false;
    let mut cancel = false;
    let response = Modal::new(Id::new("settings"))
        .frame(Frame::new().fill(WHITE).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(440.);
            if moving {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new().color(ACCENT));
                    ui.label(bold("Переносим записи и вложения…", 17.));
                });
                return;
            }
            ui.horizontal(|ui| {
                let title = if confirming { "Перенести хранилище?" } else { "Настройки" };
                ui.label(bold(title, 20.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = tool(ui, icon::X, "Закрыть", MUTED).clicked();
                });
            });
            folder(ui, if confirming { "Текущая папка" } else { "Папка хранилища" }, app.storage_path());
            if let Some(path) = &app.settings.destination {
                folder(ui, "Новая папка", path);
                ui.label("Stash скопирует записи и вложения, проверит копию и только потом удалит данные из прежней папки.");
            } else {
                ui.label("Здесь хранятся записи и вложения. Для переноса выберите папку без других данных Stash.");
            }
            if let Some(message) = &app.settings.error {
                ScrollArea::vertical()
                    .id_salt("move_error")
                    .max_height(40.)
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(message).color(RED)).wrap());
                    });
            }
            ui.add_space(4.);
            if confirming {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, "Перенести").clicked() {
                        app.start_move();
                    }
                    cancel = button(ui, "Отмена").clicked();
                });
            } else {
                actions(ui, app);
            }
        });
    if !app.moving() {
        let dismiss = response.should_close();
        if close || (dismiss && !confirming) {
            app.settings = Settings::default();
        } else if cancel || dismiss {
            app.settings.destination = None;
            app.settings.error = None;
        }
    }
}
