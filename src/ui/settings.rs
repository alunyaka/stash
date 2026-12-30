mod appearance;
mod sources;
mod typefaces;
#[cfg(windows)]
mod updates;

use super::*;
use stash::hotkeys::{key_name, keys, MODIFIERS};
use std::path::{Path, PathBuf};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    Fonts,
    Keys,
    Quick,
    Sources,
    Storage,
    #[cfg(windows)]
    Updates,
}

#[derive(Default)]
pub struct Settings {
    pub compact_list: bool,
    pub counters: stash::location::SidebarCounters,
    pub show_counters: bool,
    pub open: bool,
    pub section: Section,
    pub keys: Bindings,
    pub quick_minutes: u32,
    pub source_prefs: stash::location::SourcePrefs,
    #[cfg(windows)]
    pub(crate) clipper: Option<crate::clipper::setup::Status>,
    pub clear_sources: bool,
    pub cleared_sources: bool,
    pub themes: appearance::Browser,
    pub fonts: stash::typography::Fonts,
    pub faces: typefaces::Picker,
    pub preview: Option<&'static Preset>,
    pub destination: Option<PathBuf>,
    pub(crate) export: export::Export,
    pub restore_copy: Option<(PathBuf, String)>,
    pub error: Option<String>,
}

impl Settings {
    fn updates_visible(&self) -> bool {
        #[cfg(windows)]
        {
            self.section == Section::Updates
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub(crate) fn previewing_fonts(&self) -> bool {
        self.open && self.section == Section::Fonts
    }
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

pub(super) fn open_folder(path: &Path) -> std::io::Result<()> {
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(path).spawn()?;
    Ok(())
}

fn actions(ui: &mut Ui, app: &mut App) {
    ui.horizontal(|ui| {
        if button(ui, format!("{}  Открыть хранилище", icon::FOLDER_OPEN)).clicked()
        {
            if let Err(err) = open_folder(app.storage_path()) {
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

fn quick_settings(ui: &mut Ui, minutes: &mut u32, c: Palette) {
    ui.add_space(15.);
    ui.label(bold("Куда сохранять быструю запись", 17.).color(c.ink));
    ui.add_space(4.);
    ui.label("По умолчанию Stash создаёт новую заметку. Выберите существующую в окне быстрой записи, чтобы добавлять в неё текст и вложения.");
    ui.add_space(12.);
    ui.horizontal(|ui| {
        ui.label("Запоминать выбор на");
        ui.add(
            DragValue::new(minutes)
                .range(0..=stash::location::MAX_QUICK_MINUTES)
                .suffix(" мин"),
        );
    });
    ui.horizontal_wrapped(|ui| {
        for (n, label) in [
            (0, "Не запоминать"),
            (15, "15 мин"),
            (30, "30 мин"),
            (60, "1 час"),
            (120, "2 часа"),
        ] {
            if tab_button(ui, label, *minutes == n).clicked() {
                *minutes = n;
            }
        }
    });
    ui.add_space(6.);
    ui.label(small("После перезапуска Stash или по истечении выбранного времени следующая запись создаст новую заметку.").color(c.muted));
    ui.add_space(12.);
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
            let appearance = !moving && !app.applying_keys && !confirming && app.settings.section == Section::Appearance;
            // The Windows build has one additional tab for updates.
            let max_width = if cfg!(windows) { 960. } else { 870. };
            let width = (ctx.screen_rect().width()-84.).clamp(500.,max_width);
            ui.set_width(if appearance {width} else {width.min(790.)});
            if app.settings.export.running() {
                export::progress(&mut app.settings, ui);
                return;
            }
            if moving || app.applying_keys {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new().color(colors.accent));
                    ui.label(bold(if app.backups.restoring() { "Проверяем и восстанавливаем копию…" } else if moving { "Переносим записи и вложения…" } else { "Применяем сочетания…" }, 17.));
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
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    let compact = ui.available_width() < if cfg!(windows) { 945. } else { 855. };
                    let short = ui.available_width() < if cfg!(windows) { 785. } else { 725. };
                    ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                    for (section, glyph, name) in [
                        (Section::Appearance, icon::PALETTE, "Оформление"),
                        (Section::Fonts, icon::TEXT_AA, "Шрифты"),
                        (Section::Keys, icon::KEYBOARD, "Клавиши"),
                        (Section::Quick, icon::NOTE_PENCIL, "Быстрая запись"),
                        (Section::Sources, icon::INFO, "Источники"),
                        (Section::Storage, icon::FOLDER, "Хранилище"),
                        #[cfg(windows)]
                        (Section::Updates, icon::CLOUD_ARROW_DOWN, "Обновления"),
                    ] {
                        let active = app.settings.section == section;
                        let label=if short {match section {
                            Section::Appearance=>"Темы", Section::Quick=>"Запись",
                            _=>name,
                        }} else {name};
                        let text = if compact { label.to_owned() } else { format!("{glyph}  {name}") };
                        if tab_button(ui, &text, active).on_hover_text(name).clicked() && !active {
                            app.settings.section = section;
                            app.settings.preview = None;
                            app.settings.keys = app.hotkeys;
                            app.settings.quick_minutes = app.quick_minutes;
                            app.settings.source_prefs = app.source_prefs;
                            app.settings.clear_sources = false;
                            app.settings.cleared_sources = false;
                            app.settings.fonts = app.fonts.clone();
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
                                    ("Ctrl + K", "Команды, переходы, вставка кода и ссылок"),
                                    ("Ctrl + Shift + F", "Поиск по библиотеке и подборки"),
                                    ("Ctrl + H", "Недавние записи"),
                                    ("Ctrl + T / Ctrl + W", "Открыть или закрыть вкладку"),
                                    ("Ctrl + Tab", "Следующая вкладка, с Shift — предыдущая"),
                                    ("Alt + ← / →", "Назад и вперёд по ссылкам"),
                                    ("F11", "Режим фокуса"),
                                    ("Ctrl + Z", "Отменить последнее действие"),
                                    ("Ctrl + N", "Новая запись или задача"),
                                    ("Ctrl + F", "Поиск в открытом файле или разделе"),
                                    ("Ctrl + G", "Перейти к строке открытого файла"),
                                    ("Enter / Shift + Enter", "Следующее / предыдущее совпадение в файле"),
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
            } else if !confirming && app.settings.updates_visible() {
                #[cfg(windows)]
                updates::show(ui, app, colors);
            } else if !confirming && app.settings.section == Section::Sources {
                sources::show(ui, app, colors);
            } else if !confirming && app.settings.section == Section::Quick {
                quick_settings(ui, &mut app.settings.quick_minutes, colors);
            } else if !confirming && app.settings.section == Section::Appearance {
                appearance::show(ui, app, colors);
            } else if !confirming && app.settings.section==Section::Fonts {
                typefaces::show(ui, &mut app.settings, colors);
            } else if let Some(path) = &app.settings.destination {
                folder(ui, "Текущая папка", app.storage_path());
                folder(ui, "Новая папка", path);
                ui.label("Stash скопирует записи и вложения, проверит копию и только потом удалит данные из прежней папки.");
            } else {
                let reserved=if app.settings.error.is_some(){278.}else{226.};
                // Keep a stable viewport after the short progress dialog. Otherwise
                // egui clips the export result until the modal has grown for several frames.
                let height=(ctx.screen_rect().height()-reserved).clamp(108.,540.);
                ScrollArea::vertical().id_salt("storage-tools").auto_shrink([false,true])
                    .min_scrolled_height(height).max_height(height).show(ui, |ui| {
                        folder(ui,"Папка хранилища",app.storage_path());
                        ui.label(small("Для переноса выберите папку без других данных Stash."));
                        export::show(app, ui);
                        backups::show(app, ui);
                    });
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
            } else if app.settings.section == Section::Sources {
                close |= sources::actions(ui, app);
            } else if app.settings.section == Section::Quick {
                ui.separator();
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 35.), Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, "Применить").clicked() {
                        close = app.save_quick_minutes();
                    }
                    close |= button(ui, "Отмена").clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if compact_button(ui,"По умолчанию").clicked() {
                            app.settings.quick_minutes = stash::location::DEFAULT_QUICK_MINUTES;
                        }
                    });
                });
            } else if app.settings.section == Section::Storage {
                ui.add_enabled_ui(app.settings.restore_copy.is_none(), |ui| actions(ui, app));
            } else if app.settings.section==Section::Fonts {
                ui.separator();
                ui.allocate_ui_with_layout(vec2(ui.available_width(),35.), Layout::right_to_left(Align::Center),|ui|{
                    if primary(ui,"Применить").clicked() {close=app.save_fonts(ctx);}
                    close |= button(ui, "Отмена").clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center),|ui|{
                        if compact_button(ui,"По умолчанию").clicked(){
                            app.settings.fonts=Default::default();
                            app.settings.error=None;
                            let _=fonts::apply(ctx,&app.settings.fonts);
                        }
                    });
                });
            } else if !app.settings.updates_visible() {
                ui.separator();
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 35.), Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, "Применить").clicked() {
                        close = app.save_theme() && app.set_density(app.settings.compact_list) && app.save_counters();
                    }
                    close |= button(ui, "Отмена").clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if app.settings.show_counters {
                            if compact_button(ui,"По умолчанию").clicked() {
                                app.settings.counters = Default::default();
                                app.settings.error = None;
                            }
                        } else {
                            let selected = app.settings.preview.unwrap_or(app.theme);
                            ui.label(small("Тема").color(colors.muted));
                            ui.label(bold(selected.name, 14.).color(colors.accent));
                        }
                    });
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
