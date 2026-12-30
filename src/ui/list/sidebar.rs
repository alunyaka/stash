use super::*;

fn rail_button(ui: &Ui, center: Pos2, icon: &str, hint: &str, c: Palette) -> bool {
    let size = Vec2::splat(28.);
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
}

fn sidebar_header(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool, c: Palette) {
    let planner = app.task_filter();
    if planner && !can_expand {
        return;
    }
    let size = Vec2::splat(28.);
    let (_, mut row) = ui.allocate_space(vec2(ui.available_width(), size.y));
    if can_expand {
        let center = if narrow {
            row.center()
        } else {
            row.left_center() + vec2(if planner { 14. } else { 19. }, 0.)
        };
        if rail_button(
            ui,
            center,
            icon::SIDEBAR,
            if narrow {
                "Развернуть панель"
            } else {
                "Свернуть панель"
            },
            c,
        ) {
            app.collapsed = !app.collapsed;
        }
        if planner {
            return;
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
    if rail_button(ui, settings, icon::SLIDERS_HORIZONTAL, "Настройки", c) {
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
        ui.painter()
            .rect_filled(rect, if rect.height() <= 26. { 6 } else { 8 }, fill);
    }
}

pub(in crate::ui) const SECTION_HEIGHT: f32 = 28.;

pub(in crate::ui) fn tags_header(app: &mut App, ui: &mut Ui, c: Palette) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), SECTION_HEIGHT));
    let mut title = rect;
    title.max.x -= 36.;
    let response = ui.interact(title, ui.make_persistent_id("fold-tags"), Sense::click());
    let hot = response.hovered() || response.has_focus();
    let shared = |s: &str| !snippets::is_snippet(s) && !crate::store::tasks::builtin(s);
    let expand = !app.expanded_tags.iter().any(|s| shared(s));
    if response.clicked() {
        if expand {
            for (i, (tag, _)) in app.catalog.tags.iter().enumerate() {
                if shared(tag) && app.catalog.has_children(i) {
                    app.expanded_tags.insert(tag.to_lowercase());
                }
            }
        } else {
            app.expanded_tags.retain(|s| !shared(s));
        }
    }
    let hint = if expand {
        "Развернуть все вложенные теги"
    } else {
        "Свернуть все вложенные теги"
    };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
    rail_highlight(ui, response.id, title, false, hot, c);
    if hot {
        controls::glyph(
            ui.painter(),
            rect.left_center() + vec2(7., 0.),
            if expand {
                icon::CARET_DOWN
            } else {
                icon::CARET_UP
            },
            13.,
            c.rail_title,
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint);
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
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Rail,
    Main,
    Child,
    Section,
    Planner { narrow: bool },
}

enum NavIcon<'a> {
    Glyph(&'a str),
    Scope(tasks::Scope, usize),
}

impl<'a> From<&'a str> for NavIcon<'a> {
    fn from(glyph: &'a str) -> Self {
        Self::Glyph(glyph)
    }
}

const OVERDUE: Color32 = Color32::from_rgb(235, 65, 104);

fn overdue_badge(p: &Painter, label: &mut Rect, count: usize) {
    let font = bold_font(11.);
    let text = p.layout_no_wrap(count.to_string(), font.clone(), Color32::WHITE);
    let width = (text.size().x + 9.).max(19.);
    let center = label.right_center() - vec2(width / 2., 0.);
    let badge = Rect::from_center_size(center, vec2(width, 15.));
    p.rect_filled(badge, 8, OVERDUE);
    p.galley(
        pos2(center.x - text.size().x / 2., label_top(p, center.y, font)),
        text,
        Color32::WHITE,
    );
    label.max.x = badge.left() - 5.;
}

