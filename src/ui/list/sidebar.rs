use super::*;

fn sidebar_header(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool) {
    let c = palette(ui.ctx());
    let size = Vec2::splat(28.);
    let button = |ui: &Ui, center: Pos2, icon: &str, hint: &str| {
        let rect = Rect::from_center_size(center, size);
        let id = ui.make_persistent_id(("sidebar-tool", icon));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
        let hot = response.hovered() || response.has_focus();
        rail_highlight(ui, id, rect, false, hot, c);
        controls::glyph(
            ui.painter(),
            center,
            icon,
            19.,
            if hot { c.rail_title } else { c.rail_muted },
        );
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked()
    };
    let (_, mut row) = ui.allocate_space(vec2(ui.available_width(), size.y));
    if can_expand {
        let center = if narrow {
            row.center()
        } else {
            row.left_center() + vec2(19., 0.)
        };
        if button(
            ui,
            center,
            icon::SIDEBAR,
            if narrow {
                "Развернуть панель"
            } else {
                "Свернуть панель"
            },
        ) {
            app.collapsed = !app.collapsed;
        }
        if narrow {
            row = ui.allocate_space(vec2(ui.available_width(), size.y)).1;
        }
    }
    let settings = if narrow {
        row.center()
    } else {
        row.right_center() - vec2(19., 0.)
    };
    if button(ui, settings, icon::SLIDERS_HORIZONTAL, "Настройки") {
        app.open_settings();
    }
}

pub(in crate::ui) fn rail_highlight(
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

const NOTES: u8 = 1;
const TAGS: u8 = 2;
pub(in crate::ui) const SECTION_HEIGHT: f32 = 28.;

fn disclosure(app: &mut App, ui: &Ui, mask: u8, response: Response, center: Pos2) -> f32 {
    if response.clicked() {
        app.toggle_section(mask);
    }
    let expanded = app.folded & mask == 0;
    let openness = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("open"),
        expanded,
        0.14,
        emath::easing::quadratic_in_out,
    );
    let c = palette(ui.ctx());
    let hot = response.hovered() || response.has_focus();
    rail_highlight(ui, response.id, response.rect, false, hot, c);
    let turn = emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let points = [vec2(-2., -4.), vec2(2., 0.), vec2(-2., 4.)].map(|v| center + turn * v);
    let color = if hot { c.rail_title } else { c.rail_muted };
    if hot || !expanded {
        ui.painter()
            .add(Shape::line(points.to_vec(), Stroke::new(1.5_f32, color)));
    }
    let hint = match (mask, expanded) {
        (NOTES, true) => "Свернуть раздел «Все записи»",
        (NOTES, false) => "Развернуть раздел «Все записи»",
        (_, true) => "Свернуть теги. Перетащите вложенный тег сюда, чтобы вернуть его в корень",
        (_, false) => "Развернуть теги",
    };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint);
    openness
}

pub(in crate::ui) fn tags_header(app: &mut App, ui: &mut Ui, c: Palette) -> f32 {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), SECTION_HEIGHT));
    let mut title = rect;
    title.max.x -= 36.;
    let response = ui.interact(title, ui.make_persistent_id("fold-tags"), Sense::click());
    let hot = response.hovered() || response.has_focus();
    let openness = disclosure(app, ui, TAGS, response, rect.left_center() + vec2(7., 0.));
    ui.painter().text(
        rect.left_center() + vec2(16., 0.),
        Align2::LEFT_CENTER,
        "ТЕГИ",
        bold_font(12.5),
        if hot { c.rail_title } else { c.rail_muted },
    );
    let add = Rect::from_center_size(rect.right_center() - vec2(20., 0.), Vec2::splat(28.));
    let plus = ui.interact(add, Id::new("sidebar-add-tag"), Sense::click());
    let hot = plus.hovered() || plus.has_focus();
    rail_highlight(ui, plus.id, add, false, hot, c);
    controls::glyph(
        ui.painter(),
        add.center(),
        icon::PLUS,
        18.,
        if hot { c.rail_title } else { c.rail_text },
    );
    let current = matches!(app.page, Page::List | Page::Detail)
        && !app.rows.is_empty()
        && app.filter != Filter::Trash
        && app.selection.is_none();
    let hint = if current || app.page == Page::Compose {
        "Добавить тег к записи"
    } else {
        "Создать запись с тегом"
    };
    if plus
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked()
        && !app.edit_tags
    {
        if current {
            app.focus = false;
            editor::begin_tags(app, ui.ctx());
        } else {
            if app.page != Page::Compose {
                app.navigate(Page::Compose);
            }
            app.focus = false;
            ui.memory_mut(|m| {
                m.request_focus(Id::new(if app.editing() {
                    "edit-tags"
                } else {
                    "draft_tags"
                }))
            });
        }
    }
    openness
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Rail,
    Section,
    Main,
    Child,
}

