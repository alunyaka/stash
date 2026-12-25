use super::*;
use crate::store::Entry;
use chrono::{DateTime, Local};

pub fn date(ts: i64) -> String {
    let Some(time) = DateTime::from_timestamp(ts, 0).map(|t| t.with_timezone(&Local)) else {
        return String::new();
    };
    if time.date_naive() == Local::now().date_naive() {
        time.format("Сегодня, %H:%M").to_string()
    } else {
        time.format("%d.%m.%Y").to_string()
    }
}

fn brand(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(33., 33.), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8, ACCENT);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon::STACK,
        FontId::proportional(25.),
        WHITE,
    );
    ui.label(RichText::new("Stash").size(23.).strong());
}

fn tab(ui: &mut Ui, text: &str, active: bool) -> bool {
    ui.add(
        Button::new(RichText::new(text).color(if active { ACCENT } else { MUTED }))
            .fill(if active { TINT } else { WHITE })
            .corner_radius(8)
            .min_size(vec2(0., 30.)),
    )
    .clicked()
}

pub fn show(app: &mut App, ctx: &Context) {
    TopBottomPanel::top("list_head")
        .frame(toolbar())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                brand(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = if app.has_draft() {
                        "Продолжить черновик"
                    } else {
                        "Новая запись"
                    };
                    if primary(ui, format!("{}  {text}", icon::PLUS))
                        .on_hover_text("Ctrl+N")
                        .clicked()
                    {
                        app.navigate(Page::Compose);
                    }
                    if tool(ui, icon::KEYBOARD, "Горячие клавиши", MUTED).clicked() {
                        app.help = true;
                    }
                });
            });
            ui.add_space(6.);
            let id = Id::new("query");
            let focused = ctx.memory(|m| m.has_focus(id));
            let outline = if focused {
                Color32::from_rgb(156, 145, 231)
            } else {
                LINE
            };
            border()
                .fill(PALE)
                .stroke(Stroke::new(1_f32, outline))
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(22.).color(MUTED));
                        let response = ui.add_sized(
                            [ui.available_width() - 52., 31.],
                            TextEdit::singleline(&mut app.query)
                                .id(id)
                                .frame(false)
                                .font(FontId::proportional(16.))
                                .hint_text("Поиск по тексту, файлам и #тегам"),
                        );
                        if app.page == Page::List && app.focus {
                            response.request_focus();
                            app.focus = false;
                        }
                        let clear = !app.query.is_empty()
                            && tool(ui, icon::X, "Очистить поиск", MUTED).clicked();
                        if clear {
                            app.query.clear();
                            response.request_focus();
                        }
                        if response.changed() || clear {
                            app.filter_changed();
                        }
                    });
                });
            ui.horizontal(|ui| {
                let all = tab(ui, "Все записи", !app.starred_only);
                let starred = tab(ui, &format!("{}  Важные", icon::STAR), app.starred_only);
                if all || starred {
                    app.starred_only = starred;
                    app.filter_changed();
                    app.focus = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !app.rows.is_empty() {
                        let plus = if app.more { "+" } else { "" };
                        ui.label(small(format!("Найдено {}{plus}", app.rows.len())));
                    }
                });
            });
        });
    TopBottomPanel::bottom("keys")
        .frame(
            Frame::new()
                .fill(PALE)
                .inner_margin(Margin::symmetric(20, 10)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(small(format!(
                    "{}{}   Выбор      Enter   Открыть      Ctrl+C   Копировать",
                    icon::ARROW_UP,
                    icon::ARROW_DOWN
                )));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(small("Ctrl+N   Запись"));
                });
            });
        });
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(WHITE)
                .inner_margin(Margin::symmetric(16, 6)),
        )
        .show(ctx, |ui| {
            if app.rows.is_empty() {
                empty(ui, app);
                return;
            }
            let mut star_index = None;
            let mut open = None;
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("results")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    for (i, item) in app.rows.iter().enumerate() {
                        let (row, star) = row(ui, item, i == app.selected);
                        if i == app.selected && app.scroll {
                            row.scroll_to_me(None);
                            app.scroll = false;
                        }
                        if star.clicked() {
                            star_index = Some(i);
                        }
                        if row.clicked() {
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
            }
        });
}

