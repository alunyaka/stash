use super::*;
use crate::store::{is_image, Entry, EntryKind, Filter, ShelfAction};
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

pub(super) fn short_date(ts: i64, today: chrono::NaiveDate) -> String {
    let Some(local) = DateTime::from_timestamp(ts, 0).map(|dt| dt.with_timezone(&Local)) else {
        return String::new();
    };
    if local.date_naive() == today {
        local.format("%H:%M").to_string()
    } else {
        task_date::label(Some(local.date_naive()), today)
    }
}

pub(super) fn syntax_label(syntax: &str) -> &str {
    snippets::SYNTAXES
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(syntax))
        .map_or(syntax, |(_, title)| *title)
}

mod rows;
pub(crate) use rows::RowLayout;
use rows::{row, RowState};
mod sidebar;
use sidebar::sidebar;
pub(super) use sidebar::{
    files_link, note_filters, notes_start, rail_highlight, separator, tags_header, SECTION_HEIGHT,
};

/// The heading and menu are shared by the entry list and the task filter.
pub(super) fn results_header(
    ui: &mut Ui,
    title: &str,
    create_hint: &str,
    menu: impl FnOnce(&mut Ui),
) -> bool {
    let c = palette(ui.ctx());
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
    let font = bold_font(if row.width() < 225. { 18. } else { 21.5 });
    let title_width = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font.clone(), c.ink)
        .size()
        .x;
    let mut heading = row;
    heading.max.x = (row.left() + title_width + 32.).min(row.right() - 38.);
    let button = ui
        .interact(heading, Id::new("list-heading"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    let popup = button.id.with("menu");
    if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    if button.hovered() || button.has_focus() || ui.memory(|m| m.is_popup_open(popup)) {
        ui.painter().rect_filled(heading, 8, c.pale);
    }
    let label = Rect::from_min_max(heading.min + vec2(4., 0.), heading.max - vec2(24., 0.));
    line(ui.painter(), label, title, font, c.ink);
    controls::glyph(
        ui.painter(),
        heading.right_center() - vec2(13., 0.),
        icon::CARET_DOWN,
        15.,
        c.muted,
    );
    popup_below_widget(ui, popup, &button, PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_width(237.);
        ui.spacing_mut().item_spacing.y = 2.;
        ui.spacing_mut().interact_size.y = 31.;
        menu(ui);
    });
    let action = Rect::from_center_size(row.right_center() - vec2(12., 0.), Vec2::splat(32.));
    let mut tools = ui.new_child(UiBuilder::new().max_rect(action));
    tool(&mut tools, icon::NOTE_PENCIL, create_hint, c.accent).clicked()
}

fn heading(app: &mut App, ui: &mut Ui, colors: Palette) {
    let title = match app.filter {
        Filter::All | Filter::Notes => "Заметки",
        Filter::Articles => "Статьи",
        Filter::Snippets => "Сниппеты",
        Filter::Starred => "Избранное",
        Filter::Untagged => "Без тегов",
        Filter::Archive => "Архив",
        Filter::Trash => "Корзина",
    };
    let hint = if app.has_draft() {
        "Продолжить черновик"
    } else if app.snippet_scope().is_some() {
        "Новый сниппет · Ctrl+N"
    } else {
        "Новая запись · Ctrl+N"
    };
    let create = results_header(ui, title, hint, |ui| {
        if !app.rows.is_empty()
            && !app.edit_tags
            && menu_button(ui, icon::CHECK_SQUARE_OFFSET, "Выбрать", colors.ink)
        {
            if app.page == Page::Compose {
                app.navigate(Page::List);
            }
            app.selection = Some(Default::default());
            ui.memory_mut(|m| m.surrender_focus(Id::new("query")));
        }
        if menu_button(
            ui,
            icon::MAGNIFYING_GLASS,
            "Поиск по библиотеке",
            colors.ink,
        ) {
            app.open_search(String::new());
        }
        if menu_button(ui, icon::COMMAND, "Команды · Ctrl+K", colors.ink) {
            app.commands(ui.ctx());
        }
    });
    if create {
        app.navigate(Page::Compose);
    }
}

