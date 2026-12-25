use super::*;
use crate::store::Entry;
use chrono::{DateTime, Local};

pub fn date(ts: i64) -> String {
    let Some(time) = DateTime::from_timestamp(ts, 0).map(|t| t.with_timezone(&Local)) else {
        return String::new();
    };
    let today = Local::now().date_naive();
    if time.date_naive() == today {
        time.format("Сегодня, %H:%M").to_string()
    } else if today.pred_opt() == Some(time.date_naive()) {
        time.format("Вчера, %H:%M").to_string()
    } else {
        time.format("%d.%m.%Y").to_string()
    }
}

fn nav(ui: &mut Ui, glyph: &str, title: &str, count: usize, on: bool, narrow: bool) -> bool {
    let colors = palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::click());
    let p = ui.painter();
    if on || response.hovered() {
        p.rect_filled(
            rect,
            7,
            if on {
                colors.rail_active
            } else {
                colors.rail_hover
            },
        );
    }
    let icon_pos = if narrow {
        rect.center()
    } else {
        rect.left_center() + vec2(19., 0.)
    };
    p.text(
        icon_pos,
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(19.),
        if on {
            colors.rail_accent
        } else {
            colors.rail_text
        },
    );
    if !narrow {
        let area = Rect::from_min_max(rect.min + vec2(37., 0.), rect.max - vec2(39., 0.));
        p.with_clip_rect(area.intersect(p.clip_rect())).text(
            area.left_center(),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(14.5),
            if on {
                colors.rail_title
            } else {
                colors.rail_text
            },
        );
        p.text(
            rect.right_center() - vec2(10., 0.),
            Align2::RIGHT_CENTER,
            count,
            FontId::proportional(12.),
            colors.rail_muted,
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(title)
        .clicked()
}

fn sidebar(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool) {
    let colors = palette(ui.ctx());
    ui.spacing_mut().item_spacing.y = 4.;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::click());
    let p = ui.painter();
    let center = if narrow {
        r.center()
    } else {
        r.left_center() + vec2(19., 0.)
    };
    p.text(
        center,
        Align2::CENTER_CENTER,
        icon::STACK,
        FontId::proportional(28.),
        colors.rail_accent,
    );
    if !narrow {
        p.text(
            r.left_center() + vec2(40., 0.),
            Align2::LEFT_CENTER,
            "Stash",
            bold_font(21.),
            colors.rail_title,
        );
        p.text(
            r.right_center() - vec2(9., 0.),
            Align2::RIGHT_CENTER,
            icon::SIDEBAR,
            FontId::proportional(18.),
            colors.rail_muted,
        );
    }
    if can_expand
        && resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Показать или скрыть теги")
            .clicked()
    {
        app.collapsed = !app.collapsed;
    }
    ui.add_space(10.);
    let is_tag = app.query.starts_with('#');
    let all = nav(
        ui,
        icon::NOTEBOOK,
        "Все записи",
        app.catalog.count,
        !app.starred_only && !is_tag,
        narrow,
    );
    let fav = nav(
        ui,
        icon::STAR,
        "Важные",
        app.catalog.starred,
        app.starred_only && !is_tag,
        narrow,
    );
    if all || fav {
        app.query.clear();
        app.starred_only = fav;
        app.filter_changed();
    }
    if !narrow {
        ui.add_space(22.);
        ui.horizontal(|ui| {
            ui.add_space(3.);
            ui.label(RichText::new("ТЕГИ").size(11.5).color(colors.rail_muted));
        });
        let mut tag = None;
        ScrollArea::vertical()
            .id_salt("tags")
            .max_height((ui.available_height() - 92.).max(20.))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if app.catalog.tags.is_empty() {
                    ui.add_space(4.);
                    Frame::new().inner_margin(9).show(ui, |ui| {
                        ui.label(
                            RichText::new("Теги появятся здесь, когда вы добавите их к записи.")
                                .size(13.)
                                .color(colors.rail_muted),
                        );
                    });
                }
                tag = tag_tree(app, ui, colors);
            });
        if let Some(query) = tag {
            app.toggle_tag(query);
        }
    }
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        if sidebar_action(ui, icon::KEYBOARD, "Горячие клавиши", narrow) {
            app.help = true;
        }
        if sidebar_action(ui, icon::GEAR, "Настройки", narrow) {
            app.open_settings();
        }
    });
}