fn empty(ui: &mut Ui, app: &mut App) {
    let searching = !app.query.is_empty();
    let (symbol, heading, text) = if searching {
        (
            icon::MAGNIFYING_GLASS,
            "Ничего не найдено",
            "Попробуйте другое слово или уберите фильтр.",
        )
    } else if app.starred_only {
        (
            icon::STAR,
            "Здесь будут важные записи",
            "Нажмите на звезду рядом с записью, чтобы добавить её сюда.",
        )
    } else {
        (
            icon::TRAY,
            "Сохраните первую запись",
            "Перетащите сюда файл или откройте окно ввода.",
        )
    };
    ui.add_space((ui.available_height() / 2. - 90.).max(0.));
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(60., 60.), Sense::hover());
        ui.painter().rect_filled(rect, 18, TINT);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            symbol,
            FontId::proportional(34.),
            ACCENT,
        );
        ui.add_space(4.);
        ui.label(RichText::new(heading).size(20.).strong());
        ui.label(RichText::new(text).color(MUTED));
        ui.add_space(4.);
        if searching || app.starred_only {
            if button(ui, "Показать все записи").clicked() {
                app.query.clear();
                app.starred_only = false;
                app.filter_changed();
            }
        } else if ui
            .add(
                Button::new(RichText::new("Ctrl + Alt + Space").color(ACCENT))
                    .fill(TINT)
                    .corner_radius(7),
            )
            .clicked()
        {
            app.navigate(Page::Compose);
        }
    });
}

fn row(ui: &mut Ui, item: &Entry, selected: bool) -> (Response, Response) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 64.));
    let (main, right) = rect.split_left_right_at_x(rect.right() - 45.);
    let row = ui
        .interact(main, Id::new(("open", item.id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let star = ui
        .interact(right.shrink(3.), Id::new(("star", item.id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Важная запись");
    if !ui.is_rect_visible(rect) {
        return (row, star);
    }
    let p = ui.painter();
    if selected || row.hovered() || star.hovered() {
        p.rect_filled(rect, 10, if selected { TINT } else { PALE });
    }
    let text = item.body.trim();
    let name = item.files.first().map(|f| f.name.as_str()).unwrap_or("");
    let title = text.lines().next().unwrap_or(name);
    let (glyph, color) = if !item.files.is_empty() {
        if editor::is_image(name) {
            (icon::IMAGE, Color32::from_rgb(10, 131, 118))
        } else {
            (icon::FILE, Color32::from_rgb(164, 98, 26))
        }
    } else if text.contains('\n') || text.contains("()") {
        (icon::CODE, ACCENT)
    } else {
        (icon::NOTE, Color32::from_rgb(53, 108, 181))
    };
    let center = pos2(rect.left() + 32., rect.center().y);
    p.rect_filled(
        Rect::from_center_size(center, vec2(38., 38.)),
        9,
        if selected {
            WHITE
        } else {
            color.gamma_multiply(0.1)
        },
    );
    p.text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(23.),
        color,
    );
    p.text(
        right.center(),
        Align2::CENTER_CENTER,
        if item.starred { "★" } else { icon::STAR },
        FontId::proportional(21.),
        if item.starred || star.hovered() {
            GOLD
        } else {
            MUTED
        },
    );
    p.text(
        main.right_center(),
        Align2::RIGHT_CENTER,
        date(item.created_at),
        FontId::proportional(13.),
        MUTED,
    );
    let x = rect.left() + 64.;
    let region = Rect::from_min_max(
        pos2(x, rect.top()),
        pos2(main.right() - 110., rect.bottom()),
    );
    let label = p.with_clip_rect(region.intersect(p.clip_rect()));
    let title: String = title.chars().take(128).collect();
    label.text(
        pos2(x, rect.top() + 9.),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(16.),
        INK,
    );
    let mut meta = item
        .tags
        .iter()
        .map(|t| format!("#{t}"))
        .collect::<Vec<_>>();
    if !item.files.is_empty() {
        meta.push(format!(
            "{} {}  {}",
            icon::PAPERCLIP,
            item.files.len(),
            if text.is_empty() { "" } else { name }
        ));
    }
    if meta.is_empty() {
        meta.push("Текст".into());
    }
    label.text(
        pos2(x, rect.top() + 35.),
        Align2::LEFT_TOP,
        meta.join("   "),
        FontId::proportional(13.),
        if item.tags.is_empty() { MUTED } else { ACCENT },
    );
    (row, star)
}
