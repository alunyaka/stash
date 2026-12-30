mod inline;
pub(crate) use inline::insert_inline;
pub(super) use inline::{editor, footer, has_footer, name, unplaced, EditorImages, Inline};

use super::*;
use crate::store::{is_image, Attachment};
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

pub(super) fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} МБ", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} КБ", bytes as f64 / 1024.)
    } else {
        format!("{bytes} Б")
    }
}

#[cfg(windows)]
pub(super) fn save_copy(file: &Attachment) -> std::io::Result<()> {
    let Some(path) = rfd::FileDialog::new().set_file_name(&file.name).save_file() else {
        return Ok(());
    };
    if path.exists() && path.canonicalize()? == file.path.canonicalize()? {
        return Err(std::io::Error::other("Выберите другое место для копии"));
    }
    std::fs::copy(&file.path, path).map(|_| ())
}

pub(super) fn reveal(path: &Path) -> std::io::Result<()> {
    // Reveal the containing folder, never execute a saved attachment.
    #[cfg(windows)]
    std::process::Command::new("explorer.exe")
        .arg("/select,")
        .arg(path)
        .spawn()?;
    #[cfg(not(windows))]
    std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn()?;
    Ok(())
}

pub(super) enum Action {
    View,
    Rename,
    Width(Option<u8>),
}

pub(super) fn file_sense() -> Sense {
    if cfg!(windows) {
        Sense::click_and_drag()
    } else {
        Sense::click()
    }
}

pub(super) fn hint(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}\nПеретащите в другое приложение, чтобы скопировать")
    } else {
        name.to_owned()
    }
}

pub(super) fn drag(_response: &Response, _file: &Attachment) {
    #[cfg(windows)]
    if _response.drag_started_by(PointerButton::Primary) {
        _response
            .ctx
            .data_mut(|d| d.insert_temp(Id::new("drag-out"), Some(_file.clone())));
    }
}

#[cfg(windows)]
pub(crate) fn finish_drag(app: &mut App, ctx: &Context) {
    // OLE runs a nested native message loop. Never enter it with an egui lock held.
    let file = ctx.data_mut(|d| {
        d.remove_temp::<Option<Attachment>>(Id::new("drag-out"))
            .flatten()
    });
    if let Some(file) = file {
        ctx.stop_dragging();
        let export = match crate::file_export::Export::prepare(&[file]) {
            Ok(export) => export,
            Err(err) => {
                app.error(err);
                return;
            }
        };
        let path = export.paths[0].clone();
        if let Err(err) = crate::desktop::drag_file(&path) {
            app.error(err);
        }
        // The shell or destination may read the drop after DoDragDrop returns.
        ctx.data_mut(|d| {
            d.insert_temp(Id::new("last-drag"), (path, Instant::now()));
            d.insert_temp(Id::new("drag-files"), std::sync::Arc::new(export));
        });
        ctx.request_repaint();
    }
}

#[cfg(windows)]
pub(crate) fn recent_drag(ctx: &Context) -> Option<PathBuf> {
    ctx.data(|d| d.get_temp::<(PathBuf, Instant)>(Id::new("last-drag")))
        .filter(|(_, at)| at.elapsed().as_secs() < 1)
        .map(|(path, _)| path)
}

fn displayed_size(source: Vec2, width: f32, percent: Option<u8>) -> Vec2 {
    let scale = match percent {
        Some(value) => width * f32::from(value) / 100. / source.x,
        None => (width / source.x).min(400. / source.y).min(1.),
    };
    source * scale
}

fn image(
    ui: &mut Ui,
    file: &Attachment,
    cache: &mut thumbnails::ReaderImages<'_>,
    editable: bool,
    colors: Palette,
    inline: bool,
) -> (Response, Option<Action>) {
    let width = ui.available_width();
    let id = if inline {
        ui.make_persistent_id(("article-image", &file.path))
    } else {
        Id::new(("reader-image", &file.path))
    };
    let pending = ui.data(|d| d.get_temp::<u8>(id.with("resize")));
    let dimensions = Id::new(("picture-dimensions", &file.path));
    let source = ui
        .data(|d| d.get_temp::<Vec2>(dimensions))
        .unwrap_or(vec2(400., 220.));
    let size = displayed_size(source, width, pending.or(file.width_pct));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        match cache.load(ui.ctx(), &file.path) {
            Some(Some(loaded)) => {
                let [w, h] = loaded.pixels;
                let actual = vec2(w as f32, h as f32);
                if source != actual {
                    ui.data_mut(|d| d.insert_temp(dimensions, actual));
                    ui.ctx().request_repaint();
                }
                Image::new(&loaded.texture)
                    .corner_radius(10)
                    .paint_at(ui, rect);
            }
            state => {
                ui.painter().rect_filled(rect, 10, colors.pale);
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    if state.is_none() {
                        icon::IMAGE
                    } else {
                        icon::IMAGE_BROKEN
                    },
                    FontId::proportional(28.),
                    colors.muted,
                );
            }
        }
    }
    image_controls(ui, file, id, rect, width, editable)
}

