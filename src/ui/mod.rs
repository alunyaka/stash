mod controls;
mod editor;
mod finder;
mod gallery;
mod viewer;
pub(crate) use gallery::Gallery;
pub(crate) use viewer::Viewer;
mod attachment;
#[cfg(windows)]
pub(crate) use attachment::{finish_drag, recent_drag};
mod icon_catalog;
mod icon_picker;
mod list;
mod markdown;
mod quick;
mod settings;
mod suggest;
mod tag_actions;
mod tag_icons;
mod tag_svg;
mod tag_tree;
mod task_date;
pub(crate) mod task_input;
mod task_repeat;
mod tasks;
mod theme;
mod thumbnails;
use crate::app::{App, Confirm, Page};
use controls::*;
pub use editor::Previews;
use eframe::egui::*;
use egui_phosphor::regular as icon;
pub use finder::Finder;
pub(crate) use icon_picker::IconPicker;
pub use quick::{quick_window, Quick};
pub use settings::{settings_window, Settings};
use stash::hotkeys::{Bindings, Command, COMMANDS};
use std::time::Instant;
pub(crate) use suggest::dismiss_suggestions;
pub(crate) use tag_icons::{IconChange, TagIcons};
pub use tasks::TaskView;
pub use theme::{by_id, Preset};
use theme::{palette, Palette};
pub(crate) use thumbnails::Thumbnails;

// Three stacked sheets, also used for the notification area icon.
pub fn logo() -> IconData {
    const ACCENT: Color32 = Color32::from_rgb(213, 70, 68);
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0i32..64 {
        for x in 0i32..64 {
            let dx = (x - 32).abs();
            let dy = (y - 32).abs();
            let mut color = if (dx - 18).max(0).pow(2) + (dy - 18).max(0).pow(2) <= 14 * 14 {
                ACCENT
            } else {
                Color32::TRANSPARENT
            };
            for (cy, sheet) in [
                (41, Color32::from_rgb(247, 159, 136)),
                (32, Color32::from_rgb(255, 207, 184)),
                (23, Color32::WHITE),
            ] {
                let dist = dx + 2 * (y - cy).abs();
                if dist <= 24 {
                    color = ACCENT;
                }
                if dist <= 20 {
                    color = sheet;
                }
            }
            rgba.extend_from_slice(&color.to_array());
        }
    }
    IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    // Static subsets keep the same text metrics in Windows and portable builds.
    // Keep egui's fonts and Phosphor as fallbacks for other scripts and symbols.
    for (name, bytes) in [
        (
            "Inter",
            include_bytes!("../../assets/fonts/Inter-Regular.ttf").as_slice(),
        ),
        (
            "Inter SemiBold",
            include_bytes!("../../assets/fonts/Inter-SemiBold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    let normal = fonts.families.get_mut(&FontFamily::Proportional).unwrap();
    normal.insert(0, "Inter".into());
    // Retain the Windows UI font's coverage outside our Inter subsets.
    if let Some(dir) = std::env::var_os("WINDIR") {
        let path = std::path::PathBuf::from(dir).join("Fonts/segoeui.ttf");
        if let Ok(data) = std::fs::read(path) {
            fonts
                .font_data
                .insert("Segoe UI".into(), FontData::from_owned(data).into());
            normal.insert(1, "Segoe UI".into());
        }
    }
    let mut bold = normal.clone();
    bold.insert(0, "Inter SemiBold".into());
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8., 8.);
        style.spacing.button_padding = vec2(10., 5.);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(14.));
        style.animation_time = 0.08;
    });
}

fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(bold_font(size)).strong()
}

fn small(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.).weak()
}

fn border(colors: Palette) -> Frame {
    Frame::new()
        .fill(colors.panel)
        .stroke(Stroke::new(1_f32, colors.line))
        .corner_radius(10)
        .inner_margin(12)
}

fn toolbar(colors: Palette) -> Frame {
    Frame::new()
        .fill(colors.panel)
        .inner_margin(Margin::symmetric(20, 12))
}

