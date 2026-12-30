use super::*;
use crate::store::GalleryItem;
use std::sync::Arc;

pub(super) const PAGE: usize = 240;

pub(crate) struct Gallery {
    pub items: Arc<[GalleryItem]>,
    pub archive: bool,
    pub dirty: bool,
    pub query: String,
    pub limit: usize,
    pub more: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            items: Arc::default(),
            archive: false,
            dirty: true,
            query: String::new(),
            limit: PAGE,
            more: false,
        }
    }
}

pub(super) fn board(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let mut parent = None;
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(24, 18)),
        )
        .show(ctx, |ui| {
            let mut reset = app.focus && app.gallery.items.is_empty();
            ui.horizontal(|ui| {
                if tool(ui, icon::ARROW_LEFT, "К списку файлов", c.muted).clicked() {
                    app.open_files();
                }
                ui.label(bold("Галерея", 24.).color(c.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (title, archive) in [("Архив", true), ("Записи", false)] {
                        let current = app.gallery.archive == archive;
                        if tab_button(ui, title, current).clicked() && !current {
                            app.gallery.archive = archive;
                            reset = true;
                        }
                    }
                });
            });
            if app.page != Page::Gallery {
                return;
            }
            ui.add_space(10.);
            Frame::new()
                .fill(c.pale)
                .corner_radius(11)
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(icon::MAGNIFYING_GLASS)
                                .size(19.)
                                .color(c.muted),
                        );
                        let search = ui.add_sized(
                            [ui.available_width() - 32., 23.],
                            TextEdit::singleline(&mut app.gallery.query)
                                .id(Id::new("gallery-search"))
                                .frame(false)
                                .hint_text("Поиск по записям, файлам, тексту на снимках и #тегам"),
                        );
                        reset |= search.changed();
                        if !app.gallery.query.is_empty()
                            && small_tool(ui, icon::X, "Очистить поиск", c.muted).clicked()
                        {
                            app.gallery.query.clear();
                            app.focus = true;
                            reset = true;
                        }
                        if std::mem::take(&mut app.focus) {
                            search.request_focus();
                        }
                    });
                });
            if reset {
                app.gallery.limit = PAGE;
                app.gallery.dirty = true;
            }
            app.refresh_gallery();
            ui.add_space(17.);
            if app.gallery.items.is_empty() {
                ui.add_space(ui.available_height() * 0.29);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icon::IMAGES_SQUARE).size(48.).color(c.muted));
                    let (title, hint) = if !app.gallery.query.trim().is_empty() {
                        ("Изображения не найдены", "Попробуйте другой запрос или тег")
                    } else if app.gallery.archive {
                        (
                            "В архиве нет изображений",
                            "Здесь появятся картинки из архивных записей",
                        )
                    } else {
                        (
                            "Пока нет изображений",
                            "Вставьте скриншот или добавьте картинку в запись",
                        )
                    };
                    ui.label(bold(title, 18.).color(c.ink));
                    ui.label(small(hint).color(c.muted));
                });
                return;
            }
            let gap = 16.;
            let width = ui.available_width();
            let cols = ((width + gap) / 206.).floor().clamp(2., 8.) as usize;
            let tile_w = (width + gap) / cols as f32 - gap;
            let tile_h = (tile_w * 0.66).clamp(96., 216.);
            let mut area = ScrollArea::vertical()
                .id_salt("gallery-grid")
                .auto_shrink([false, false]);
            if reset {
                area = area.vertical_scroll_offset(0.);
            }
            ui.spacing_mut().item_spacing.y = gap;
            let rows = app.gallery.items.len().div_ceil(cols);
            area.show_rows(ui, tile_h + 46., rows, |ui, range| {
                if range.end == rows && app.gallery.more {
                    app.gallery.limit += PAGE;
                    app.gallery.dirty = true;
                    ctx.request_repaint();
                }
                for row in range {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for n in row * cols..((row + 1) * cols).min(app.gallery.items.len()) {
                            let item = &app.gallery.items[n];
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(tile_w, tile_h + 46.), Sense::hover());
                            let image = Rect::from_min_size(rect.min, vec2(tile_w, tile_h));
                            let id = Id::new(("tile", &item.file.path));
                            let response = ui.interact(image, id, attachment::file_sense());
                            attachment::drag(&response, &item.file);
                            if response.clicked() {
                                app.viewer =
                                    Some(Viewer::new(ctx, app.gallery.items.clone(), n, true));
                            }
                            let t = ctx.animate_bool_with_time(
                                id.with("hover"),
                                response.hovered(),
                                0.12,
                            );
                            response
                                .on_hover_cursor(CursorIcon::ZoomIn)
                                .on_hover_text(attachment::hint(&item.file.name));
                            let p = ui.painter();
                            p.rect_filled(image, 11, c.pale);
                            match app.thumbnails.load(ctx, &item.file.path) {
                                Some(Some(loaded)) => {
                                    let tex = &loaded.texture;
                                    let ratio = image.aspect_ratio() / tex.aspect_ratio();
                                    // Panoramas and tall screenshots would lose most of the image to a crop.
                                    if (0.5..=2.).contains(&ratio) {
                                        let uv = Rect::from_center_size(
                                            pos2(0.5, 0.5),
                                            vec2(ratio.min(1.), ratio.recip().min(1.))
                                                / (1. + 0.035 * t),
                                        );
                                        Image::new(tex)
                                            .uv(uv)
                                            .corner_radius(11)
                                            .paint_at(ui, image);
                                    } else {
                                        let size = image.size()
                                            * vec2(ratio.recip().min(1.), ratio.min(1.));
                                        Image::new(tex).corner_radius(5).paint_at(
                                            ui,
                                            Rect::from_center_size(image.center(), size),
                                        );
                                    }
                                }
                                missing => {
                                    p.text(
                                        image.center(),
                                        Align2::CENTER_CENTER,
                                        if missing.is_some() {
                                            icon::IMAGE_BROKEN
                                        } else {
                                            icon::IMAGE
                                        },
                                        FontId::proportional(28.),
                                        c.muted,
                                    );
                                }
                            }
                            p.rect_stroke(
                                image,
                                11,
                                Stroke::new(
                                    1. + t,
                                    theme::mix(c.line, c.accent, (t * 100.) as u32),
                                ),
                                StrokeKind::Inside,
                            );
                            let caption =
                                Rect::from_min_max(image.left_bottom() + vec2(0., 4.), rect.max);
                            let go = ui
                                .interact(caption, id.with("parent"), Sense::click())
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Открыть запись");
                            let color = if go.hovered() { c.accent } else { c.ink };
                            let title = if item.title.is_empty() {
                                &item.file.name
                            } else {
                                &item.title
                            };
                            let line = Rect::from_min_size(caption.min, vec2(tile_w - 26., 21.));
                            list::line(p, line, title, bold_font(14.), color);
                            list::line(
                                p,
                                line.translate(vec2(0., 19.)),
                                &list::date(item.created_at),
                                FontId::proportional(12.),
                                c.muted,
                            );
                            p.text(
                                caption.right_center() - vec2(10., 0.),
                                Align2::CENTER_CENTER,
                                icon::ARROW_UP_RIGHT,
                                FontId::proportional(17.),
                                if go.hovered() { c.accent } else { c.muted },
                            );
                            if go.clicked() {
                                parent = Some(item.entry_id);
                            }
                        }
                    });
                }
            });
        });
    if let Some(id) = parent {
        app.open_parent_note(id, app.gallery.archive);
    }
}