fn image_controls(
    ui: &mut Ui,
    file: &Attachment,
    id: Id,
    rect: Rect,
    width: f32,
    editable: bool,
) -> (Response, Option<Action>) {
    let response = ui.interact(rect, id, file_sense());
    drag(&response, file);
    if response.clicked() {
        return (response, Some(Action::View));
    }
    let hovered = response.hovered();
    let response = response
        .on_hover_cursor(CursorIcon::ZoomIn)
        .on_hover_text(hint("Открыть изображение · Правый клик — действия"));
    if editable {
        let colors = palette(ui.ctx());
        let resize = id.with("resize");
        let pending = ui.data(|d| d.get_temp::<u8>(resize));
        let corner = Rect::from_center_size(rect.right_bottom() - vec2(12., 12.), Vec2::splat(24.));
        let grip = ui
            .interact(corner, resize, Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeNwSe);
        if hovered || grip.hovered() || grip.dragged() {
            let p = ui.painter();
            p.circle_filled(corner.center(), 10., colors.panel);
            p.text(
                corner.center(),
                Align2::CENTER_CENTER,
                icon::RESIZE,
                FontId::proportional(15.),
                colors.accent,
            );
        }
        if grip.dragged_by(PointerButton::Primary) {
            if let Some(pos) = grip.interact_pointer_pos() {
                let pct = (((pos.x + 12. - rect.left()) / width) * 100.)
                    .round()
                    .clamp(15., 100.) as u8;
                ui.data_mut(|d| d.insert_temp(resize, pct));
                ui.ctx().request_repaint();
            }
        } else if grip.drag_stopped() {
            let value = ui.data_mut(|d| d.remove_temp::<u8>(resize));
            if value.is_some() {
                return (response, Some(Action::Width(value)));
            }
        }
        if let Some(value) = pending.filter(|_| grip.dragged()) {
            let label = Rect::from_center_size(corner.center() - vec2(28., 26.), vec2(52., 24.));
            ui.painter().rect_filled(label, 8, colors.panel);
            ui.painter().text(
                label.center(),
                Align2::CENTER_CENTER,
                format!("{value} %"),
                bold_font(13.),
                colors.ink,
            );
        }
        grip.on_hover_text("Потяните за угол, чтобы изменить ширину");
    }
    (response, None)
}

fn widths(ui: &mut Ui, file: &Attachment) -> Option<Action> {
    for (pct, name) in [
        (None, "Авто"),
        (Some(25), "25 %"),
        (Some(50), "50 %"),
        (Some(75), "75 %"),
        (Some(100), "100 %"),
    ] {
        if ui.selectable_label(file.width_pct == pct, name).clicked() {
            return Some(Action::Width(pct));
        }
    }
    None
}

fn size_menu(ui: &mut Ui, file: &Attachment, c: Palette) -> Option<Action> {
    let button = tool(ui, icon::RESIZE, "Ширина в записи", c.muted);
    let id = button.id.with("width");
    if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let mut result = None;
    popup_below_widget(ui, id, &button, PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(130.);
        ui.label(small("Ширина в записи").color(c.muted));
        result = widths(ui, file);
    });
    result
}

/// Article illustrations use the same local thumbnail, drag handle and viewer.
/// Keep file-management controls out of the running article text.
pub(super) fn illustration(
    ui: &mut Ui,
    file: &Attachment,
    cache: &mut thumbnails::ReaderImages<'_>,
    editable: bool,
    c: Palette,
    extra: impl FnOnce(&mut Ui),
) -> std::io::Result<Option<Action>> {
    let (response, action) = image(ui, file, cache, editable, c, true);
    Ok(image_menu(&response, file, editable, true, extra)?.or(action))
}

