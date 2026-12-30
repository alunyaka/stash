#[cfg(windows)]
pub(crate) mod cleartype;
pub(crate) mod commands;
mod controls;
mod editor;
pub(crate) mod embedded;
mod export;
mod files;
mod finder;
mod font_catalog;
pub(crate) mod fonts;
pub(crate) mod fragments;
mod gallery;
pub(crate) mod transforms;
pub(crate) use files::{FileTags, Files};
mod file_rename;
pub(crate) use file_rename::FileRename;
pub(crate) mod versions;
mod viewer;
pub(crate) use gallery::Gallery;
pub(crate) use viewer::Viewer;
pub(crate) mod article;
mod attachment;
#[cfg(windows)]
pub(crate) use attachment::{finish_drag, recent_drag};
mod backups;
mod icon_catalog;
mod icon_picker;
pub(crate) mod links;
mod list;
pub(crate) use list::RowLayout;
mod markdown;
mod note_syntax;
mod quick;
pub(crate) mod search;
mod settings;
pub(crate) mod sources;
mod suggest;
pub(crate) mod tabs;
mod tag_actions;
mod tag_icons;
pub(crate) mod tag_overview;
mod tag_svg;
mod tag_tree;
pub(crate) use tag_tree::{tag_rows, TagRow};
pub(crate) mod planner;
mod task_date;
pub(crate) mod task_input;
mod task_links;
mod task_repeat;
mod tasks;
pub(crate) mod templates;
mod theme;
mod thumbnails;
mod triage;
use crate::app::{App, Confirm, Page};
use controls::*;
pub(crate) use editor::task_view::reset_after_conversion;
pub use editor::Previews;
use eframe::egui::*;
use egui_phosphor::regular as icon;
pub use finder::Finder;
pub(crate) use finder::FinderChoice;
#[cfg(windows)]
pub(crate) use finder::EXPANDED as FINDER_HEIGHT;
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

#[cfg(test)]
pub fn setup(ctx: &Context) {
    setup_with_fonts(ctx, &Default::default());
}

pub(crate) fn setup_with_fonts(ctx: &Context, prefs: &stash::typography::Fonts) {
    fonts::setup(ctx, prefs);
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
    links::install(ctx, app.links.clone());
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
    if app.focus_mode {
        TopBottomPanel::top("focus_exit")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(colors.panel)
                    .inner_margin(Margin::symmetric(14, 3)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if compact_button(ui, format!("{}  Вернуть панели  ·  F11", icon::SIDEBAR))
                        .clicked()
                    {
                        app.toggle_focus();
                    }
                    if small_tool(ui, icon::COMMAND, "Команды · Ctrl+K", colors.muted).clicked()
                    {
                        app.commands(ctx);
                    }
                });
            });
    } else {
        list::show(app, ctx);

        tabs::bar(app, ctx);
        links::trail(app, ctx);
        triage::bar(app, ctx);
    }
    fragments::begin(app, ctx);
    embedded::begin(app, ctx);
    match app.page {
        Page::Tag | Page::Search => {
            CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(colors.panel)
                        .inner_margin(Margin::symmetric(24, 18)),
                )
                .show(ctx, |ui| {
                    if app.moving() {
                        return;
                    }
                    if app.page == Page::Search {
                        search::show(app, ui);
                    } else {
                        tag_overview::show(app, ui);
                    }
                });
        }
        Page::Tasks => tasks::board(app, ctx),
        Page::Gallery => gallery::board(app, ctx),
        Page::Files => files::board(app, ctx),
        Page::Compose => editor::compose(app, ctx),
        _ => editor::detail(app, ctx),
    }
    embedded::process(app, ctx);
    planner::modal(app, ctx);
    tasks::properties::finish(ctx);
    fragments::show(app, ctx);
    viewer::show(app, ctx);
    versions::show(app, ctx);
    files::tools::show(app, ctx);
    links::process(app, ctx);
    templates::show(app, ctx);
    commands::show(app, ctx);
    triage::dialog(app, ctx);
    sources::dialog(app, ctx);
    article::show(app, ctx);
    transforms::show(app, ctx);
    if app.tasks.editing() && app.confirm.is_none() {
        tasks::dialog(app, ctx);
    }
    if let Some(confirm) = app.confirm.clone() {
        let (title, body, action) = match confirm {
            Confirm::MoveOrMergeTag(plan) => return tag_tree::confirm(app, ctx, plan),
            Confirm::Icon(picker) => return icon_picker::show(app, ctx, picker),
            Confirm::RenameFile(rename) => return rename.show(app, ctx),
            Confirm::FileTags(tags) => return tags.show(app, ctx),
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
