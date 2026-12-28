use super::*;
use stash::hotkeys::{key_name, keys, MODIFIERS};
use std::path::{Path, PathBuf};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    Keys,
    Storage,
}

#[derive(Default)]
pub struct Settings {
    pub open: bool,
    pub section: Section,
    pub keys: Bindings,
    pub expanded: bool,
    pub preview: Option<&'static Preset>,
    pub destination: Option<PathBuf>,
    pub error: Option<String>,
}

fn folder(ui: &mut Ui, label: &str, path: &Path) {
    ui.label(small(label));
    Frame::new()
        .fill(palette(ui.ctx()).pale)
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

// A miniature of the sidebar and note list uses the actual palette.
fn swatch(
    ui: &mut Ui,
    choice: &'static Preset,
    selected: bool,
    width: f32,
    colors: Palette,
) -> Response {
    let (area, response) = ui.allocate_exact_size(vec2(width, 82.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, choice.name)
    });
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if !ui.is_rect_visible(area) {
        return response;
    }
    let sample = choice.colors(ui.ctx().system_theme());
    let p = ui.painter();
    let card = Rect::from_min_size(area.min, vec2(area.width(), 60.));
    if response.hovered() {
        p.rect_filled(
            area.expand(2.),
            9,
            theme::mix(colors.panel, colors.accent, 12),
        );
    }
    let active = selected || response.has_focus();
    let outline = if active || response.hovered() {
        colors.accent
    } else {
        colors.line
    };
    p.rect_filled(card, 9, sample.panel);
    let inset = card.shrink(5.);
    let side = Rect::from_min_size(inset.min, vec2(inset.width() * 0.25, inset.height()));
    p.rect_filled(side, 5, sample.rail);
    let x = side.right() + 14.;
    for n in 0..3 {
        let y = inset.top() + (n + 1) as f32 * inset.height() / 4.;
        let (left, right) = if n == 1 {
            (sample.rail_accent, sample.accent)
        } else {
            (sample.rail_muted, sample.muted)
        };
        let bar = |x, length, color| {
            p.rect_filled(
                Rect::from_min_size(pos2(x, y - 1.5), vec2(length, 3.)),
                1,
                color,
            );
        };
        bar(side.left() + 6., side.width() - 12., left);
        p.circle_filled(pos2(x, y), 2., sample.accent);
        bar(
            x + 8.,
            (inset.right() - x - 26.) * [0.94, 0.62, 0.79][n],
            right,
        );
    }
    p.rect_stroke(
        card,
        9,
        Stroke::new(
            if response.hovered() {
                2.5_f32
            } else if active {
                2_f32
            } else {
                1_f32
            },
            outline,
        ),
        StrokeKind::Inside,
    );
    if selected {
        let check = card.right_top() + vec2(-12., 12.);
        p.circle_filled(check, 8., sample.fill);
        p.text(
            check,
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(12.),
            sample.on_fill,
        );
    }
    p.text(
        area.center_bottom(),
        Align2::CENTER_BOTTOM,
        choice.name,
        FontId::proportional(13.),
        if selected { colors.accent } else { colors.ink },
    );
    response
}

fn appearance(ui: &mut Ui, app: &mut App, colors: Palette) {
    let selected = app.settings.preview.unwrap_or(app.theme);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Палитра").size(14.).color(colors.muted));
        ui.label(RichText::new(selected.name).color(colors.accent).size(14.));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if app.settings.expanded {
                "Свернуть"
            } else {
                "Все палитры"
            };
            let arrow = if app.settings.expanded {
                icon::CARET_UP
            } else {
                icon::CARET_DOWN
            };
            if compact_button(ui, format!("{label}  {arrow}")).clicked() {
                app.settings.expanded = !app.settings.expanded;
            }
        });
    });
    let themes = if app.settings.expanded {
        theme::THEMES
    } else {
        &theme::THEMES[..6]
    };
    let reserved = if app.settings.error.is_some() {
        280.
    } else {
        230.
    };
    let height = (ui.ctx().screen_rect().height() - reserved).clamp(110., 316.);
    ScrollArea::vertical()
        .id_salt(("palettes", app.settings.expanded))
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let width = (ui.available_width() - 28.) / 3.;
            ui.spacing_mut().item_spacing = vec2(10., 9.);
            for row in themes.chunks(3) {
                ui.horizontal(|ui| {
                    for &item in row {
                        if swatch(ui, item, selected.id == item.id, width, colors).clicked() {
                            app.settings.preview = Some(item);
                            app.settings.error = None;
                            ui.ctx().request_repaint();
                        }
                    }
                });
            }
        });
}

fn shortcuts(ui: &mut Ui, app: &mut App, colors: Palette) {
    ui.label(small("Сочетания действуют во всех приложениях Windows. Изменения вступят в силу после применения."));
    let before = app.settings.keys;
    Grid::new("global_keys").spacing([12., 10.]).show(ui, |ui| {
        for cmd in COMMANDS {
            let slot = &mut app.settings.keys.0[cmd as usize];
            let mut chord = slot.unwrap_or_else(|| cmd.default_chord());
            let mut enabled = slot.is_some();
            ui.checkbox(&mut enabled, cmd.label());
            ui.add_enabled_ui(enabled, |ui| {
                ComboBox::from_id_salt(("mods", cmd as usize))
                    .width(135.)
                    .selected_text(chord.prefix())
                    .show_ui(ui, |ui| {
                        for (bits, label) in MODIFIERS {
                            ui.selectable_value(&mut chord.modifiers, bits, label);
                        }
                    });
            });
            ui.add_enabled_ui(enabled, |ui| {
                ComboBox::from_id_salt(("key", cmd as usize))
                    .width(80.)
                    .selected_text(key_name(chord.key))
                    .show_ui(ui, |ui| {
                        for vk in keys() {
                            ui.selectable_value(&mut chord.key, vk, key_name(vk));
                        }
                    });
            });
            *slot = enabled.then_some(chord);
            ui.end_row();
        }
    });
    if app.settings.keys != before {
        app.settings.error = None;
    }
    let missing = app
        .hotkeys
        .enabled()
        .filter(|&(cmd, chord)| app.active_keys.get(cmd) != Some(chord))
        .map(|(_, chord)| chord.to_string())
        .collect::<Vec<_>>();
    if !cfg!(windows) {
        ui.label(small("Регистрация доступна только в Windows."));
    } else if !missing.is_empty() {
        ui.colored_label(
            colors.red,
            format!(
                "Сейчас недоступны {}. Измените их или повторите попытку.",
                missing.join(", ")
            ),
        );
    }
}