fn image_menu(
    response: &Response,
    file: &Attachment,
    editable: bool,
    can_rename: bool,
    extra: impl FnOnce(&mut Ui),
) -> std::io::Result<Option<Action>> {
    let mut action = None;
    let mut result = Ok(());
    response.context_menu(|ui| {
        let c = palette(ui.ctx());
        ui.set_max_width(320.);
        ui.add(
            Label::new(small(format!("{} · {}", file.name, size(file.size))).color(c.muted))
                .truncate(),
        );
        ui.separator();
        if ui.button("Открыть изображение").clicked() {
            action = Some(Action::View);
            ui.close_menu();
        }
        if editable {
            ui.menu_button("Ширина в записи", |ui| {
                if let Some(width) = widths(ui, file) {
                    action = Some(width);
                    ui.close_menu();
                }
            });
            if can_rename && ui.button("Переименовать файл").clicked() {
                action = Some(Action::Rename);
                ui.close_menu();
            }
        }
        #[cfg(windows)]
        if ui.button("Сохранить копию как…").clicked() {
            result = save_copy(file);
            ui.close_menu();
        }
        if ui.button("Показать в папке").clicked() {
            result = reveal(&file.path);
            ui.close_menu();
        }
        extra(ui);
    });
    result.map(|()| action)
}

pub(super) fn show(
    ui: &mut Ui,
    file: &Attachment,
    cache: &mut thumbnails::ReaderImages<'_>,
    editable: bool,
    c: Palette,
    extra: impl FnOnce(&mut Ui),
) -> std::io::Result<Option<Action>> {
    let photo = is_image(&file.name);
    let mut action = if photo {
        let (response, clicked) = image(ui, file, cache, editable, c, false);
        image_menu(&response, file, editable, true, extra)?.or(clicked)
    } else {
        None
    };
    let mut result = Ok(());
    let frame = if photo {
        Frame::new()
    } else {
        Frame::new()
            .fill(theme::mix(c.panel, c.ink, 4))
            .stroke(Stroke::new(1_f32, theme::mix(c.panel, c.ink, 9)))
            .inner_margin(Margin::symmetric(14, 10))
            .corner_radius(11)
    };
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let buttons = 1 + usize::from(cfg!(windows)) + usize::from(photo && editable);
            let width = (ui.available_width() - buttons as f32 * 36.).max(8.);
            let (name, response) = ui.allocate_exact_size(vec2(width, 52.), file_sense());
            let fg = if response.hovered() {
                c.accent
            } else {
                c.muted
            };
            controls::glyph(
                ui.painter(),
                name.left_center() + vec2(18., 0.),
                if photo { icon::IMAGE } else { icon::FILE_TEXT },
                22.,
                fg,
            );
            if width > 52. {
                let first = name.left_top() + vec2(45., 3.);
                list::line(
                    ui.painter(),
                    Rect::from_min_max(first, pos2(name.right(), name.center().y)),
                    &file.name,
                    FontId::proportional(16.),
                    if response.hovered() { c.accent } else { c.ink },
                );
                ui.painter().text(
                    pos2(first.x, name.bottom() - 4.),
                    Align2::LEFT_BOTTOM,
                    size(file.size),
                    FontId::proportional(13.),
                    c.muted,
                );
            }
            drag(&response, file);
            if photo && response.clicked() {
                action = Some(Action::View);
            }
            response
                .on_hover_cursor(if cfg!(windows) {
                    CursorIcon::Grab
                } else if photo {
                    CursorIcon::ZoomIn
                } else {
                    CursorIcon::Default
                })
                .on_hover_text(hint(&file.name));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = tool(ui, icon::DOTS_THREE, "Действия с файлом", c.muted);
                let id = more.id.with("file-actions");
                if more.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(id));
                }
                let side = if more.rect.center().y > ui.ctx().screen_rect().center().y {
                    AboveOrBelow::Above
                } else {
                    AboveOrBelow::Below
                };
                popup_above_or_below_widget(
                    ui,
                    id,
                    &more,
                    side,
                    PopupCloseBehavior::CloseOnClick,
                    |ui| {
                        ui.set_width(190.);
                        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                            if ui.selectable_label(false, "Показать в папке").clicked()
                            {
                                result = reveal(&file.path);
                            }
                            if editable
                                && ui.selectable_label(false, "Переименовать файл").clicked()
                            {
                                action = Some(Action::Rename);
                            }
                        });
                    },
                );
                #[cfg(windows)]
                if tool(ui, icon::ARROW_LINE_DOWN, "Сохранить копию как…", c.muted).clicked()
                {
                    result = save_copy(file);
                }
                if photo && editable {
                    if let Some(resize) = size_menu(ui, file, c) {
                        action = Some(resize);
                    }
                }
            });
        });
    });
    result.map(|()| action)
}
