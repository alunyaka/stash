use super::*;
use crate::store::{Attachment, Incoming};
use std::{collections::HashMap, io::Cursor, path::Path};

pub type Previews = HashMap<usize, Option<TextureHandle>>;

pub fn is_image(name: &str) -> bool {
    matches!(
        name.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg"
    )
}

fn preview(ctx: &Context, source: &Incoming, size: u32) -> Option<TextureHandle> {
    let mut reader = match source {
        Incoming::File(path) => {
            if path.metadata().ok()?.len() > 32 * 1024 * 1024 {
                return None;
            }
            image::ImageReader::new(Cursor::new(std::fs::read(path).ok()?))
        }
        Incoming::Png(data) => image::ImageReader::new(Cursor::new(data.clone())),
    }
    .with_guessed_format()
    .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(10_000);
    limits.max_image_height = Some(10_000);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let size = size.min(image.width().max(image.height()));
    let image = image.thumbnail(size, size).into_rgba8();
    let dims = [image.width() as usize, image.height() as usize];
    Some(ctx.load_texture(
        "preview",
        ColorImage::from_rgba_unmultiplied(dims, image.as_raw()),
        TextureOptions::LINEAR,
    ))
}

fn tag_field(ui: &mut Ui, id: Id, buffer: &mut String, width: f32) -> Response {
    ui.label(RichText::new(icon::TAG).size(19.).color(MUTED));
    ui.add_sized(
        [width, 30.],
        TextEdit::singleline(buffer)
            .id(id)
            .frame(false)
            .hint_text("Теги через пробел")
            .font(FontId::proportional(14.)),
    )
}

pub fn compose(app: &mut App, ctx: &Context) {
    // Dispatch after the editor so a paste and save in one frame never lose text.
    let mut save = app.confirm.is_none()
        && !app.help
        && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
    TopBottomPanel::top("composer")
        .frame(toolbar())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if tool(ui, icon::ARROW_LEFT, "Назад, оставить черновик", MUTED).clicked()
                {
                    app.quick = false;
                    app.navigate(Page::List);
                }
                ui.label(RichText::new("Новая запись").strong().size(20.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if star(ui, app.draft.starred).clicked() {
                        app.draft.starred = !app.draft.starred;
                    }
                    if app.has_draft()
                        && tool(ui, icon::TRASH, "Очистить черновик", MUTED).clicked()
                    {
                        app.confirm = Some(Confirm::Clear);
                    }
                });
            });
        });
    TopBottomPanel::bottom("compose_actions")
        .frame(toolbar())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                #[cfg(windows)]
                {
                    if button(ui, format!("{}  Файлы", icon::PAPERCLIP)).clicked() {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            app.attach(files.into_iter().map(Incoming::File).collect());
                        }
                    }
                    if tool(ui, icon::CLIPBOARD, "Вставить из буфера обмена", MUTED).clicked()
                    {
                        match crate::capture::paste_files_or_image() {
                            Ok(files) if files.is_empty() => {
                                app.focus = true;
                                ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                            }
                            Ok(files) => app.attach(files),
                            Err(e) => app.error(e),
                        }
                    }
                }
                #[cfg(not(windows))]
                ui.label(small("Перетащите файлы сюда"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let valid = !app.draft.body.trim().is_empty() || !app.draft.files.is_empty();
                    if ui
                        .add_enabled_ui(valid, |ui| primary(ui, "Сохранить"))
                        .inner
                        .clicked()
                    {
                        save = true;
                    }
                    ui.label(small("Ctrl + Enter"));
                });
            });
        });
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(WHITE)
                .inner_margin(Margin::symmetric(20, 6)),
        )
        .show(ctx, |ui| {
            let height = ui.available_height();
            border().show(ui, |ui| {
                ui.set_min_height(height - 27.);
                let files_height = if app.draft.files.is_empty() {
                    0.
                } else {
                    (height * 0.32).min(134.)
                };
                let text_height = (height - files_height - 96.).max(60.);
                ScrollArea::vertical()
                    .id_salt("text")
                    .max_height(text_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let response = ui.add_sized(
                            [ui.available_width(), text_height],
                            TextEdit::multiline(&mut app.draft.body)
                                .id(Id::new("draft"))
                                .font(TextStyle::Monospace)
                                .frame(false)
                                .desired_rows(3)
                                .hint_text("Введите текст или вставьте скриншот, код, файлы…")
                                .desired_width(f32::INFINITY),
                        );
                        if app.focus && app.page == Page::Compose {
                            response.request_focus();
                            app.focus = false;
                        }
                    });
                if files_height > 0. {
                    ScrollArea::vertical()
                        .id_salt("incoming")
                        .max_height(files_height)
                        .show(ui, |ui| {
                            let mut remove = None;
                            for (i, file) in app.draft.files.iter().enumerate() {
                                let name = match file {
                                    Incoming::File(p) => p
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned(),
                                    Incoming::Png(_) => format!("Снимок-{}.png", i + 1),
                                };
                                Frame::new()
                                    .fill(PALE)
                                    .corner_radius(8)
                                    .inner_margin(6)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let img = if is_image(&name) && i < 12 {
                                                app.previews
                                                    .entry(i)
                                                    .or_insert_with(|| preview(ctx, file, 96))
                                                    .as_ref()
                                            } else {
                                                None
                                            };
                                            if let Some(texture) = img {
                                                ui.image((
                                                    texture.id(),
                                                    texture.size_vec2()
                                                        * (42. / texture.size_vec2().max_elem()),
                                                ));
                                            } else {
                                                ui.label(
                                                    RichText::new(icon::FILE)
                                                        .size(20.)
                                                        .color(ACCENT),
                                                );
                                            }
                                            file_label(ui, &name, 62.);
                                            if tool(ui, icon::X, "Убрать вложение", MUTED).clicked()
                                            {
                                                remove = Some(i);
                                            }
                                        });
                                    });
                            }
                            if let Some(index) = remove {
                                app.draft.files.remove(index);
                                app.previews.clear();
                            }
                        });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    tag_field(
                        ui,
                        Id::new("draft_tags"),
                        &mut app.draft_tags,
                        ui.available_width() - 38.,
                    );
                });
            });
        });
    if save && app.page == Page::Compose {
        app.save(ctx);
        ctx.request_repaint();
    }
}