fn key_actions(ui: &mut Ui, app: &mut App) -> bool {
    let mut close = false;
    ui.separator();
    ui.horizontal(|ui| {
        if button(ui, "По умолчанию").clicked() {
            app.settings.keys = Bindings::default();
            app.settings.error = None;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled_ui(cfg!(windows), |ui| primary(ui, "Применить"))
                .inner
                .clicked()
            {
                app.apply_hotkeys();
            }
            close = button(ui, "Отмена").clicked();
        });
    });
    close
}

pub fn settings_window(app: &mut App, ctx: &Context) {
    let moving = app.moving();
    if !app.settings.open && !moving {
        return;
    }
    let colors = palette(ctx);
    let confirming = app.settings.destination.is_some();
    let mut close = false;
    let mut cancel = false;
    let response = Modal::new(Id::new("settings"))
        .frame(Frame::new().fill(colors.panel).stroke(Stroke::new(1_f32, colors.line)).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(500.);
            if moving || app.applying_keys {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new().color(colors.accent));
                    ui.label(bold(if moving { "Переносим записи и вложения…" } else { "Применяем сочетания…" }, 17.));
                });
                return;
            }
            ui.horizontal(|ui| {
                let title = if confirming { "Перенести хранилище?" } else { "Настройки" };
                ui.label(bold(title, 20.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = tool(ui, icon::X, "Закрыть", colors.muted).clicked();
                });
            });
            if !confirming {
                ui.horizontal(|ui| {
                    for (section, glyph, name) in [
                        (Section::Appearance, icon::PALETTE, "Оформление"),
                        (Section::Keys, icon::KEYBOARD, "Клавиши"),
                        (Section::Storage, icon::FOLDER, "Хранилище"),
                    ] {
                        let active = app.settings.section == section;
                        if tab_button(ui, &format!("{glyph}  {name}"), active).clicked() && !active {
                            app.settings.section = section;
                            app.settings.preview = None;
                            app.settings.keys = app.hotkeys;
                            app.settings.error = None;
                        }
                    }
                });
            }
            if !confirming && app.settings.section == Section::Keys {
                let reserved = if app.settings.error.is_some(){260.}else{210.};
                ScrollArea::vertical().id_salt("keys").auto_shrink([false,true])
                    .max_height((ctx.screen_rect().height()-reserved).max(120.)).show(ui,|ui|{
                        shortcuts(ui, app, colors);
                        ui.collapsing("Сочетания внутри Stash",|ui|{
                            Grid::new("local_keys").spacing([18.,6.]).show(ui,|ui|{
                                for (keys,label) in [
                                    ("Ctrl + N", "Новая запись или задача"),
                                    ("Ctrl + F", "Поиск в текущем разделе"),
                                    ("Ctrl + E", "Редактировать запись"),
                                    ("Ctrl + 0", "Настройки"),
                                    ("Ctrl + Enter", "Сохранить"),
                                    ("Ctrl + щелчок", "Поставить или снять отметку"),
                                    ("Shift + щелчок", "Выделить диапазон"),
                                    ("Ctrl + Shift + щелчок", "Добавить диапазон к выбору"),
                                    ("Esc", "Отменить выбор или вернуться назад"),
                                ] {
                                    ui.monospace(keys);ui.label(label);ui.end_row();
                                }
                            });
                        });
                    });
            } else if !confirming && app.settings.section == Section::Appearance {
                appearance(ui, app, colors);
            } else {
                folder(ui, if confirming { "Текущая папка" } else { "Папка хранилища" }, app.storage_path());
                if let Some(path) = &app.settings.destination {
                    folder(ui, "Новая папка", path);
                    ui.label("Stash скопирует записи и вложения, проверит копию и только потом удалит данные из прежней папки.");
                } else {
                    ui.label("Здесь хранятся записи и вложения. Для переноса выберите папку без других данных Stash.");
                }
            }
            if let Some(message) = &app.settings.error {
                ScrollArea::vertical()
                    .id_salt("move_error")
                    .max_height(40.)
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(message).color(colors.red)).wrap());
                    });
            }
            ui.add_space(4.);
            if confirming {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 35.), Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, "Перенести").clicked() {
                        app.start_move();
                    }
                    cancel = button(ui, "Отмена").clicked();
                });
            } else if app.settings.section == Section::Keys {
                close |= key_actions(ui, app);
            } else if app.settings.section == Section::Storage {
                actions(ui, app);
            } else {
                ui.separator();
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 35.), Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, "Применить").clicked() {
                        close = app.save_theme();
                    }
                    close |= button(ui, "Отмена").clicked();
                });
            }
        });
    if !app.moving() && !app.applying_keys {
        let dismiss = response.should_close();
        if close || (dismiss && !confirming) {
            app.settings = Settings::default();
        } else if cancel || dismiss {
            app.settings.section = Section::Storage;
            app.settings.destination = None;
            app.settings.error = None;
        }
    }
}
