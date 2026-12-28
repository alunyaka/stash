use super::*;
use crate::store::{is_image, Entry, Filter};
use chrono::{DateTime, Local};
use theme::mix;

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

fn sidebar_header(ui: &mut Ui, narrow: bool, can_expand: bool, compact: bool) -> bool {
    let colors = palette(ui.ctx());
    let sense = if can_expand {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), if compact { 35. } else { 48. }),
        sense,
    );
    let hovered = can_expand && (response.hovered() || response.has_focus());
    let p = ui.painter();
    let center = if narrow {
        rect.center()
    } else {
        rect.left_center() + vec2(19., 0.)
    };
    rail_highlight(
        ui,
        response.id,
        rect.shrink2(vec2(0., 2.)),
        false,
        hovered,
        colors,
    );
    // Keep the tray and library marks identical. Upload the icon once per context.
    if !narrow || !hovered {
        let id = Id::new("stash-logo");
        let logo = ui
            .ctx()
            .data(|d| d.get_temp::<TextureHandle>(id))
            .unwrap_or_else(|| {
                let texture = ui.ctx().load_texture(
                    "stash-logo",
                    ColorImage::from(super::logo()),
                    TextureOptions::LINEAR,
                );
                ui.ctx().data_mut(|d| d.insert_temp(id, texture.clone()));
                texture
            });
        Image::new(&logo).paint_at(ui, Rect::from_center_size(center, Vec2::splat(28.)));
    }
    if !narrow {
        p.text(
            rect.left_center() + vec2(42., 0.),
            Align2::LEFT_CENTER,
            "Stash",
            bold_font(20.),
            colors.rail_title,
        );
    }
    if !can_expand {
        return false;
    }
    if !narrow || hovered {
        let toggle = if narrow {
            center
        } else {
            rect.right_center() - vec2(18., 0.)
        };
        if hovered && !narrow {
            p.rect_filled(
                Rect::from_center_size(toggle, Vec2::splat(29.)),
                7,
                colors.rail_active,
            );
        }
        p.text(
            toggle,
            Align2::CENTER_CENTER,
            icon::SIDEBAR,
            FontId::proportional(19.),
            if hovered {
                colors.rail_title
            } else {
                colors.rail_muted
            },
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if narrow {
            "Развернуть панель"
        } else {
            "Свернуть панель"
        })
        .clicked()
}

pub(super) fn rail_highlight(
    ui: &Ui,
    id: Id,
    rect: Rect,
    selected: bool,
    hovered: bool,
    colors: Palette,
) {
    let t = hover_amount(ui, id, hovered);
    if selected || t > 0. {
        let fill = if selected {
            mix(
                colors.rail_active,
                colors.rail_title,
                (10. * t).round() as u32,
            )
        } else {
            colors.rail_hover.gamma_multiply(t)
        };
        ui.painter().rect_filled(rect, 8, fill);
    }
}

const LIBRARY: u8 = 1;
pub(super) const TAGS: u8 = 2;
pub(super) const SECTION_HEIGHT: f32 = 26.;

pub(super) fn section_header(app: &mut App, ui: &mut Ui, mask: u8, title: &str) -> f32 {
    let colors = palette(ui.ctx());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), SECTION_HEIGHT));
    let id = ui.make_persistent_id(("section", mask));
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    if response.clicked() {
        app.toggle_section(mask);
    }
    let expanded = app.folded & mask == 0;
    let openness = ui.ctx().animate_bool_with_time_and_easing(
        id.with("open"),
        expanded,
        0.14,
        emath::easing::quadratic_in_out,
    );
    let hot = response.hovered() || response.has_focus();
    rail_highlight(ui, id, rect, false, hot, colors);
    let ink = if hot {
        colors.rail_title
    } else {
        colors.rail_muted
    };
    ui.painter().text(
        rect.left_center() + vec2(10., 0.),
        Align2::LEFT_CENTER,
        title,
        bold_font(11.5),
        ink,
    );
    let center = rect.right_center() - vec2(15., 0.);
    let turn = emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let points = [vec2(-2., -4.), vec2(2., 0.), vec2(-2., 4.)].map(|v| center + turn * v);
    ui.painter()
        .add(Shape::line(points.to_vec(), Stroke::new(1.5_f32, ink)));
    response.on_hover_text(if !expanded {
        "Развернуть раздел"
    } else if mask == TAGS {
        "Свернуть раздел. Перетащите вложенный тег сюда, чтобы вернуть его в корень"
    } else {
        "Свернуть раздел"
    });
    openness
}