fn nav<'a>(
    ui: &mut Ui,
    icon: impl Into<NavIcon<'a>>,
    title: &str,
    count: Option<usize>,
    active: bool,
    level: Level,
) -> Response {
    let planner = matches!(level, Level::Planner { .. });
    let narrow = matches!(level, Level::Rail | Level::Planner { narrow: true });
    let colors = if planner {
        tasks::palette(ui.ctx())
    } else {
        palette(ui.ctx())
    };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ui.spacing().interact_size.y));
    let id = ui.make_persistent_id(("navigation", title));
    let mut hit = rect;
    if level == Level::Section {
        hit.min.x += 19.;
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
        _ if narrow => rect.center(),
        Level::Planner { .. } => rect.left_center() + vec2(14., 0.),
        Level::Child => rect.left_center() + vec2(40., 0.),
        _ => rect.left_center() + vec2(26., 0.),
    };
    let overdue = match icon.into() {
        NavIcon::Glyph(glyph) => {
            let ink = if planner && !hovered {
                colors.rail_muted
            } else {
                rail_ink(colors, glyph, active || hovered)
            };
            controls::glyph(
                p,
                center,
                glyph,
                if level == Level::Child { 15.5 } else { 17. },
                ink,
            );
            0
        }
        NavIcon::Scope(scope, overdue) => {
            planner::scope_icon(p, center, 14., scope, colors);
            overdue
        }
    };
    let response = if overdue > 0 {
        response.on_hover_text(format!("{title} · Просрочено: {overdue}"))
    } else {
        response
    };
    if narrow {
        if overdue > 0 {
            p.circle_filled(center + vec2(9., -6.), 3., OVERDUE);
            return response;
        }
        return response.on_hover_text(title);
    }
    let mut label = rect;
    label.min.x = center.x + if planner { 14. } else { 16. };
    label.max.x -= 8.;
    if let Some(count) = count {
        let font = FontId::proportional(12.);
        let y = label_top(p, rect.center().y, font.clone());
        let badge = p.text(
            pos2(rect.right() - 8., y),
            Align2::RIGHT_TOP,
            count,
            font,
            if active && !planner {
                colors.rail_text
            } else {
                colors.rail_muted
            },
        );
        label.max.x = badge.left() - 5.;
    }
    if overdue > 0 {
        overdue_badge(p, &mut label, overdue);
    }
    let size = if level == Level::Child || rect.width() < 169. {
        13.
    } else {
        14.
    };
    let font = if !planner && (active || level == Level::Section) {
        bold_font(size)
    } else {
        FontId::proportional(size)
    };
    let text = if active || hovered {
        colors.rail_title
    } else {
        colors.rail_text
    };
    line(p, label, title, font.clone(), text);
    if overdue == 0 && p.layout_no_wrap(title.to_owned(), font, text).size().x > label.width() {
        response.on_hover_text(title)
    } else {
        response
    }
}

/// Keep the small scheduling marks legible on the dark rail of light themes.
fn rail_ink(c: Palette, glyph: &str, hot: bool) -> Color32 {
    let dark = Rgba::from(c.rail).intensity() < 0.5;
    let tint = |bright, dim| if dark { bright } else { dim };
    match glyph {
        icon::NOTE => c.rail_accent,
        icon::CHECK_CIRCLE => tint(
            Color32::from_rgb(149, 188, 250),
            Color32::from_rgb(53, 101, 175),
        ),
        icon::PAPERCLIP => tint(
            Color32::from_rgb(148, 212, 201),
            Color32::from_rgb(28, 128, 119),
        ),
        _ if hot => c.rail_accent,
        _ => c.rail_text,
    }
}

fn section_arrow(ui: &Ui, response: &Response, key: &str, default: bool) -> bool {
    let id = Id::new(("fold-section", key));
    let mut open = ui.data(|data| data.get_temp(id)).unwrap_or(default);
    let rect = Rect::from_min_max(
        response.rect.min - vec2(19., 0.),
        response.rect.left_bottom(),
    );
    let arrow = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if open {
            "Свернуть"
        } else {
            "Развернуть"
        });
    if arrow.clicked() || response.clicked() && !open {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let c = palette(ui.ctx());
    controls::glyph(
        ui.painter(),
        rect.center(),
        if open {
            icon::CARET_DOWN
        } else {
            icon::CARET_RIGHT
        },
        12.,
        if arrow.hovered() {
            c.rail_title
        } else {
            c.rail_muted
        },
    );
    open
}

fn notes_active(app: &App) -> bool {
    !app.task_filter() && matches!(app.page, Page::List | Page::Detail | Page::Compose)
}

