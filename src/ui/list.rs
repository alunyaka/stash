use super::*;
use crate::store::{is_image, Entry, Filter, ShelfAction};
use chrono::{DateTime, Local};
use stash::snippets;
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
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(19.),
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
            row.left_center() + vec2(14., 0.)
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
    if !narrow
        && row.width() > 120.
        && button(
            ui,
            row.right_center() - vec2(48., 0.),
            icon::COMMAND,
            "Команды · Ctrl+K",
        )
    {
        app.commands(ui.ctx());
    }
    let settings = if narrow {
        row.center()
    } else {
        row.right_center() - vec2(14., 0.)
    };
    if button(ui, settings, icon::SLIDERS_HORIZONTAL, "Настройки") {
        app.open_settings();
    }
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

const NOTES: u8 = 1;
const TAGS: u8 = 2;
const TASKS: u8 = 4;
pub(super) const SECTION_HEIGHT: f32 = 24.;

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
    ui.painter()
        .add(Shape::line(points.to_vec(), Stroke::new(1.5_f32, color)));
    let hint = match (mask, expanded) {
        (NOTES, true) => "Свернуть раздел «Заметки»",
        (NOTES, false) => "Развернуть раздел «Заметки»",
        (TASKS, true) => "Свернуть раздел «Задачи»",
        (TASKS, false) => "Развернуть раздел «Задачи»",
        (_, true) => "Свернуть теги. Перетащите вложенный тег сюда, чтобы вернуть его в корень",
        (_, false) => "Развернуть теги",
    };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint);
    openness
}

pub(super) fn tags_header(app: &mut App, ui: &mut Ui, c: Palette) -> f32 {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), SECTION_HEIGHT));
    let response = ui.interact(rect, ui.make_persistent_id("fold-tags"), Sense::click());
    let hot = response.hovered() || response.has_focus();
    let openness = disclosure(app, ui, TAGS, response, rect.left_center() + vec2(9., 0.));
    ui.painter().text(
        rect.left_center() + vec2(21., 0.),
        Align2::LEFT_CENTER,
        "ТЕГИ",
        bold_font(11.5),
        if hot { c.rail_title } else { c.rail_muted },
    );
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
    count: usize,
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
        Level::Child => rect.left_center() + vec2(44., 0.),
        _ => rect.left_center() + vec2(27., 0.),
    };
    p.text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(if level == Level::Child { 16. } else { 18. }),
        if active || hovered {
            colors.rail_accent
        } else {
            colors.rail_text
        },
    );
    if level == Level::Rail {
        return response.on_hover_text(title);
    }
    let count = p.text(
        rect.right_center() - vec2(9., 0.),
        Align2::RIGHT_CENTER,
        count,
        FontId::proportional(12.),
        if active {
            colors.rail_text
        } else {
            colors.rail_muted
        },
    );
    let mut label = rect;
    label.min.x = center.x + 16.;
    label.max.x = count.left() - 5.;
    let size = if level == Level::Child { 14. } else { 14.5 };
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
    let notes = !matches!(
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
        if nav(ui, glyph, title, count, active, level).clicked() {
            app.select_filter(filter);
        }
    }
}

fn task_scope(app: &mut App, scope: tasks::Scope) {
    if app.editing() || app.edit_tags || app.tasks.editing() {
        return;
    }
    app.end_selection();
    app.tasks.tag = app.shared_tag().unwrap_or_default().to_owned();
    app.tasks.set_scope(scope);
    app.navigate(Page::Tasks);
}

fn children(app: &mut App, ui: &mut Ui, row: Rect, mask: u8, id: &'static str) {
    let arrow = Rect::from_min_max(row.min - vec2(18., 0.), row.left_bottom());
    let response = ui.interact(arrow, Id::new(id), Sense::click());
    let openness = disclosure(app, ui, mask, response, arrow.center());
    if openness <= 0. {
        return;
    }
    let h = ui.spacing().interact_size.y - 2.;
    let height = 2. * h + ui.spacing().item_spacing.y;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height * openness));
    let mut body = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
    body.spacing_mut().interact_size.y = h;
    body.shrink_clip_rect(rect);
    body.multiply_opacity(openness);
    if mask == NOTES {
        note_filters(app, &mut body, Level::Child);
    } else {
        for (scope, glyph, title) in [
            (tasks::Scope::Today, icon::CALENDAR_BLANK, "Сегодня"),
            (tasks::Scope::Backlog, icon::STACK, "Беклог"),
        ] {
            if app.page != Page::Tasks && app.shared_tag().unwrap_or_default() != app.tasks.tag {
                app.tasks.tag = app.shared_tag().unwrap_or_default().to_owned();
            }
            let active = app.page == Page::Tasks && app.tasks.scope() == scope;
            if nav(
                &mut body,
                glyph,
                title,
                app.tasks
                    .scope_count(scope, app.shared_tag().unwrap_or_default()),
                active,
                Level::Child,
            )
            .clicked()
            {
                task_scope(app, scope);
            }
        }
    }
}