pub fn render(app: &mut App, ctx: &Context) {
    app.icons.sync(ctx, &app.catalog);
    let colors = palette(ctx);
    if !app.errors.is_empty() {
        TopBottomPanel::top("errors")
            .frame(Frame::new().fill(colors.pale).inner_margin(10))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if tool(ui, icon::X, "Закрыть", colors.red).clicked() {
                        app.errors.remove(0);
                    }
                    if let Some(msg) = app.errors.first() {
                        ui.colored_label(colors.red, msg);
                    }
                });
            });
    }
    if !app.reminders.is_empty() {
        TopBottomPanel::top("reminders")
            .frame(
                Frame::new()
                    .fill(colors.tint)
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::BELL).size(20.).color(colors.accent));
                    let more = app.reminders.len() - 1;
                    let label = if more == 0 {
                        app.reminders[0].clone()
                    } else {
                        format!("Ещё {more}   ·   {}", app.reminders[0])
                    };
                    ui.add_sized(
                        [ui.available_width() - 156., 29.],
                        Label::new(RichText::new(label).color(colors.ink)).truncate(),
                    )
                    .on_hover_text(app.reminders.join("\n"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_tool(ui, icon::X, "Закрыть напоминания", colors.muted).clicked()
                        {
                            app.reminders.clear();
                        }
                        if !app.editing()
                            && !app.edit_tags
                            && compact_button(ui, "Задачи").clicked()
                        {
                            app.reminders.clear();
                            app.tasks.reset_filters();
                            app.end_selection();
                            app.navigate(Page::Tasks);
                        }
                    });
                });
            });
    }
    if let Some((msg, until)) = &app.notice {
        let duration = until.saturating_duration_since(Instant::now());
        if duration.is_zero() {
            app.notice = None;
        } else {
            ctx.request_repaint_after(duration);
            TopBottomPanel::bottom("notice")
                .frame(Frame::new().fill(colors.tint).inner_margin(8))
                .show(ctx, |ui| {
                    ui.colored_label(colors.accent, msg);
                });
        }
    }
    list::show(app, ctx);
    match app.page {
        Page::Tasks => tasks::board(app, ctx),
        Page::Gallery => gallery::board(app, ctx),
        Page::Compose => editor::compose(app, ctx),
        _ => editor::detail(app, ctx),
    }
    viewer::show(app, ctx);
    if app.tasks.editing() && app.confirm.is_none() {
        tasks::dialog(app, ctx);
    }
    if app.help {
        // Keep the shortcut list and Close button visible at the 420 pt minimum.
        let compact = ctx.screen_rect().height() < 520.;
        let frame = border(colors)
            .corner_radius(14)
            .inner_margin(if compact { 12 } else { 20 });
        let response = Modal::new(Id::new("help")).frame(frame).show(ctx, |ui| {
            ui.set_width(480.);
            if compact {
                ui.spacing_mut().item_spacing.y = 4.;
            }
            ui.heading("Горячие клавиши");
            ui.add_space(6.);
            Grid::new("shortcuts").spacing([28., if compact { 4. } else { 12. }]).show(ui, |ui| {
                for cmd in COMMANDS {
                    let keys = match (app.hotkeys.get(cmd), app.active_keys.get(cmd)) {
                        (_, Some(key)) => key.to_string(),
                        (Some(_), None) => "Недоступно".into(),
                        _ => "Выключено".into(),
                    };
                    ui.monospace(keys);
                    ui.label(cmd.label());
                    ui.end_row();
                }
                for (keys, action) in [
                    ("Ctrl + N", "Новая запись или задача"),
                    ("Ctrl + E", "Редактировать запись"),
                    ("Ctrl + 0", "Настройки"),
                    ("Ctrl + Enter", "Сохранить"),
                    ("Ctrl + щелчок", "Поставить или снять отметку"),
                    ("Shift + щелчок", "Выделить диапазон"),
                    ("Ctrl + Shift + щелчок", "Добавить диапазон к выбору"),
                    ("Esc", "Отменить выбор или вернуться назад"),
                ] { ui.monospace(keys); ui.label(action); ui.end_row(); }
            });
            ui.add_space(6.);
            ui.label(small("Быстрый захват работает в браузерах, Проводнике и Блокноте. В других программах скопируйте данные сами и вставьте в быструю запись."));
            if primary(ui, "Закрыть").clicked() { app.help = false; }
        });
        if response.should_close() {
            app.help = false;
        }
    }
    if let Some(confirm) = app.confirm.clone() {
        let (title, body, action) = match confirm {
            Confirm::MoveOrMergeTag(plan) => return tag_tree::confirm(app, ctx, plan),
            Confirm::Icon(picker) => return icon_picker::show(app, ctx, picker),
            Confirm::RenameTag { source, name, focus } => return tag_actions::rename(app, ctx, source, name, focus),
            Confirm::DeleteTag(plan) => return tag_actions::delete(app, ctx, plan),
            Confirm::Delete(_, false) => ("Переместить в корзину?", "Записи и вложения можно восстановить в течение 30 дней.", "В корзину"),
            Confirm::Delete(_, true) => ("Удалить навсегда?", "Записи и копии вложений будут удалены без возможности восстановления. Исходные файлы останутся на месте.", "Удалить навсегда"),
            Confirm::DiscardEdit => ("Отменить изменения?", "Правки будут потеряны. Сохранённая запись останется прежней.", "Отменить изменения"),
            Confirm::Clear => ("Очистить черновик?", "Текст и вложения будут убраны из этой записи.", "Очистить"),
            Confirm::Quit => ("Выйти из Stash?", "При выходе все несохранённые черновики будут потеряны.", "Выйти без сохранения"),
        };
        let response = Modal::new(Id::new("confirm")).show(ctx, |ui| {
            ui.set_width(340.);
            ui.heading(title);
            if let Confirm::Delete(ids, _) = &confirm {
                ui.label(small(format!("Выбрано записей — {}", ids.len())));
            }
            ui.label(body);
            ui.horizontal(|ui| {
                if button(
                    ui,
                    if confirm == Confirm::DiscardEdit {
                        "К правкам"
                    } else {
                        "Отмена"
                    },
                )
                .clicked()
                {
                    app.confirm = None;
                }
                if destructive(ui, action).clicked() {
                    app.confirm_action(ctx, confirm);
                }
            });
        });
        if response.should_close() {
            app.confirm = None;
        }
    }
}

// Native corner clipping is applied in desktop.rs at the window's actual DPI.
fn popup_frame(ctx: &Context, colors: Palette) -> Frame {
    // The Win32 region and egui stroke round at slightly different pixel boundaries.
    ctx.layer_painter(LayerId::background())
        .rect_filled(ctx.screen_rect(), 0, colors.line);
    Frame::new()
        .fill(colors.panel)
        .stroke(Stroke::new(1_f32, colors.line))
        .corner_radius(16)
        .inner_margin(Margin::symmetric(18, 12))
}