fn note_filter(app: &mut App, ui: &mut Ui, level: Level, filter: Filter) {
    let (title, glyph, count) = match filter {
        Filter::Starred => ("Избранное", icon::STAR, app.catalog.starred),
        Filter::Articles => ("Статьи", icon::NEWSPAPER, app.articles.len()),
        Filter::Untagged => ("Без тегов", icon::TAG, app.catalog.untagged),
        Filter::Snippets => ("Сниппеты", icon::CODE, app.catalog.snippets),
        _ => return,
    };
    if nav(
        ui,
        glyph,
        title,
        app.counters.entries.then_some(count),
        notes_active(app) && app.filter == filter,
        level,
    )
    .clicked()
    {
        app.select_filter(filter);
    }
}

pub(in crate::ui) fn notes_start(app: &mut App, ui: &mut Ui, rail: bool, expanded: bool) -> bool {
    let notes = nav(
        ui,
        icon::NOTE,
        "Заметки",
        app.counters.entries.then_some(app.catalog.count),
        notes_active(app)
            && matches!(app.filter, Filter::All | Filter::Notes)
            && app.shared_tag().is_none()
            && app.snippet_scope().is_none(),
        if rail { Level::Rail } else { Level::Section },
    );
    if notes.clicked() && !app.edit_tags {
        app.open_notes()
    }
    let open = rail || section_arrow(ui, &notes, "notes", expanded);
    if open {
        note_filter(
            app,
            ui,
            if rail { Level::Rail } else { Level::Child },
            Filter::Starred,
        );
    }
    open
}

pub(in crate::ui) fn note_filters(app: &mut App, ui: &mut Ui, rail: bool) {
    for filter in [Filter::Articles, Filter::Untagged] {
        note_filter(
            app,
            ui,
            if rail { Level::Rail } else { Level::Child },
            filter,
        );
    }
}

/// Planner links are peers. The two library links stay visible even when
/// projects fill the scroll area.
fn planner_sidebar(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool, c: Palette) {
    use stash::location::TaskCounter;
    let level = Level::Planner { narrow };
    app.tag_menu.take();
    ui.spacing_mut().item_spacing.y = 1.;
    ui.spacing_mut().interact_size.y = 24.;
    sidebar_header(app, ui, narrow, can_expand, c);
    ui.add_space(9.);
    // The divider and buttons line up with the 42-point planner toolbar.
    let controls = if narrow { 58. } else { 29. };
    let links = 2. * (ui.spacing().interact_size.y + ui.spacing().item_spacing.y);
    let height = (ui.available_height() - links - 18. - controls).max(0.);
    ScrollArea::vertical()
        .id_salt("planner-lists")
        .min_scrolled_height(0.)
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // A project pill filters that project only. An explicit tag
            // from the shared overview still applies across schedule lists.
            let in_project = app.tasks.place().is_some();
            for (scope, title) in tasks::SCOPES {
                if matches!(scope, tasks::Scope::Active | tasks::Scope::Place(_)) {
                    continue;
                }
                if scope == tasks::Scope::Done {
                    ui.add_space(12.);
                }
                let count = (app.counters.tasks == TaskCounter::BySection)
                    .then(|| {
                        app.tasks
                            .scope_count(scope, if in_project { "" } else { &app.tasks.tag })
                    })
                    .filter(|n| *n > 0);
                let overdue =
                    if scope == tasks::Scope::Today && app.counters.tasks != TaskCounter::Hidden {
                        app.tasks.overdue_count(ui.ctx())
                    } else {
                        0
                    };
                if nav(
                    ui,
                    NavIcon::Scope(scope, overdue),
                    title,
                    count,
                    app.tasks.scope() == scope,
                    level,
                )
                .clicked()
                {
                    app.open_tasks();
                    if in_project {
                        app.tasks.tag.clear();
                    }
                    app.tasks.set_scope(scope);
                }
            }
            if !narrow && !app.planner.places.is_empty() {
                ui.add_space(13.);
                planner::sidebar(app, ui, c);
            }
        });
    ui.add_space(3.);
    if nav(
        ui,
        icon::NOTE,
        "Заметки",
        app.counters.entries.then_some(app.catalog.count),
        false,
        level,
    )
    .clicked()
    {
        app.open_notes();
        ui.data_mut(|d| d.insert_temp(Id::new(("fold-section", "notes")), true));
    }
    if nav(
        ui,
        icon::PAPERCLIP,
        "Файлы",
        app.counters.files.then_some(app.catalog.files),
        false,
        level,
    )
    .clicked()
    {
        app.open_files();
        ui.data_mut(|d| d.insert_temp(Id::new(("fold-section", "files")), true));
    }
    let (_, divider) = ui.allocate_space(vec2(ui.available_width(), 12.));
    ui.painter().hline(
        divider.left() - 10. ..=divider.right() + 10.,
        divider.center().y,
        Stroke::new(1_f32, mix(c.rail, c.rail_text, 11)),
    );
    let (_, mut row) = ui.allocate_space(vec2(ui.available_width(), 28.));
    let mut menu = row;
    if narrow {
        row = ui.allocate_space(vec2(ui.available_width(), 28.)).1;
    } else {
        menu.max.x -= 32.;
    }
    planner::add_menu(ui, menu, narrow, c);
    let settings = if narrow {
        row.center()
    } else {
        row.right_center() - vec2(14., 0.)
    };
    if rail_button(ui, settings, icon::SLIDERS_HORIZONTAL, "Настройки", c) {
        app.open_settings();
    }
}

