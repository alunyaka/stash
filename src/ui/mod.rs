mod editor;
mod finder;
mod list;
mod markdown;
mod quick;
mod settings;
mod suggest;
mod tag_actions;
mod tag_tree;
mod theme;
mod thumbnails;
use crate::app::{App, Confirm, Page};
pub use editor::Previews;
use eframe::egui::*;
use egui_phosphor::regular as icon;
pub use finder::Finder;
pub use quick::{quick_window, Quick};
pub use settings::{settings_window, Settings};
use std::time::Instant;
pub(crate) use suggest::dismiss_suggestions;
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
    let mut bold_faces = fonts.families[&FontFamily::Proportional].clone();
    // Use system UI faces when available, keeping egui's bundled fallbacks.
    if let Some(dir) = std::env::var_os("WINDIR") {
        let folder = std::path::PathBuf::from(dir).join("Fonts");
        for (name, file) in [("regular", "segoeui.ttf"), ("bold", "segoeuib.ttf")] {
            if let Ok(data) = std::fs::read(folder.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), FontData::from_owned(data).into());
                if name == "bold" {
                    bold_faces.insert(0, name.into());
                } else {
                    fonts
                        .families
                        .get_mut(&FontFamily::Proportional)
                        .unwrap()
                        .insert(0, name.into());
                }
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_faces);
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
fn button(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(
        Button::new(text.into())
            .min_size(vec2(0., 34.))
            .corner_radius(8),
    )
}
fn primary(ui: &mut Ui, text: impl Into<String>) -> Response {
    let colors = palette(ui.ctx());
    ui.add(
        Button::new(RichText::new(text).color(colors.on_fill))
            .fill(colors.fill)
            .min_size(vec2(0., 35.))
            .corner_radius(8),
    )
}
fn destructive(ui: &mut Ui, text: &str, colors: Palette) -> Response {
    let ink = if colors.dark {
        colors.panel
    } else {
        Color32::WHITE
    };
    ui.add(
        Button::new(RichText::new(text).color(ink))
            .fill(colors.red)
            .corner_radius(8)
            .min_size(vec2(0., 34.)),
    )
}
fn tool(ui: &mut Ui, glyph: &str, hint: &str, color: Color32) -> Response {
    ui.add(
        Button::new(RichText::new(glyph).size(20.).color(color))
            .frame(false)
            .min_size(vec2(30., 32.)),
    )
    .on_hover_text(hint)
}
fn star(ui: &mut Ui, on: bool) -> Response {
    let colors = palette(ui.ctx());
    if on {
        tool(ui, "★", "Убрать из важных", colors.gold)
    } else {
        tool(ui, icon::STAR, "Отметить важной", colors.muted)
    }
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
    if app.page == Page::Compose {
        editor::compose(app, ctx);
    } else {
        editor::detail(app, ctx);
    }
    if app.help {
        let response = Modal::new(Id::new("help")).show(ctx, |ui| {
            ui.set_width(350.);
            ui.heading("Горячие клавиши");
            ui.add_space(6.);
            Grid::new("shortcuts").spacing([28., 12.]).show(ui, |ui| {
                for (keys, action) in [
                    ("Ctrl + Alt + Space", "Быстрая запись"),
                    ("Ctrl + Alt + C", "Скопировать и сохранить"),
                    ("Ctrl + Alt + F", "Быстрый поиск"),
                    ("Ctrl + N", "Новая запись в библиотеке"),
                    ("Ctrl + E", "Редактировать запись"),
                    ("Ctrl + 0", "Оформление"),
                    ("Ctrl + Enter", "Сохранить"),
                    ("Esc", "Назад или скрыть окно"),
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
            Confirm::RenameTag { source, name, focus } => return tag_actions::rename(app, ctx, source, name, focus),
            Confirm::DeleteTag(plan) => return tag_actions::delete(app, ctx, plan),
            Confirm::Delete => ("Удалить запись?", "Запись и копии вложений будут удалены без возможности восстановления. Исходные файлы останутся на месте.", "Удалить"),
            Confirm::DiscardEdit => ("Отменить изменения?", "Правки будут потеряны. Сохранённая запись останется прежней.", "Отменить изменения"),
            Confirm::Clear => ("Очистить черновик?", "Текст и вложения будут убраны из этой записи.", "Очистить"),
            Confirm::Quit => ("Выйти из Stash?", "При выходе все несохранённые черновики будут потеряны.", "Выйти без сохранения"),
        };
        let response = Modal::new(Id::new("confirm")).show(ctx, |ui| {
            ui.set_width(340.);
            ui.heading(title);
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
                if destructive(ui, action, colors).clicked() {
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

fn keycap(ui: &mut Ui, label: &str, colors: Palette) -> Response {
    ui.add(
        Button::new(RichText::new(label).size(12.).color(colors.muted))
            .stroke(Stroke::new(1_f32, colors.line))
            .fill(colors.list)
            .min_size(vec2(0., 24.))
            .corner_radius(6),
    )
}