fn sidebar(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool) {
    ui.spacing_mut().item_spacing.y = 1.;
    ui.spacing_mut().interact_size.y = if narrow && ui.available_height() >= 455. {
        34.
    } else if !narrow && ui.available_height() < 490. {
        23.
    } else {
        27.
    };
    sidebar_header(app, ui, narrow, can_expand);
    ui.add_space(4.);
    let level = if narrow { Level::Rail } else { Level::Section };
    let list_page = !matches!(
        app.page,
        Page::Tasks | Page::Gallery | Page::Files | Page::Tag | Page::Search
    );
    let notes = nav(
        ui,
        icon::NOTE,
        "Заметки",
        app.catalog.notes,
        list_page && app.filter == Filter::Notes,
        level,
    );
    if notes.clicked() && !app.edit_tags {
        app.open_notes();
    }
    if narrow {
        note_filters(app, ui, Level::Rail);
    } else {
        children(app, ui, notes.rect, NOTES, "fold-notes");
    }
    let active = app.page == Page::Tasks
        && (narrow
            || app.folded & TASKS != 0
            || !matches!(
                app.tasks.scope(),
                tasks::Scope::Today | tasks::Scope::Backlog
            ));
    let tasks = nav(
        ui,
        icon::CHECK_SQUARE,
        "Задачи",
        app.tasks.open_count(),
        active,
        level,
    );
    if tasks.clicked() {
        task_scope(app, tasks::Scope::Active);
    }
    if narrow {
        if nav(
            ui,
            icon::CODE_BLOCK,
            "Сниппеты",
            app.catalog.snippets,
            list_page && app.snippet_scope().is_some(),
            Level::Rail,
        )
        .clicked()
        {
            app.toggle_tag(format!("#{}", snippets::ROOT));
        }
        library_links(app, ui, true);
        app.tag_menu.take();
    } else {
        children(app, ui, tasks.rect, TASKS, "fold-tasks");
        tag_tree::show(app, ui, palette(ui.ctx()));
    }
}