pub(in crate::ui) fn separator(ui: &mut Ui, c: Palette, height: f32) {
    let (_, line) = ui.allocate_space(vec2(ui.available_width(), height));
    ui.painter().hline(
        line.left() + 8. ..=line.right() - 8.,
        line.center().y,
        Stroke::new(1_f32, mix(c.rail, c.rail_text, 14)),
    );
}

pub(in crate::ui) fn files_link(app: &mut App, ui: &mut Ui, rail: bool) {
    let files = nav(
        ui,
        icon::PAPERCLIP,
        "Файлы",
        app.counters.files.then_some(app.catalog.files),
        app.page == Page::Files,
        if rail { Level::Rail } else { Level::Section },
    );
    if files.clicked() {
        app.open_files();
    }
    if (rail
        || section_arrow(
            ui,
            &files,
            "files",
            matches!(app.page, Page::Files | Page::Gallery),
        ))
        && nav(
            ui,
            icon::IMAGES,
            "Изображения",
            app.counters.files.then_some(app.catalog.images),
            app.page == Page::Gallery,
            if rail { Level::Rail } else { Level::Child },
        )
        .clicked()
    {
        app.open_gallery();
    }
}

pub(super) fn sidebar(app: &mut App, ui: &mut Ui, narrow: bool, can_expand: bool, colors: Palette) {
    let h = ui.available_height();
    if app.task_filter() {
        planner_sidebar(app, ui, narrow, can_expand, colors);
        return;
    }
    let row = if narrow {
        (h / 13.).clamp(21., 35.)
    } else {
        (h / 25.).clamp(22., 34.)
    };
    ui.spacing_mut().item_spacing.y = 1.;
    ui.spacing_mut().interact_size.y = row;
    sidebar_header(app, ui, narrow, can_expand, colors);
    ui.add_space(if h > 580. { 10. } else { 4. });
    // Main navigation scrolls with the tree. Archive and Trash stay anchored
    // even with all six lists and a long branch of languages expanded.
    let footer = if h > 580. { 18. } else { 10. };
    let reserve = footer + 2. * (row + 1.) + 3.;
    let height = (ui.available_height() - reserve).max(0.);
    if narrow {
        if nav(
            ui,
            icon::CHECK_CIRCLE,
            "Задачи",
            None,
            app.task_filter(),
            Level::Rail,
        )
        .clicked()
        {
            app.return_to_planner();
        }
        notes_start(app, ui, true, true);
        note_filter(app, ui, Level::Rail, Filter::Snippets);
        note_filters(app, ui, true);
        files_link(app, ui, true);
        app.tag_menu.take();
        ui.add_space((ui.available_height() - reserve).max(0.));
    } else {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
        let mut tree = ui.new_child(UiBuilder::new().id_salt("sidebar-tree").max_rect(rect));
        tag_tree::show(app, &mut tree, colors);
    }
    separator(ui, colors, footer);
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
        if nav(
            ui,
            glyph,
            title,
            count,
            notes_active(app) && app.filter == filter,
            if narrow { Level::Rail } else { Level::Main },
        )
        .clicked()
        {
            app.select_filter(filter);
        }
    }
}