fn file_label(ui: &mut Ui, name: &str, space_for_actions: f32) {
    let size = vec2(ui.available_width() - space_for_actions, 32.);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(size.x);
        ui.add(Label::new(name).truncate());
    });
}

fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} МБ", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} КБ", bytes as f64 / 1024.)
    } else {
        format!("{bytes} Б")
    }
}

fn attachment(
    ui: &mut Ui,
    i: usize,
    file: &Attachment,
    previews: &mut Previews,
) -> std::io::Result<()> {
    let mut result = Ok(());
    Frame::new()
        .fill(PALE)
        .inner_margin(10)
        .corner_radius(9)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::PAPERCLIP).size(18.).color(ACCENT));
                file_label(ui, &file.name, 194.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    #[cfg(windows)]
                    if tool(ui, icon::ARROW_LINE_DOWN, "Сохранить копию как…", ACCENT).clicked()
                    {
                        if let Some(path) =
                            rfd::FileDialog::new().set_file_name(&file.name).save_file()
                        {
                            result = std::fs::copy(&file.path, path).map(|_| ());
                        }
                    }
                    if tool(ui, icon::FOLDER_OPEN, "Показать в папке", MUTED).clicked()
                    {
                        result = reveal(&file.path);
                    }
                    ui.label(small(size(file.size)));
                });
            });
            if is_image(&file.name) && i < 8 {
                let preview = previews
                    .entry(i)
                    .or_insert_with(|| preview(ui.ctx(), &Incoming::File(file.path.clone()), 1024));
                if let Some(img) = preview {
                    ui.add(
                        Image::new(&*img)
                            .max_width(ui.available_width())
                            .max_height(360.)
                            .maintain_aspect_ratio(true),
                    );
                }
            }
        });
    result
}

fn reveal(path: &Path) -> std::io::Result<()> {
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

pub fn detail(app: &mut App, ctx: &Context) {
    let index = app.selected;
    let entry = &app.rows[index];
    let date = list::date(entry.created_at);
    let starred = entry.starred;
    TopBottomPanel::top("detail_head")
        .frame(toolbar())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if tool(ui, icon::ARROW_LEFT, "К записям", MUTED).clicked() {
                    app.back(ctx);
                }
                ui.label(RichText::new(date).strong().size(17.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if star(ui, starred).clicked() {
                        app.star(index);
                    }
                    if tool(ui, icon::TRASH, "Удалить запись", MUTED).clicked() {
                        app.confirm = Some(Confirm::Delete);
                    }
                    if button(ui, format!("{}  Копировать", icon::COPY)).clicked() {
                        app.copy_selected(ctx);
                    }
                });
            });
        });
    if app.page != Page::Detail {
        return;
    }
    TopBottomPanel::bottom("detail_tags")
        .frame(toolbar())
        .show(ctx, |ui| {
            border()
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let response = tag_field(
                            ui,
                            Id::new(("entry_tags", app.rows[index].id)),
                            &mut app.detail_tags,
                            ui.available_width() - 190.,
                        );
                        if ui
                            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                                button(ui, "Применить теги")
                            })
                            .inner
                            .clicked()
                            || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            app.update_tags();
                        }
                    });
                });
        });
    if app.page != Page::Detail {
        return;
    }
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(WHITE)
                .inner_margin(Margin::symmetric(20, 6)),
        )
        .show(ctx, |ui| {
            let entry = &app.rows[app.selected];
            let mut error = None;
            ScrollArea::vertical()
                .id_salt(("detail", entry.id))
                .show(ui, |ui| {
                    if !entry.body.is_empty() {
                        border().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                Label::new(RichText::new(&entry.body).monospace())
                                    .selectable(true)
                                    .wrap(),
                            );
                        });
                    }
                    for (i, file) in entry.files.iter().enumerate() {
                        if let Err(err) = attachment(ui, i, file, &mut app.previews) {
                            error = Some(err);
                        }
                    }
                });
            if let Some(err) = error {
                app.error(err);
            }
        });
}