fn search(app: &mut App, ui: &mut Ui, colors: Palette) {
    let id = Id::new("query");
    let focused = !app.query.is_empty() && ui.memory(|m| m.has_focus(id));
    let width = ui.available_width();
    let (rect, background) = ui.allocate_exact_size(
        vec2(width, 40.),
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
    controls::glyph(
        p,
        rect.left_center() + vec2(19., 0.),
        icon::MAGNIFYING_GLASS,
        19.,
        if focused { colors.accent } else { colors.muted },
    );
    if app.query.is_empty() && width > 180. {
        p.text(
            rect.right_center() - vec2(14., 0.),
            Align2::RIGHT_CENTER,
            "Ctrl+F",
            FontId::proportional(12.5),
            colors.muted,
        );
    }
    let mut field = ui.new_child(
        UiBuilder::new()
            .max_rect(
                rect - Margin {
                    left: 37,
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
            .hint_text(RichText::new("Поиск").size(15.).color(colors.muted))
            .font(FontId::proportional(15.)),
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
        controls::glyph(
            p,
            center,
            if mixed { icon::MINUS } else { icon::CHECK },
            15.,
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
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
    let label = "Готово";
    let action_width = 72.;
    let action = Rect::from_min_max(bar.right_top() - vec2(action_width, 0.), bar.max);
    let button = ui.interact(action, Id::new("select-notes"), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let p = ui.painter();
    let hover = hover_amount(ui, button.id, button.hovered() || button.has_focus());
    if hover > 0. {
        p.rect_filled(action, 7, colors.tint.gamma_multiply(hover));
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
    if button
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Завершить выбор · Esc")
        .clicked()
    {
        app.end_selection();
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

pub(super) fn divider(ui: &mut Ui, index: usize, colors: Palette) {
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

const MIN_READER: f32 = 354.;
const MIN_LIST: f32 = 222.;

pub(super) fn results_width(app: &mut App, ctx: &Context) -> f32 {
    let remaining = ctx.available_rect().width();
    panel_width(
        app,
        ctx,
        1,
        (remaining * 0.32).round().clamp(260., 387.),
        MIN_LIST,
        (remaining - MIN_READER).min(600.),
    )
}

pub fn show(app: &mut App, ctx: &Context) {
    let planner = app.task_filter();
    let colors = if planner {
        tasks::palette(ctx)
    } else {
        palette(ctx)
    };
    let bounds = ctx.available_rect();
    let width = bounds.width();
    // The planner is a single column, so its project and scheduling lists
    // still fit beside it at widths where the notebook needs its icon rail.
    let can_expand = width >= if planner { 620. } else { 910. };
    let narrow = !can_expand || app.collapsed;
    let full_rail = panel_width(
        app,
        ctx,
        0,
        (width * 0.161).round().clamp(195., 232.),
        176.,
        (width - if planner { 420. } else { MIN_LIST + MIN_READER }).min(390.),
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
            let margin = if planner {
                Margin::symmetric(10, 5)
            } else {
                Margin::same(10)
            };
            Frame::new()
                .inner_margin(margin)
                .show(ui, |ui| sidebar(app, ui, narrow, can_expand, colors));
            if !narrow {
                divider(ui, 0, colors);
            }
        });
    if app.task_filter()
        || matches!(
            app.page,
            Page::Gallery | Page::Files | Page::Tag | Page::Search
        )
    {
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
                        sidebar(app, ui, false, false, colors);
                    });
            });
    }
    let width = results_width(app, ctx);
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
                    left: 20,
                    right: 20,
                    top: 15,
                    bottom: 6,
                })
                .show(ui, |ui| {
                    // Never shift the list under a Ctrl/Shift click.
                    if app.selection.is_some() {
                        selection_bar(app, ui, colors);
                    } else {
                        heading(app, ui, colors);
                    }
                    ui.add_space(7.);
                    search(app, ui, colors);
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
                    if app.review_available() && !app.rows.is_empty() {
                        let label = if app.reviewing() {
                            "Завершить разбор"
                        } else if app.selection.is_some() {
                            "Разобрать выбранные"
                        } else {
                            "Разобрать"
                        };
                        if compact_button(ui, label)
                            .on_hover_text("Режим разбора · Ctrl+R")
                            .clicked()
                        {
                            app.toggle_review(ui.ctx());
                        }
                    }
                });
            let modifiers = selection_modifiers(ctx);
            let mut star_index = None;
            let mut complete = None;
            let mut tab = None;
            let mut pin_index = None;
            let mut shelf = None;
            let mut convert = None;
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
                            } else if app.filter == Filter::Articles && app.query.trim().is_empty()
                            {
                                "Здесь появятся статьи из Stash Clipper"
                            } else if app.catalog.count == 0 {
                                "Здесь появятся заметки"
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
                        let (response, star, check, toggle) = row(ui, app, i, state);
                        let item = &app.rows[i];
                        if let Some(task) = toggle {
                            complete = Some(task);
                            continue;
                        }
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
                            let marker = app.primary_task(item).map(|task| task.marker);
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
                                    marker,
                                ) {
                                    Some(NoteAction::Convert(kind)) => {
                                        convert = Some((item.id, kind))
                                    }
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
            if let Some(task) = complete {
                app.toggle_task(&task);
            } else if let Some((id, kind)) = convert {
                app.convert_entry(id, kind);
                ctx.request_repaint();
            } else if let Some((batch, id, action)) = shelf {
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
    let top = label_top(p, area.center().y, font.clone());
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = area.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.galley(pos2(area.left(), top), galley, color);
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
        controls::glyph(p, area.center(), icon::IMAGE, 24., colors.muted);
    }
}

pub(super) fn conversion_actions(
    ui: &mut Ui,
    target: stash::store::links::Target,
) -> Option<EntryKind> {
    use stash::store::links::Target;
    let current = match target {
        Target::Note(_) => EntryKind::Note,
        Target::Task(..) => EntryKind::Task,
        Target::Snippet(_) => EntryKind::Snippet,
        Target::File(..) => return None,
    };
    ui.separator();
    for (kind, glyph, label) in [
        (EntryKind::Note, icon::NOTE, "Преобразовать в заметку"),
        (
            EntryKind::Task,
            icon::CHECK_SQUARE,
            "Преобразовать в задачу",
        ),
        (EntryKind::Snippet, icon::CODE, "Преобразовать в сниппет"),
    ] {
        if kind == current {
            continue;
        }
        let button = ui.selectable_label(false, format!("{glyph}   {label}"));
        let clicked = button.clicked();
        if current == EntryKind::Task {
            button.on_hover_text(
                "Флажок и расписание основной задачи будут сняты. Подзадачи останутся в тексте.",
            );
        }
        if clicked {
            return Some(kind);
        }
    }
    None
}

enum NoteAction {
    Convert(EntryKind),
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
    task_marker: Option<usize>,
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
        } else if let Some(marker) = task_marker {
            Target::Task(item.id, marker)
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
        if !filter.hidden() && !item.body.trim().is_empty() {
            if let Some(kind) = conversion_actions(ui, target) {
                ui.close_menu();
                return Some(NoteAction::Convert(kind));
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

pub(super) fn menu_button(ui: &mut Ui, glyph: &str, label: &str, color: Color32) -> bool {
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
        format!("{action} в общем списке")
    }
}