// Tags are in depth-first order. Only descendants of an expanded
// branch need rows, but the full path stays available for searches.
fn tag_tree(app: &mut App, ui: &mut Ui, colors: Palette) -> Option<String> {
    let mut tag = None;
    let mut hidden_under = None;
    let current = app.query.trim().to_lowercase();
    for (index, (name, count)) in app.catalog.tags.iter().enumerate() {
        let depth = name.matches('/').take(stash::tags::MAX_DEPTH - 1).count();
        if hidden_under.is_some_and(|level| depth > level) {
            continue;
        }
        let path = name.to_lowercase();
        let parent = app.catalog.has_children(index);
        let expanded = app.expanded_tags.contains(&path);
        hidden_under = (parent && !expanded).then_some(depth);
        let selected = current.strip_prefix('#') == Some(&path);
        let indent = depth.min(5) as f32 * 13.;
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
        if !ui.is_rect_visible(area) {
            continue;
        }
        let mut label = area;
        let mut glyph = icon::HASH;
        if parent {
            label.min.x += indent + 32.;
            let arrow = ui
                .interact(
                    Rect::from_min_max(area.min, label.left_bottom()),
                    Id::new(("expand-tag", name)),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(if expanded {
                    "Свернуть"
                } else {
                    "Раскрыть"
                });
            glyph = if expanded {
                icon::CARET_DOWN
            } else {
                icon::CARET_RIGHT
            };
            if arrow.clicked() && !app.expanded_tags.remove(&path) {
                app.expanded_tags.insert(path);
            }
        }
        let row = ui
            .interact(label, Id::new(("filter-tag", name)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("#{name}"));
        if row.clicked() {
            tag = Some(format!("#{name}"));
        }
        let p = ui.painter();
        if selected || ui.rect_contains_pointer(area) {
            p.rect_filled(
                area,
                7,
                if selected {
                    colors.rail_active
                } else {
                    colors.rail_hover
                },
            );
        }
        p.text(
            area.left_center() + vec2(indent + 18., 0.),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(if parent { 15. } else { 17. }),
            if selected {
                colors.rail_accent
            } else {
                colors.rail_muted
            },
        );
        let leaf = name
            .splitn(stash::tags::MAX_DEPTH, '/')
            .nth(depth)
            .filter(|leaf| !leaf.is_empty())
            .unwrap_or(name);
        line(
            p,
            Rect::from_min_max(area.min + vec2(indent + 35., 0.), area.max - vec2(32., 0.)),
            leaf,
            FontId::proportional(14.5),
            if selected {
                colors.rail_title
            } else {
                colors.rail_text
            },
        );
        p.text(
            area.right_center() - vec2(10., 0.),
            Align2::RIGHT_CENTER,
            count,
            FontId::proportional(12.),
            colors.rail_muted,
        );
    }
    tag
}

fn sidebar_action(ui: &mut Ui, glyph: &str, title: &str, narrow: bool) -> bool {
    let colors = palette(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 7, colors.rail_hover);
    }
    let center = if narrow {
        r.center()
    } else {
        r.left_center() + vec2(19., 0.)
    };
    p.text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(21.),
        colors.rail_text,
    );
    if !narrow {
        p.text(
            r.left_center() + vec2(37., 0.),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(13.),
            colors.rail_text,
        );
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(title)
        .clicked()
}

pub fn show(app: &mut App, ctx: &Context) {
    let colors = palette(ctx);
    let width = ctx.available_rect().width();
    let narrow = width < 910. || app.collapsed;
    let rail = if narrow { 56. } else { 195. };
    SidePanel::left("nav")
        .exact_width(rail)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(colors.rail))
        .show(ctx, |ui| {
            if app.editing() {
                ui.disable();
            }
            Frame::new()
                .inner_margin(10)
                .show(ui, |ui| sidebar(app, ui, narrow, width >= 910.));
        });
    let width = ((width - rail) * 0.345).clamp(238., 336.);
    SidePanel::left("results")
        .exact_width(width)
        .resizable(false)
        .frame(Frame::new().fill(colors.list))
        .show(ctx, |ui| {
            if app.editing() {
                ui.disable();
            }
            Frame::new()
                .inner_margin(Margin::symmetric(13, 12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let id = Id::new("query");
                        let focused = ctx.memory(|m| m.has_focus(id));
                        Frame::new()
                            .fill(colors.panel)
                            .corner_radius(8)
                            .stroke(Stroke::new(
                                1_f32,
                                if focused { colors.accent } else { colors.line },
                            ))
                            .inner_margin(Margin::symmetric(8, 4))
                            .show(ui, |ui| {
                                ui.set_width(width - 89.);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.;
                                    ui.label(
                                        RichText::new(icon::MAGNIFYING_GLASS)
                                            .size(17.)
                                            .color(colors.muted),
                                    );
                                    let response = ui.add_sized(
                                        [ui.available_width() - 24., 25.],
                                        TextEdit::singleline(&mut app.query)
                                            .id(id)
                                            .frame(false)
                                            .hint_text("Поиск")
                                            .font(FontId::proportional(14.)),
                                    );
                                    if app.page == Page::List && app.focus {
                                        response.request_focus();
                                        app.focus = false;
                                    }
                                    let clear = !app.query.is_empty()
                                        && ui.add(Button::new(icon::X).frame(false)).clicked();
                                    if clear {
                                        app.query.clear();
                                        response.request_focus();
                                    }
                                    if response.changed() || clear {
                                        app.filter_changed();
                                    }
                                });
                            });
                        let hint = if app.has_draft() {
                            "Продолжить черновик"
                        } else {
                            "Новая запись · Ctrl+N"
                        };
                        if tool(ui, icon::NOTE_PENCIL, hint, colors.accent).clicked() {
                            app.navigate(Page::Compose);
                        }
                    });
                    if app.filtering_parent()
                        && ui
                            .checkbox(&mut app.include_nested, "Включать вложенные теги")
                            .changed()
                    {
                        app.filter_changed();
                    }
                    if app.has_draft()
                        && app.page != Page::Compose
                        && ui
                            .add(
                                Button::new(
                                    RichText::new("Продолжить черновик").color(colors.accent),
                                )
                                .frame(false),
                            )
                            .clicked()
                    {
                        app.navigate(Page::Compose);
                    }
                });
            let mut star_index = None;
            let mut open = None;
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("results")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    if app.rows.is_empty() {
                        ui.add_space(34.);
                        ui.vertical_centered(|ui| {
                            ui.label(small(if app.catalog.count == 0 {
                                "Здесь появятся записи"
                            } else {
                                "Ничего не найдено"
                            }));
                        });
                    }
                    for (i, item) in app.rows.iter().enumerate() {
                        let chosen =
                            i == app.selected && (app.page != Page::Compose || app.editing());
                        let (response, star) = row(ui, item, chosen, &mut app.thumbnails);
                        if chosen && app.scroll {
                            response.scroll_to_me(None);
                            app.scroll = false;
                        }
                        if star.clicked() {
                            star_index = Some(i);
                        } else if response.clicked() {
                            open = Some(i);
                        }
                    }
                    if app.more && button(ui, "Показать ещё").clicked() {
                        app.load_more();
                    }
                });
            if let Some(i) = star_index {
                app.star(i);
            } else if let Some(i) = open {
                app.selected = i;
                app.navigate(Page::Detail);
                ctx.memory_mut(|m| m.surrender_focus(Id::new("query")));
            }
        });
}