fn nav(
    ui: &mut Ui,
    glyph: &str,
    title: &str,
    count: Option<usize>,
    on: bool,
    narrow: bool,
) -> bool {
    let colors = palette(ui.ctx());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ui.spacing().interact_size.y));
    let id = ui.make_persistent_id(("navigation", title));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    let p = ui.painter();
    let hovered = response.hovered() || response.has_focus();
    let text = if on || hovered {
        colors.rail_title
    } else {
        colors.rail_text
    };
    rail_highlight(ui, id, rect, on, hovered, colors);
    p.text(
        if narrow {
            rect.center()
        } else {
            rect.left_center() + vec2(19., 0.)
        },
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(19.),
        if on || hovered {
            colors.rail_accent
        } else {
            colors.rail_text
        },
    );
    if !narrow {
        let mut label = rect;
        label.min.x += 37.;
        label.max.x -= 6.;
        if let Some(count) = count {
            let bounds = p.text(
                rect.right_center() - vec2(10., 0.),
                Align2::RIGHT_CENTER,
                count,
                FontId::proportional(12.),
                if on {
                    colors.rail_text
                } else {
                    colors.rail_muted
                },
            );
            label.max.x = bounds.left() - 6.;
        }
        let font = if on {
            bold_font(14.)
        } else if count.is_some() {
            FontId::proportional(14.5)
        } else {
            FontId::proportional(13.)
        };
        line(p, label, title, font, text);
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if narrow {
        response.on_hover_text(title).clicked()
    } else {
        response.clicked()
    }
}

fn library(app: &mut App, ui: &mut Ui, narrow: bool) {
    let notes = !matches!(app.page, Page::Tasks | Page::Gallery);
    let is_tag = app.filter != Filter::Untagged && app.query.starts_with('#');
    for (filter, glyph, title, count) in [
        (Filter::All, icon::NOTEBOOK, "Все записи", app.catalog.count),
        (Filter::Starred, icon::STAR, "Важные", app.catalog.starred),
        (
            Filter::Untagged,
            icon::TRAY,
            "Без тегов",
            app.catalog.untagged,
        ),
    ] {
        let active = notes && app.filter == filter && !is_tag;
        if nav(ui, glyph, title, Some(count), active, narrow) {
            app.select_filter(filter);
        }
    }
    if nav(
        ui,
        icon::CHECK_SQUARE,
        "Задачи",
        Some(app.tasks.open_count()),
        app.page == Page::Tasks,
        narrow,
    ) && !app.edit_tags
    {
        app.end_selection();
        app.tasks.reset_filters();
        app.navigate(Page::Tasks);
    }
    if nav(
        ui,
        icon::IMAGES,
        "Галерея",
        Some(app.catalog.images),
        app.page == Page::Gallery,
        narrow,
    ) {
        app.open_gallery();
    }
    for (filter, glyph, title, count) in [
        (
            Filter::Archive,
            icon::ARCHIVE,
            "Архив",
            app.catalog.archived,
        ),
        (Filter::Trash, icon::TRASH, "Корзина", app.catalog.trashed),
    ] {
        let active = notes && app.filter == filter;
        if nav(ui, glyph, title, Some(count), active, narrow) {
            app.select_filter(filter);
        }
    }
}