fn nav(
    ui: &mut Ui,
    glyph: &str,
    title: &str,
    count: Option<usize>,
    active: bool,
    level: Level,
) -> Response {
    let colors = palette(ui.ctx());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ui.spacing().interact_size.y));
    let id = ui.make_persistent_id(("navigation", title));
    let mut hit = rect;
    if level == Level::Section {
        hit.min.x += 18.;
    }
    let response = ui
        .interact(hit, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), active, title)
    });
    let p = ui.painter();
    let hovered = response.hovered() || response.has_focus();
    rail_highlight(ui, id, rect, active, hovered, colors);
    let center = match level {
        Level::Rail => rect.center(),
        Level::Child => rect.left_center() + vec2(48., 0.),
        _ => rect.left_center() + vec2(32., 0.),
    };
    controls::glyph(
        p,
        center,
        glyph,
        if level == Level::Child { 16. } else { 18. },
        if active || hovered {
            colors.rail_accent
        } else {
            colors.rail_text
        },
    );
    if level == Level::Rail {
        return response.on_hover_text(title);
    }
    let mut label = rect;
    label.min.x = center.x + 20.;
    label.max.x -= 8.;
    if let Some(count) = count {
        let font = FontId::proportional(13.5);
        let y = label_top(p, rect.center().y, font.clone());
        let badge = p.text(
            pos2(rect.right() - 13., y),
            Align2::RIGHT_TOP,
            count,
            font,
            if active {
                colors.rail_text
            } else {
                colors.rail_muted
            },
        );
        label.max.x = badge.left() - 5.;
    }
    let size = if level == Level::Child || rect.width() < 184. {
        14.5
    } else {
        16.
    };
    let font = if active {
        bold_font(size)
    } else {
        FontId::proportional(size)
    };
    let text = if active || hovered {
        colors.rail_title
    } else {
        colors.rail_text
    };
    line(p, label, title, font, text);
    response
}

fn note_filters(app: &mut App, ui: &mut Ui, level: Level) {
    let notes = !app.task_filter()
        && !matches!(
            app.page,
            Page::Tasks | Page::Gallery | Page::Files | Page::Tag | Page::Search
        );
    for (filter, glyph, title, count) in [
        (Filter::Starred, icon::STAR, "Важные", app.catalog.starred),
        (
            Filter::Untagged,
            icon::TRAY,
            "Без тегов",
            app.catalog.untagged,
        ),
    ] {
        let active = notes
            && app.filter == filter
            && (filter == Filter::Untagged || !app.query.starts_with('#'));
        let count = app.counters.entries.then_some(count);
        if nav(ui, glyph, title, count, active, level).clicked() {
            app.select_filter(filter);
        }
    }
}

pub(in crate::ui) fn task_scopes(app: &mut App, ui: &mut Ui) {
    for (scope, title) in tasks::SCOPES {
        let glyph = match scope {
            tasks::Scope::Active => continue,
            tasks::Scope::Today => icon::CALENDAR_BLANK,
            tasks::Scope::Upcoming => icon::CALENDAR,
            tasks::Scope::Backlog => icon::STACK,
            tasks::Scope::Done => icon::CHECK,
        };
        let active = app.task_filter() && app.tasks.scope() == scope;
        let count = (app.counters.tasks == stash::location::TaskCounter::BySection).then(|| {
            app.tasks
                .scope_count(scope, app.shared_tag().unwrap_or_default())
        });
        if nav(ui, glyph, title, count, active, Level::Child).clicked() {
            app.open_tasks();
            app.tasks.set_scope(scope);
        }
    }
}

fn children(app: &mut App, ui: &mut Ui, row: Rect) {
    let id = "fold-notes";
    let arrow = Rect::from_min_max(row.min - vec2(18., 0.), row.left_bottom());
    let response = ui.interact(arrow, Id::new(id), Sense::click());
    let openness = disclosure(app, ui, NOTES, response, arrow.center());
    if openness <= 0. {
        return;
    }
    let h = ui.spacing().interact_size.y;
    let height = 2. * h + ui.spacing().item_spacing.y;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height * openness));
    let mut body = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
    body.shrink_clip_rect(rect);
    body.multiply_opacity(openness);
    note_filters(app, &mut body, Level::Main);
}