pub(super) fn line(p: &Painter, area: Rect, text: &str, font: FontId, color: Color32) {
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = area.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.galley(
        pos2(area.left(), area.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}

fn row(ui: &mut Ui, item: &Entry, selected: bool, cache: &mut Thumbnails) -> (Response, Response) {
    let colors = palette(ui.ctx());
    let photo = item.files.iter().find(|f| editor::is_image(&f.name));
    let image_only = photo.is_some() && item.body.trim().is_empty();
    let height = if image_only {
        131.
    } else if item.files.is_empty() && !item.body.trim().contains('\n') {
        69.
    } else {
        94.
    };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let star_area = Rect::from_min_size(rect.right_top() + vec2(-38., 4.), vec2(34., 32.));
    let row = ui
        .interact(rect, Id::new(("open", item.id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let star = ui
        .interact(star_area, Id::new(("star", item.id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return (row, star);
    }
    let p = ui.painter();
    if selected || row.hovered() {
        p.rect_filled(
            rect,
            0,
            if selected {
                colors.selected
            } else {
                colors.hover
            },
        );
    }
    if selected {
        p.rect_filled(
            Rect::from_min_size(rect.min, vec2(3., height)),
            0,
            colors.accent,
        );
    }
    let left = rect.left() + 16.;
    let top = rect.top();
    let right = rect.right() - 15.;
    let bottom = rect.bottom();
    let img = photo.and_then(|file| cache.texture(ui.ctx(), &file.path));
    if let Some(img) = &img {
        let area = if image_only {
            Rect::from_min_max(pos2(left, top + 10.), pos2(right - 27., bottom - 33.))
        } else {
            Rect::from_min_size(pos2(right - 60., top + 33.), vec2(60., 45.))
        };
        let size = img.size_vec2();
        let scale = (area.width() / size.x).min(area.height() / size.y);
        let target = Rect::from_min_size(
            pos2(area.left(), area.center().y - size.y * scale / 2.),
            size * scale,
        );
        Image::new(img).corner_radius(5).paint_at(ui, target);
    }
    if !image_only || img.is_none() {
        let (mut title, desc) = markdown::entry_summary(item);
        if title.is_empty() {
            title = item
                .files
                .first()
                .map(|f| f.name.clone())
                .unwrap_or_default();
        }
        line(
            p,
            Rect::from_min_max(pos2(left, top + 8.), pos2(right - 23., top + 33.)),
            &title,
            bold_font(16.),
            colors.ink,
        );
        let snippet = if desc.is_empty() {
            item.files
                .first()
                .map(|f| format!("{}  {}", icon::PAPERCLIP, f.name))
                .unwrap_or_default()
        } else {
            desc
        };
        line(
            p,
            Rect::from_min_max(
                pos2(left, top + 34.),
                pos2(right - if img.is_some() { 68. } else { 0. }, top + 56.),
            ),
            &snippet,
            FontId::proportional(13.5),
            colors.muted,
        );
    }
    let when = date(item.created_at);
    let meta = if item.tags.is_empty() {
        when
    } else {
        format!(
            "{}   {}",
            when,
            item.tags
                .iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join("  ")
        )
    };
    line(
        p,
        Rect::from_min_max(
            pos2(left, bottom - 31.),
            pos2(
                right
                    - if img.is_some() && !image_only {
                        68.
                    } else {
                        0.
                    },
                bottom - 8.,
            ),
        ),
        &meta,
        FontId::proportional(12.5),
        if selected {
            colors.accent
        } else {
            colors.muted
        },
    );
    if item.starred || star.hovered() || row.hovered() {
        p.text(
            star_area.center(),
            Align2::CENTER_CENTER,
            if item.starred { "★" } else { icon::STAR },
            FontId::proportional(18.),
            if item.starred {
                colors.gold
            } else {
                colors.muted
            },
        );
    }
    p.line_segment(
        [pos2(left, bottom - 0.5), pos2(right, bottom - 0.5)],
        Stroke::new(1_f32, colors.line),
    );
    (row, star)
}