fn sidebar(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool) {
    let colors = palette(ui.ctx());
    let compact = ui.available_height() < 530.;
    let gap = if compact { 2. } else { 4. };
    // Leave room for at least one tag on short windows, even with a notice.
    let row = if !compact {
        35.
    } else if !narrow && ui.available_height() < 395. {
        22.
    } else {
        26.
    };
    ui.spacing_mut().item_spacing.y = gap;
    ui.spacing_mut().interact_size.y = row;
    if sidebar_header(ui, narrow, can_expand, compact) {
        app.collapsed = !app.collapsed;
    }
    ui.add_space(if compact { 2. } else { 4. });
    // Keep all shortcuts accessible on the icon-only rail.
    if narrow {
        library(app, ui, true);
        app.tag_menu.take();
    } else {
        let openness = section_header(app, ui, LIBRARY, "БИБЛИОТЕКА");
        if openness > 0. {
            let height = 7. * (row + gap) - gap;
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height * openness));
            let mut body = ui.new_child(UiBuilder::new().id_salt("library").max_rect(rect));
            body.shrink_clip_rect(rect);
            body.multiply_opacity(openness);
            library(app, &mut body, false);
        }
        ui.add_space(if compact { 4. } else { 9. });
        let footer = 2. * (row + gap) + if compact { 10. } else { 14. };
        if ui.available_height() >= footer + SECTION_HEIGHT {
            tag_tree::show(app, ui, colors, footer);
        } else {
            app.tag_menu.take();
        }
    }
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        if nav(ui, icon::KEYBOARD, "Горячие клавиши", None, false, narrow) {
            app.help = true;
        }
        if nav(ui, icon::GEAR, "Настройки", None, false, narrow) {
            app.open_settings();
        }
        let area = ui.available_rect_before_wrap().shrink2(vec2(5., 0.));
        ui.painter().hline(
            area.x_range(),
            area.bottom() - 4.,
            Stroke::new(1_f32, colors.rail_hover),
        );
    });
}

fn search(app: &mut App, ui: &mut Ui, colors: Palette) {
    let id = Id::new("query");
    let focused = ui.memory(|m| m.has_focus(id));
    let width = ui.available_width() - ui.spacing().item_spacing.x - 32.;
    let (rect, background) = ui.allocate_exact_size(
        vec2(width, 34.),
        Sense::click() - Sense::focusable_noninteractive(),
    );
    let hovered = background.contains_pointer() && ui.is_enabled();
    let p = ui.painter();
    p.rect_filled(rect, 11, if focused { colors.panel } else { colors.pale });
    if focused || hovered {
        let border = if focused {
            colors.accent
        } else {
            mix(colors.pale, colors.ink, 30)
        };
        p.rect_stroke(rect, 11, Stroke::new(1_f32, border), StrokeKind::Inside);
    }
    p.text(
        rect.left_center() + vec2(17., 0.),
        Align2::CENTER_CENTER,
        icon::MAGNIFYING_GLASS,
        FontId::proportional(17.),
        if focused { colors.accent } else { colors.muted },
    );
    let mut field = ui.new_child(
        UiBuilder::new()
            .max_rect(
                rect - Margin {
                    left: 31,
                    right: 6,
                    top: 4,
                    bottom: 4,
                },
            )
            .layout(Layout::left_to_right(Align::Center)),
    );
    field.spacing_mut().item_spacing.x = 3.;
    let response = field.add_sized(
        [field.available_width() - 25., 26.],
        TextEdit::singleline(&mut app.query)
            .id(id)
            .frame(false)
            .margin(Margin::ZERO)
            .vertical_align(Align::Center)
            .hint_text(
                RichText::new(match app.filter {
                    Filter::Archive => "Поиск в архиве",
                    Filter::Trash => "Поиск в корзине",
                    _ => "Поиск",
                })
                .size(14.)
                .color(colors.muted),
            )
            .font(FontId::proportional(14.)),
    );
    let clear = !app.query.is_empty()
        && small_tool(&mut field, icon::X, "Очистить поиск", colors.muted).clicked();
    if clear {
        app.query.clear();
    }
    if app.page == Page::List && app.focus
        || clear
        || background.on_hover_cursor(CursorIcon::Text).clicked()
    {
        response.request_focus();
        app.focus = false;
    }
    if response.changed() || clear {
        app.filter_changed();
    }

    let hint = if app.has_draft() {
        "Продолжить черновик"
    } else {
        "Новая запись · Ctrl+N"
    };
    if tool(ui, icon::NOTE_PENCIL, hint, colors.accent).clicked() {
        app.navigate(Page::Compose);
    }
}