pub(in crate::ui) fn separator(ui: &mut Ui, c: Palette, height: f32) {
    let (_, line) = ui.allocate_space(vec2(ui.available_width(), height));
    ui.painter().hline(
        line.left() + 12. ..=line.right() - 12.,
        line.center().y,
        Stroke::new(1_f32, mix(c.rail, c.rail_text, 14)),
    );
}

pub(super) fn sidebar(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool) {
    let colors = palette(ui.ctx());
    let h = ui.available_height();
    let spacious = !narrow && h >= 750.;
    let row = if narrow {
        (h / 13.).clamp(21., 35.)
    } else {
        (h / 22.).clamp(22., 38.)
    };
    let gap = if spacious { 4. } else { 1. };
    ui.spacing_mut().item_spacing.y = gap;
    ui.spacing_mut().interact_size.y = row;
    if spacious {
        ui.add_space(7.);
    }
    sidebar_header(app, ui, narrow, can_expand);
    ui.add_space(if spacious { 16. } else { 5. });
    let level = if narrow { Level::Rail } else { Level::Section };
    let list_page =
        !app.task_filter() && matches!(app.page, Page::List | Page::Detail | Page::Compose);
    let notes = nav(
        ui,
        icon::STACK,
        "Все записи",
        app.counters.entries.then_some(app.catalog.count),
        list_page
            && matches!(app.filter, Filter::All | Filter::Notes)
            && app.shared_tag().is_none()
            && app.snippet_scope().is_none(),
        level,
    );
    if notes.clicked() && !app.edit_tags {
        app.open_notes();
    }
    if narrow {
        note_filters(app, ui, Level::Rail);
        if nav(
            ui,
            icon::CHECK_SQUARE,
            "tasks",
            None,
            app.task_filter(),
            Level::Rail,
        )
        .clicked()
        {
            app.tag_clicked(ui.ctx(), format!("#{}", crate::store::tasks::ROOT));
        }
        if nav(
            ui,
            icon::CODE,
            "snippets",
            None,
            list_page && app.snippet_scope().is_some(),
            Level::Rail,
        )
        .clicked()
        {
            app.tag_clicked(ui.ctx(), format!("#{}", snippets::ROOT));
        }
        app.tag_menu.take();
    } else {
        children(app, ui, notes.rect);
        separator(ui, colors, if spacious { 32. } else { 12. });
    }
    // Keep the library links at the bottom, reachable even with a large tree.
    let footer = if spacious { 30. } else { 10. };
    let reserve = footer + 3. * (row + gap) + if spacious { 10. } else { 0. };
    let height = (ui.available_height() - reserve).max(0.);
    if narrow {
        ui.add_space(height);
    } else {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), (height - gap).max(0.)));
        let mut tree = ui.new_child(UiBuilder::new().id_salt("sidebar-tree").max_rect(rect));
        if spacious {
            tree.spacing_mut().item_spacing.y = 3.;
        }
        tag_tree::show(app, &mut tree, colors);
    }
    separator(ui, colors, footer);
    library_links(app, ui, narrow);
}

fn library_links(app: &mut App, ui: &mut Ui, narrow: bool) {
    let level = if narrow { Level::Rail } else { Level::Main };
    if nav(
        ui,
        icon::PAPERCLIP,
        "Файлы",
        app.counters.files.then_some(app.catalog.files),
        matches!(app.page, Page::Files | Page::Gallery),
        level,
    )
    .clicked()
    {
        app.open_files();
    }
    for (filter, glyph, title, count) in [
        (
            Filter::Archive,
            icon::ARCHIVE,
            "Архив",
            app.counters.archive.then_some(app.catalog.archived),
        ),
        (
            Filter::Trash,
            icon::TRASH,
            "Корзина",
            app.counters.trash.then_some(app.catalog.trashed),
        ),
    ] {
        let active = !matches!(
            app.page,
            Page::Tasks | Page::Gallery | Page::Files | Page::Tag | Page::Search
        ) && app.filter == filter;
        if nav(ui, glyph, title, count, active, level).clicked() {
            app.select_filter(filter);
        }
    }
}