pub(super) fn library_links(app: &mut App, ui: &mut Ui, narrow: bool) {
    let level = if narrow { Level::Rail } else { Level::Main };
    if nav(
        ui,
        icon::FILES,
        "Файлы",
        app.catalog.files,
        app.page == Page::Files,
        level,
    )
    .clicked()
    {
        app.open_files();
    }
    if nav(
        ui,
        icon::IMAGES,
        "Галерея",
        app.catalog.images,
        app.page == Page::Gallery,
        level,
    )
    .clicked()
    {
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
        let active = !matches!(
            app.page,
            Page::Tasks | Page::Gallery | Page::Files | Page::Tag | Page::Search
        ) && app.filter == filter;
        if nav(ui, glyph, title, count, active, level).clicked() {
            app.select_filter(filter);
        }
    }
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
                    Filter::All => "Поиск по всем записям",
                    Filter::Notes => "Поиск в заметках",
                    Filter::Snippets => "Поиск в сниппетах",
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

    response.on_hover_text("Ctrl+Shift+F открывает поиск по всей библиотеке");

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
    let label_width = ui
        .painter()
        .layout_no_wrap(label.into(), bold_font(13.5), colors.accent)
        .size()
        .x;
    let action_width = if selecting {
        (label_width + 16.).max(72.)
    } else {
        (label_width + 40.).max(100.)
    };
    let action = Rect::from_min_max(bar.right_top() - vec2(action_width, 0.), bar.max);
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
    if !selecting && app.review_available() {
        let toggle = ui.interact(area, Id::new("review-untagged"), Sense::click());
        let label = if app.reviewing() {
            "Завершить"
        } else {
            "Разобрать"
        };
        if toggle.hovered() || app.reviewing() {
            p.rect_filled(area, 7, colors.tint);
        }
        line(
            p,
            area.shrink2(vec2(6., 0.)),
            label,
            bold_font(13.5),
            colors.accent,
        );
        toggle.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
        if toggle
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Режим разбора · Ctrl+R")
            .clicked()
        {
            app.toggle_review(ui.ctx());
        }
    } else {
        line(p, area, &caption, FontId::proportional(13.), colors.muted);
    }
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

// Resolve drag input before layout so the content follows the pointer this frame.
// Automatic sizing and temporary window constraints never overwrite a preference.
fn panel_width(
    app: &mut App,
    ctx: &Context,
    index: usize,
    automatic: f32,
    min: f32,
    max: f32,
) -> f32 {
    let mut widths = app.panel_widths;
    let clamp = |width: f32| width.clamp(min, max.max(min));
    if let Some(handle) = ctx.read_response(Id::new(("resize-panel", index))) {
        if handle.double_clicked() {
            widths[index] = 0.;
            app.save_panel_widths(widths);
        } else if handle.dragged_by(PointerButton::Primary)
            || handle.drag_stopped_by(PointerButton::Primary)
        {
            let x = ctx
                .pointer_interact_pos()
                .map_or(handle.rect.center().x, |p| p.x);
            widths[index] = clamp((x - ctx.available_rect().left()).round());
            if handle.drag_stopped() {
                app.save_panel_widths(widths);
            }
        }
    }
    clamp(if widths[index] == 0. {
        automatic
    } else {
        widths[index]
    })
}

fn divider(ui: &mut Ui, index: usize, colors: Palette) {
    let bounds = ui.clip_rect();
    let x = bounds.right();
    let hit = Rect::from_x_y_ranges((x - 4.)..=(x + 4.), bounds.y_range());
    ui.set_clip_rect(bounds.union(hit));
    let response = ui.interact(
        hit,
        Id::new(("resize-panel", index)),
        Sense::click_and_drag(),
    );
    ui.set_clip_rect(bounds);
    let hot = response.hovered() || response.dragged();
    let stroke = if hot {
        Stroke::new(2_f32, colors.accent)
    } else {
        Stroke::new(1_f32, colors.line)
    };
    ui.painter()
        .vline(x - stroke.width / 2., bounds.y_range(), stroke);
    response
        .on_hover_cursor(CursorIcon::ResizeHorizontal)
        .on_hover_text("Потяните для изменения ширины. Двойной щелчок вернёт исходную ширину");
}

pub fn show(app: &mut App, ctx: &Context) {
    let colors = palette(ctx);
    let bounds = ctx.available_rect();
    let width = bounds.width();
    let narrow = width < 910. || app.collapsed;
    const MIN_READER: f32 = 354.;
    const MIN_LIST: f32 = 222.;
    let full_rail = panel_width(
        app,
        ctx,
        0,
        195.,
        176.,
        (width - MIN_LIST - MIN_READER).min(390.),
    );
    let rail = if narrow { 56. } else { full_rail };
    SidePanel::left("nav")
        .exact_width(rail)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(colors.rail))
        .show(ctx, |ui| {
            if app.lock_editor_navigation() {
                ui.disable();
            }
            Frame::new()
                .inner_margin(10)
                .show(ui, |ui| sidebar(app, ui, narrow, width >= 910.));
            if !narrow {
                divider(ui, 0, colors);
            }
        });
    if matches!(
        app.page,
        Page::Tasks | Page::Gallery | Page::Files | Page::Tag | Page::Search
    ) {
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
    let remaining = ctx.available_rect().width();
    let width = panel_width(
        app,
        ctx,
        1,
        (remaining * 0.345).clamp(238., 336.),
        MIN_LIST,
        (remaining - MIN_READER).min(600.),
    );
    SidePanel::left("results")
        .exact_width(width)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(colors.list))
        .show(ctx, |ui| {
            if app.lock_editor_navigation() {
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
                        if app.selection.is_some()
                            && app.review_available()
                            && !app.reviewing()
                            && compact_button(ui, "Разобрать выбранные").clicked()
                        {
                            app.toggle_review(ui.ctx());
                        }
                    });
                });
            let modifiers = selection_modifiers(ctx);
            let mut star_index = None;
            let mut tab = None;
            let mut pin_index = None;
            let mut shelf = None;
            let mut drop_pin = None;
            let mut menu_shown = false;
            let pinnable = !app.edit_tags
                && app.selection.is_none()
                && crate::store::can_pin(&app.query, app.filter);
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
                            } else if app.snippet_scope().is_some() {
                                "Здесь пока нет сниппетов"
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
                    if app.first_row.is_some() && !app.editing() {
                        ui.vertical_centered(|ui| {
                            if button(ui, "Показать предыдущие").clicked() {
                                app.load_newer();
                            }
                        });
                        ui.add_space(8.);
                    }
                    let selected =
                        (app.page != Page::Compose || app.editing()).then_some(app.selected);
                    let dragging = tag_tree::dragging_notes(ctx);
                    let source = if pinnable {
                        tag_tree::dragged_pin(app, ctx)
                    } else {
                        None
                    };
                    if source.is_some() {
                        tag_tree::scroll_at_edge(ui);
                    }
                    let mut indicator = None;
                    let reveal = selected.filter(|_| app.scroll);
                    let (range, below) =
                        app.row_layout
                            .visible(ui, &app.rows, app.compact_list, reveal);
                    if reveal.is_some() {
                        app.scroll = false;
                    }
                    for i in range {
                        let item = &app.rows[i];
                        let chosen = selected == Some(i);
                        let state = RowState {
                            dense: app.compact_list,
                            current: chosen,
                            checked: app.selection.as_ref().map(|ids| ids.contains(&item.id)),
                            dragging: dragging
                                .as_ref()
                                .is_some_and(|ids| ids.binary_search(&item.id).is_ok()),
                            divider: selected != Some(i + 1) || app.selection.is_some(),
                        };
                        let (response, star, check) = row(ui, item, state, &mut app.thumbnails);
                        if let Some(from) = source.filter(|&from| from != i && item.pinned) {
                            // Include the small gap between cards in the drop area.
                            let rect = response.rect.expand2(vec2(0., 2.));
                            if ui.rect_contains_pointer(rect) {
                                let y = ctx.pointer_hover_pos().map_or(rect.center().y, |p| p.y);
                                let after = tag_tree::insert_after(y, rect, from < i);
                                if ctx.input(|input| input.pointer.primary_released()) {
                                    drop_pin = Some((app.rows[from].id, item.id, after));
                                } else {
                                    indicator = Some((
                                        rect,
                                        if after { rect.bottom() } else { rect.top() },
                                    ));
                                }
                            }
                        }
                        if !app.edit_tags
                            && ui.is_enabled()
                            && ui.is_rect_visible(response.rect)
                            && (response.secondary_clicked()
                                || app
                                    .note_menu
                                    .as_ref()
                                    .is_some_and(|menu| menu.id == response.id))
                        {
                            menu::MenuRoot::context_click_interaction(
                                &response,
                                &mut app.note_menu,
                            );
                            app.note_menu.show(&response, |ui| {
                                // The open entry can be different from the clicked row. Act on
                                // a batch only when the clicked entry belongs to that batch.
                                let batch = app
                                    .selection
                                    .as_ref()
                                    .filter(|ids| ids.len() > 1 && ids.contains(&item.id));
                                match note_actions(
                                    ui,
                                    item,
                                    app.filter,
                                    pinnable.then_some(app.query.as_str()),
                                    batch.map(|ids| ids.len()),
                                    &app.links,
                                ) {
                                    Some(NoteAction::Star) => star_index = Some(i),
                                    Some(NoteAction::Pin) => pin_index = Some(i),
                                    Some(NoteAction::Tab) => tab = Some(item.id),
                                    Some(NoteAction::Shelf(op)) => {
                                        shelf = Some((batch.is_some(), item.id, op))
                                    }
                                    None => {}
                                }
                            });
                            menu_shown |= app.note_menu.is_some();
                        }
                        if response.middle_clicked() && !app.filter.hidden() {
                            tab = Some(item.id);
                        }
                        if !check
                            .as_ref()
                            .is_some_and(Response::is_pointer_button_down_on)
                        {
                            tag_tree::note_source(app, item, &response, &star);
                        }
                        if star.clicked() {
                            star_index = Some(i);
                        } else if response.clicked() || check.is_some_and(|c| c.clicked()) {
                            open = Some(i);
                        }
                    }
                    ui.add_space(below);
                    if let Some((rect, y)) = indicator {
                        tag_tree::insertion_line(ui, rect, y, colors.accent);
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
            if !menu_shown {
                app.note_menu.take();
            }
            if let Some((batch, id, action)) = shelf {
                let ids = if batch { app.target_ids() } else { vec![id] };
                app.shelf_targets(ids, action);
            } else if let Some(id) = tab {
                app.open_tab(id);
            } else if let Some((id, target, after)) = drop_pin {
                app.reorder_note_pin(id, target, after);
                ctx.request_repaint();
            } else if let Some(i) = pin_index {
                app.toggle_note_pin(i);
                ctx.request_repaint();
            } else if let Some(i) = star_index {
                app.star(i);
            } else if let Some(i) = open {
                app.click_note(i, modifiers);
                ctx.memory_mut(|m| m.surrender_focus(Id::new("query")));
            }
            divider(ui, 1, colors);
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

pub(super) fn thumbnail(ui: &Ui, area: Rect, image: Option<TextureHandle>, colors: Palette) {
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

enum NoteAction {
    Star,
    Pin,
    Tab,
    Shelf(ShelfAction),
}

fn note_actions(
    ui: &mut Ui,
    item: &Entry,
    filter: Filter,
    pin_query: Option<&str>,
    batch: Option<usize>,
    links: &stash::store::links::Links,
) -> Option<NoteAction> {
    use stash::store::links::Target;
    let colors = palette(ui.ctx());
    ui.set_min_width(204.);
    ui.spacing_mut().button_padding = vec2(10., 6.);
    ui.spacing_mut().item_spacing.y = 2.;
    if let Some(count) = batch {
        ui.label(small(format!("Выбрано {count}")).color(colors.muted));
    } else if filter != Filter::Trash {
        let star = if item.starred {
            "Убрать из важных"
        } else {
            "Добавить в важные"
        };
        if menu_button(ui, icon::STAR, star, colors.ink) {
            return Some(NoteAction::Star);
        }
        if let Some(query) = pin_query {
            let glyph = if item.pinned {
                icon::PUSH_PIN_SLASH
            } else {
                icon::PUSH_PIN
            };
            if menu_button(ui, glyph, &pin_label(item.pinned, query), colors.ink) {
                return Some(NoteAction::Pin);
            }
        }
        let target = if item.syntax.is_some() {
            Target::Snippet(item.id)
        } else {
            Target::Note(item.id)
        };
        if let Some(link) = links.get(target) {
            if menu_button(ui, icon::TABS, "Открыть во вкладке", colors.ink) {
                return Some(NoteAction::Tab);
            }
            if menu_button(ui, icon::LINK, "Скопировать ссылку", colors.ink) {
                ui.ctx().copy_text(format!("[[{}]]", link.label));
                return None;
            }
        }
        ui.separator();
    }
    let (glyph, label, action) = match filter {
        Filter::Trash => (
            icon::ARROW_BEND_UP_LEFT,
            "Восстановить",
            ShelfAction::Restore,
        ),
        Filter::Archive => (
            icon::ARROW_BEND_UP_LEFT,
            "Вернуть из архива",
            ShelfAction::Unarchive,
        ),
        _ => (icon::ARCHIVE, "В архив", ShelfAction::Archive),
    };
    if menu_button(ui, glyph, label, colors.ink) {
        return Some(NoteAction::Shelf(action));
    }
    let (label, delete) = if filter == Filter::Trash {
        ("Удалить навсегда", ShelfAction::Purge)
    } else {
        ("В корзину", ShelfAction::Trash)
    };
    menu_button(ui, icon::TRASH, label, colors.red).then_some(NoteAction::Shelf(delete))
}

fn menu_button(ui: &mut Ui, glyph: &str, label: &str, color: Color32) -> bool {
    let text = RichText::new(format!("{glyph}   {label}")).color(color);
    let clicked = ui
        .add(Button::new(text).min_size(vec2(204., 32.)))
        .clicked();
    if clicked {
        ui.close_menu();
    }
    clicked
}

pub(super) fn pin_label(pinned: bool, query: &str) -> String {
    let action = if pinned {
        "Открепить"
    } else {
        "Закрепить"
    };
    if let Some(tag) = crate::store::pin_scope(query) {
        format!("{action} в #{tag}")
    } else {
        format!("{action} в «Заметках»")
    }
}

fn summary(p: &Painter, item: &Entry, area: Rect, colors: Palette) {
    let (mut title, mut preview) = markdown::cached_summary(p.ctx(), item);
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
    dense: bool,
    current: bool,
    checked: Option<bool>,
    dragging: bool,
    divider: bool,
}

/// Heights vary with images, density and text wrapping. Rebuild offsets only
/// when results or geometry change. Offscreen rows need no egui widgets.
#[derive(Default)]
pub(crate) struct RowLayout {
    width: f32,
    dense: bool,
    offsets: Vec<f32>,
}

impl RowLayout {
    fn visible(
        &mut self,
        ui: &mut Ui,
        items: &[Entry],
        dense: bool,
        reveal: Option<usize>,
    ) -> (std::ops::Range<usize>, f32) {
        let width = ui.available_width();
        if self.width != width || self.dense != dense || self.offsets.len() != items.len() + 1 {
            self.width = width;
            self.dense = dense;
            self.offsets.clear();
            let mut y = 0.;
            self.offsets.push(y);
            for item in items {
                let (_, text, image) = metrics(item, width, dense);
                y += 46. + text + image;
                self.offsets.push(y);
            }
        }
        let top = ui.cursor().top();
        let clip = ui.clip_rect();
        let ys = &self.offsets;
        if let Some(i) = reveal.filter(|i| *i < items.len()) {
            ui.scroll_to_rect(
                Rect::from_min_size(
                    pos2(ui.cursor().left(), top + ys[i] + 2.),
                    vec2(width, ys[i + 1] - ys[i] - 4.),
                ),
                None,
            );
        }
        // Keep a spare row at either edge for drag targets and rounding.
        let start = ys
            .partition_point(|y| top + y < clip.top())
            .saturating_sub(2);
        let end = (ys.partition_point(|y| top + y < clip.bottom()) + 1).min(items.len());
        ui.add_space(ys[start]);
        (start..end, ys[items.len()] - ys[end])
    }
}

fn metrics(item: &Entry, width: f32, dense: bool) -> (Option<&crate::store::Attachment>, f32, f32) {
    let photo = item.files.iter().find(|f| is_image(&f.name));
    let body = item.preview_body().trim();
    // Size rows without parsing offscreen Markdown or waiting for thumbnail decoding.
    let compact = dense
        || body.is_empty()
        || (item.snippet_title.is_empty()
            && body.chars().nth(((width - 66.) / 8.) as usize).is_none()
            && !body.contains('\n'));
    let text_height = if compact { 22. } else { 62. };
    let image_height = if photo.is_none() {
        0.
    } else if dense {
        44.
    } else if body.is_empty() {
        96.
    } else {
        70.
    };
    (photo, text_height, image_height)
}

fn row(
    ui: &mut Ui,
    item: &Entry,
    state: RowState,
    cache: &mut Thumbnails,
) -> (Response, Response, Option<Response>) {
    let width = ui.available_width();
    let (photo, text_height, image_height) = metrics(item, width, state.dense);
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
        let max_width = if item.preview_body().trim().is_empty() {
            204.
        } else {
            180.
        };
        let area = Rect::from_min_size(
            text_area.left_bottom() + vec2(0., 5.),
            vec2(text_area.width().min(max_width), image_height - 8.),
        );
        thumbnail(ui, area, cache.texture(ui.ctx(), &file.path), colors);
    }
    let mut meta = date(item.created_at);
    let mut meta_left = left;
    if item.pinned {
        p.text(
            pos2(left + 6., card.bottom() - 18.),
            Align2::CENTER_CENTER,
            icon::PUSH_PIN,
            FontId::proportional(14.),
            colors.accent,
        );
        meta_left += 18.;
    }
    if !item.files.is_empty() {
        meta += &format!("    {} {}", icon::PAPERCLIP, item.files.len());
    }
    // Keep the snippet path visible even on cards with many other tags.
    let snippet = item.tags.iter().rfind(|tag| snippets::is_snippet(tag));
    let others = item.tags.iter().filter(|tag| Some(*tag) != snippet);
    for tag in snippet.into_iter().chain(others).take(5) {
        meta += &format!("    #{tag}");
    }
    line(
        p,
        Rect::from_min_max(
            pos2(meta_left, card.bottom() - 28.),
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