pub(super) fn note_count(count: usize) -> String {
    let word = match (count % 100, count % 10) {
        (11..=14, _) => "записей",
        (_, 1) => "запись",
        (_, 2..=4) => "записи",
        _ => "записей",
    };
    format!("{count} {word}")
}

fn checkmark(ui: &Ui, hit: Rect, id: Id, checked: bool, mixed: bool, hint: &str) -> Response {
    let center = hit.left_center() + vec2(14., 0.);
    let rect = Rect::from_center_size(center, Vec2::splat(18.));
    let response = ui.interact(hit, id, Sense::click_and_drag());
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), checked, hint));
    let c = palette(ui.ctx());
    let p = ui.painter();
    let hot = response.hovered() || response.has_focus();
    let hover = hover_amount(ui, id, hot);
    if hover > 0. {
        p.rect_filled(
            rect.expand(4.),
            8,
            mix(c.list, c.accent, 15).gamma_multiply(hover),
        );
    }
    if checked || mixed {
        p.rect_filled(rect, 5, c.fill);
        p.text(
            center,
            Align2::CENTER_CENTER,
            if mixed { icon::MINUS } else { icon::CHECK },
            FontId::proportional(15.),
            c.on_fill,
        );
    } else {
        p.rect_stroke(
            rect,
            5,
            Stroke::new(1.5_f32, if hot { c.accent } else { c.muted }),
            StrokeKind::Inside,
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
}

fn selection_bar(app: &mut App, ui: &mut Ui, colors: Palette) {
    if app.rows.is_empty() {
        return;
    }
    let total = app.rows.len();
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
    let selecting = app.selection.is_some();
    let label = if selecting {
        "Готово"
    } else {
        "Выбрать"
    };
    let action = Rect::from_min_max(
        bar.right_top() - vec2(if selecting { 72. } else { 100. }, 0.),
        bar.max,
    );
    let button = ui.interact(action, Id::new("select-notes"), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let p = ui.painter();
    let hover = hover_amount(ui, button.id, button.hovered() || button.has_focus());
    if hover > 0. {
        p.rect_filled(action, 7, colors.tint.gamma_multiply(hover));
    }
    if !selecting {
        p.text(
            action.left_center() + vec2(15., 0.),
            Align2::CENTER_CENTER,
            icon::CHECK_SQUARE_OFFSET,
            FontId::proportional(17.),
            colors.accent,
        );
    }
    p.text(
        action.right_center() - vec2(8., 0.),
        Align2::RIGHT_CENTER,
        label,
        bold_font(13.5),
        colors.accent,
    );
    let mut area = bar;
    area.max.x = action.min.x - 3.;
    area.min.x += 8.;
    let caption = if let Some(ids) = &mut app.selection {
        let all = ids.len() == total;
        let hint = if all {
            "Снять все отметки"
        } else if app.more {
            "Выбрать все загруженные записи"
        } else {
            "Выбрать все записи в списке"
        };
        let mut hit = Rect::from_center_size(bar.left_center() + vec2(17., 0.), Vec2::splat(28.));
        // Keep the same click target when the caption changes to a count.
        let width = if app.more { 128. } else { 93. };
        hit.max.x = (hit.max.x + width).min(area.right());
        let mark = checkmark(
            ui,
            hit,
            Id::new("select-all-notes"),
            all,
            !all && !ids.is_empty(),
            hint,
        );
        if mark.clicked() {
            app.range_anchor = None;
            if all {
                ids.clear();
            } else {
                ids.extend(app.rows.iter().map(|e| e.id));
            }
        }
        area.min.x += 28.;
        if ids.is_empty() {
            if app.more {
                "Все загруженные".to_owned()
            } else {
                "Выбрать все".to_owned()
            }
        } else {
            format!("Выбрано {}", ids.len())
        }
    } else if app.more {
        format!("Загружено {total}")
    } else {
        note_count(total)
    };
    line(p, area, &caption, FontId::proportional(13.), colors.muted);
    let hint = if selecting {
        "Завершить выбор · Esc"
    } else {
        "Ctrl + щелчок — отметить запись\nShift + щелчок — выделить диапазон"
    };
    if button
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked()
    {
        if selecting {
            app.end_selection();
        } else {
            if app.page == Page::Compose {
                app.navigate(Page::List);
            }
            app.selection = Some(Default::default());
        }
        ui.memory_mut(|m| m.surrender_focus(Id::new("query")));
    }
}

// A modifier can be released before mouse-up, even within the same frame.
// Only apply the captured keys on a click, never at the start of a drag.
fn selection_modifiers(ctx: &Context) -> Modifiers {
    let key = Id::new("select-on-click");
    let (pressed, released, mut keys) = ctx.input(|i| {
        let mut keys = i.modifiers;
        for event in &i.events {
            if let Event::PointerButton {
                button: PointerButton::Primary,
                modifiers,
                ..
            } = event
            {
                keys |= *modifiers;
            }
        }
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            keys,
        )
    });
    if pressed {
        ctx.data_mut(|d| d.insert_temp(key, keys));
    }
    if released {
        keys |= ctx.data_mut(|d| d.remove_temp::<Modifiers>(key).unwrap_or_default());
    }
    keys
}

pub fn show(app: &mut App, ctx: &Context) {
    let colors = palette(ctx);
    let bounds = ctx.available_rect();
    let width = bounds.width();
    let narrow = width < 910. || app.collapsed;
    let full_rail = 195.;
    let rail = if narrow { 56. } else { full_rail };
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
    if matches!(app.page, Page::Tasks | Page::Gallery) {
        return;
    }
    if narrow && tag_tree::peek_sidebar(app, ctx, rail) {
        // Overlay rather than resizing the results under the pointer.
        Area::new(Id::new("note-drop-sidebar"))
            .order(Order::Foreground)
            .fixed_pos(bounds.min)
            .movable(false)
            .fade_in(false)
            .constrain(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(colors.rail)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(full_rail - 20.);
                        ui.set_height(bounds.height() - 20.);
                        sidebar(app, ui, false, false);
                    });
            });
    }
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
                .inner_margin(Margin {
                    left: 13,
                    right: 12,
                    top: 12,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| search(app, ui, colors));
                    if app.filtering_parent() {
                        let widgets = &mut ui.visuals_mut().widgets;
                        widgets.hovered.bg_fill = mix(colors.panel, colors.accent, 18);
                        widgets.hovered.fg_stroke.color = colors.accent;
                        let label = RichText::new("Включать вложенные теги").size(13.5);
                        if ui
                            .checkbox(&mut app.include_nested, label)
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .changed()
                        {
                            app.filter_changed();
                        }
                    }
                    if app.has_draft()
                        && app.page != Page::Compose
                        && compact_button(ui, "Продолжить черновик").clicked()
                    {
                        app.navigate(Page::Compose);
                    }
                    ui.add_enabled_ui(!app.edit_tags && !app.rows.is_empty(), |ui| {
                        selection_bar(app, ui, colors);
                    });
                });
            let modifiers = selection_modifiers(ctx);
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
                            ui.label(small(if app.filter.hidden() {
                                if !app.query.trim().is_empty() {
                                    "Ничего не найдено"
                                } else if app.filter == Filter::Trash {
                                    "Корзина пуста"
                                } else {
                                    "Архив пуст"
                                }
                            } else if app.catalog.count == 0 {
                                "Здесь появятся записи"
                            } else if app.filter == Filter::Untagged && app.query.trim().is_empty()
                            {
                                "Нет записей без тегов"
                            } else {
                                "Ничего не найдено"
                            }));
                        });
                    }
                    let selected =
                        (app.page != Page::Compose || app.editing()).then_some(app.selected);
                    let dragging = tag_tree::dragging_notes(ctx);
                    for (i, item) in app.rows.iter().enumerate() {
                        let chosen = selected == Some(i);
                        let state = RowState {
                            current: chosen,
                            checked: app.selection.as_ref().map(|ids| ids.contains(&item.id)),
                            dragging: dragging
                                .as_ref()
                                .is_some_and(|ids| ids.binary_search(&item.id).is_ok()),
                            divider: selected != Some(i + 1) || app.selection.is_some(),
                        };
                        let (response, star, check) = row(ui, item, state, &mut app.thumbnails);
                        if !check
                            .as_ref()
                            .is_some_and(Response::is_pointer_button_down_on)
                        {
                            tag_tree::note_source(app, item.id, &response, &star);
                        }
                        if chosen && app.scroll {
                            response.scroll_to_me(None);
                            app.scroll = false;
                        }
                        if star.clicked() {
                            star_index = Some(i);
                        } else if response.clicked() || check.is_some_and(|c| c.clicked()) {
                            open = Some(i);
                        }
                    }
                    if app.more {
                        ui.add_space(8.);
                        ui.vertical_centered(|ui| {
                            if button(ui, "Показать ещё").clicked() {
                                app.load_more();
                            }
                        });
                        ui.add_space(12.);
                    }
                });
            if let Some(i) = star_index {
                app.star(i);
            } else if let Some(i) = open {
                app.click_note(i, modifiers);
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

fn thumbnail(ui: &Ui, area: Rect, image: Option<TextureHandle>, colors: Palette) {
    let p = ui.painter();
    if let Some(image) = image {
        let size = image.size_vec2();
        let scale = (area.width() / size.x).min(area.height() / size.y);
        let target = Rect::from_min_size(
            pos2(area.left(), area.center().y - size.y * scale / 2.),
            size * scale,
        );
        p.rect_filled(target, 6, colors.pale);
        Image::new(&image).corner_radius(6).paint_at(ui, target);
        p.rect_stroke(
            target,
            6,
            Stroke::new(1_f32, colors.ink.gamma_multiply(0.1)),
            StrokeKind::Inside,
        );
    } else {
        p.rect_filled(area, 6, colors.pale);
        p.text(
            area.center(),
            Align2::CENTER_CENTER,
            icon::IMAGE,
            FontId::proportional(24.),
            colors.muted,
        );
    }
}

fn summary(p: &Painter, item: &Entry, area: Rect, colors: Palette) {
    let (mut title, mut preview) = markdown::entry_summary(item);
    let heading = Rect::from_min_size(area.min, vec2(area.width() - 23., 22.));
    let font = bold_font(15.5);
    if title.is_empty() {
        title = item
            .files
            .first()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "Запись".to_owned());
    } else if preview.is_empty() && area.height() > heading.height() {
        // A single long paragraph has no heading. Let its first line act as one.
        let wrapped = p.layout(title.clone(), font.clone(), colors.ink, heading.width());
        if wrapped.rows.len() > 1 {
            title = wrapped.rows[0].text();
            preview = wrapped.rows[1..].iter().map(|row| row.text()).collect();
        }
    }
    line(p, heading, &title, font, colors.ink);
    if !preview.is_empty() && area.height() > heading.height() {
        let mut job = text::LayoutJob::simple(
            preview,
            FontId::proportional(14.),
            colors.muted,
            area.width(),
        );
        job.wrap.max_rows = 2;
        job.sections[0].format.line_height = Some(19.);
        p.galley(area.min + vec2(0., 24.), p.layout_job(job), colors.muted);
    }
}

struct RowState {
    current: bool,
    checked: Option<bool>,
    dragging: bool,
    divider: bool,
}

fn row(
    ui: &mut Ui,
    item: &Entry,
    state: RowState,
    cache: &mut Thumbnails,
) -> (Response, Response, Option<Response>) {
    let photo = item.files.iter().find(|f| is_image(&f.name));
    let body = item.body.trim();
    let width = ui.available_width();
    // Size rows without parsing offscreen Markdown or waiting for thumbnail decoding.
    let compact = body.chars().nth(((width - 66.) / 8.) as usize).is_none() && !body.contains('\n');
    let text_height = if compact { 22. } else { 62. };
    let image_height = if photo.is_none() {
        0.
    } else if body.is_empty() {
        96.
    } else {
        70.
    };
    let (_, rect) = ui.allocate_space(vec2(width, 46. + text_height + image_height));
    let card = rect.shrink2(vec2(9., 2.));
    let star_area = Rect::from_center_size(card.right_top() + vec2(-19., 20.), Vec2::splat(28.));
    let row = ui
        .interact(card, Id::new(("open", item.id)), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand);
    let star = ui
        .interact(
            star_area,
            Id::new(("star", item.id)),
            if item.trashed_at.is_some() {
                Sense::hover()
            } else {
                Sense::click_and_drag()
            },
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if item.trashed_at.is_some() {
            "Восстановите запись, чтобы изменить её"
        } else if item.starred {
            "Убрать из важных"
        } else {
            "Отметить важной"
        });
    if !ui.is_rect_visible(rect) {
        return (row, star, None);
    }
    let colors = palette(ui.ctx());
    let p = ui.painter();
    let star_hot = star.hovered() || star.has_focus() || star.is_pointer_button_down_on();
    let hovered = row.hovered() || row.has_focus() || star_hot;
    let selected = state.checked.unwrap_or(state.current);
    let left = card.left() + if state.checked.is_some() { 40. } else { 13. };
    let right = card.right() - 13.;
    let hover = hover_amount(ui, row.id, hovered);
    if selected || hover > 0. {
        let fill = if selected {
            mix(colors.selected, colors.ink, (5. * hover).round() as u32)
        } else {
            colors.hover.gamma_multiply(hover)
        };
        p.rect_filled(card, 8, fill);
        if selected && state.checked.is_none() {
            let strip = Rect::from_min_size(card.min, vec2(4., card.height()));
            p.with_clip_rect(p.clip_rect().intersect(strip))
                .rect_filled(card, 8, colors.accent);
        }
    } else if state.divider {
        p.hline(
            left..=right,
            rect.bottom() - 0.5,
            Stroke::new(1_f32, colors.line),
        );
    }

    let check = state.checked.map(|checked| {
        checkmark(
            ui,
            Rect::from_center_size(card.left_top() + vec2(21., 20.), Vec2::splat(28.)),
            Id::new(("check-note", item.id)),
            checked,
            false,
            if checked {
                "Снять отметку"
            } else {
                "Выбрать запись"
            },
        )
    });
    if state.dragging {
        p.rect_stroke(
            card,
            8,
            Stroke::new(1.5_f32, colors.accent),
            StrokeKind::Inside,
        );
    }

    let text_area =
        Rect::from_min_size(pos2(left, card.top() + 9.), vec2(right - left, text_height));
    summary(p, item, text_area, colors);
    if let Some(file) = photo {
        let max_width = if body.is_empty() { 204. } else { 180. };
        let area = Rect::from_min_size(
            text_area.left_bottom() + vec2(0., 5.),
            vec2(text_area.width().min(max_width), image_height - 8.),
        );
        thumbnail(ui, area, cache.texture(ui.ctx(), &file.path), colors);
    }
    let mut meta = date(item.created_at);
    if !item.files.is_empty() {
        meta += &format!("    {} {}", icon::PAPERCLIP, item.files.len());
    }
    for tag in item.tags.iter().take(5) {
        meta += &format!("    #{tag}");
    }
    line(
        p,
        Rect::from_min_max(
            pos2(left, card.bottom() - 28.),
            pos2(right, card.bottom() - 8.),
        ),
        &meta,
        FontId::proportional(12.),
        colors.muted,
    );
    if item.trashed_at.is_none() && (item.starred || hover > 0.) {
        if star_hot {
            let strength = if star.is_pointer_button_down_on() {
                36
            } else {
                21
            };
            p.rect_filled(star_area, 8, mix(colors.panel, colors.gold, strength));
        }
        p.text(
            star_area.center(),
            Align2::CENTER_CENTER,
            if item.starred { "★" } else { icon::STAR },
            FontId::proportional(17.5),
            if item.starred || star_hot {
                colors.gold
            } else {
                colors.muted.gamma_multiply(hover)
            },
        );
    }
    (row, star, check)
}
