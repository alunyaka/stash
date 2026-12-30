//! Dropping a note adds one tag. Moving a tag branch requires confirmation.
use super::*;
use crate::store::{tasks as task_tags, TagMove};
use stash::{location::TaskCounter, snippets};
use std::sync::Arc;

enum Drag {
    Tag {
        name: String,
        handle: bool,
    },
    Notes {
        ids: Arc<[i64]>,
        peek: bool,
        pin_query: Option<String>,
    },
}

fn begin(ctx: &Context, source: Drag) {
    ctx.data_mut(|data| data.remove::<(String, f64)>(Id::new("tag-drag-hover")));
    DragAndDrop::set_payload(ctx, source);
}

pub(super) fn note_source(app: &App, item: &crate::store::Entry, card: &Response, star: &Response) {
    // Capture the IDs at press time. A refresh can reorder the list mid-drag,
    // and a fast gesture can move and release before the next list frame.
    if !app.filter.hidden()
        && card.is_pointer_button_down_on()
        && !star.is_pointer_button_down_on()
        && card.ctx.input(|i| i.pointer.primary_pressed())
        && card.enabled()
        && can_change(app)
        && app.tag_menu.is_none()
    {
        let id = item.id;
        let reorder =
            item.pinned && app.selection.is_none() && app.rows.get(1).is_some_and(|n| n.pinned);
        if !reorder && app.catalog.tags.is_empty() {
            return;
        }
        let ids = if let Some(checked) = app.selection.as_ref().filter(|set| set.contains(&id)) {
            let mut ids: Vec<_> = checked.iter().copied().collect();
            ids.sort_unstable();
            ids.into()
        } else {
            Arc::from([id])
        };
        begin(
            &card.ctx,
            Drag::Notes {
                ids,
                peek: false,
                pin_query: reorder.then(|| app.query.clone()),
            },
        );
    }
}

// Returning to the list from the sidebar must still allow sorting, but never
// apply the gesture to a different query, a selection, or a stale source.
pub(super) fn dragged_pin(app: &App, ctx: &Context) -> Option<usize> {
    let drag = DragAndDrop::payload::<Drag>(ctx)?;
    let Drag::Notes {
        ids,
        pin_query: Some(query),
        ..
    } = drag.as_ref()
    else {
        return None;
    };
    if *query != app.query
        || !can_change(app)
        || !ctx.input(|i| i.focused && i.pointer.is_decidedly_dragging())
    {
        return None;
    }
    app.rows.iter().position(|r| r.id == ids[0] && r.pinned)
}

pub(super) fn dragging_notes(ctx: &Context) -> Option<Arc<[i64]>> {
    match DragAndDrop::payload::<Drag>(ctx).as_deref() {
        Some(Drag::Notes { ids, .. }) if ctx.input(|i| i.pointer.is_decidedly_dragging()) => {
            Some(ids.clone())
        }
        _ => None,
    }
}

// Keep the temporary sidebar visible while the cursor moves back out
// over its tag labels. The flag lives only for the duration of this drag.
pub(super) fn peek_sidebar(app: &App, ctx: &Context, rail: f32) -> bool {
    let source = DragAndDrop::payload::<Drag>(ctx);
    let Some(Drag::Notes {
        ids,
        peek,
        pin_query,
    }) = source.as_deref()
    else {
        return false;
    };
    if !can_change(app) || !ctx.input(|i| i.focused) {
        DragAndDrop::clear_payload(ctx);
        return false;
    }
    if app.catalog.tags.is_empty() {
        return false;
    }
    if *peek {
        return true;
    }
    if ctx.input(|i| i.pointer.primary_down() && i.pointer.is_decidedly_dragging()) {
        if ctx.pointer_hover_pos().is_some_and(|p| p.x < rail) {
            DragAndDrop::set_payload(
                ctx,
                Drag::Notes {
                    ids: ids.clone(),
                    peek: true,
                    pin_query: pin_query.clone(),
                },
            );
            return true;
        }
        if pin_query.is_none() {
            drag_label(
                ctx,
                "Перетащите к левому краю".into(),
                true,
                palette(ctx),
                None,
            );
        }
    }
    false
}

#[derive(Clone, Copy)]
struct Target {
    // Dropping on the heading moves a tag to the root.
    row: Option<usize>,
    rect: Rect,
    // For an expanded pinned branch the insertion line belongs below its children.
    branch_bottom: Option<f32>,
}

fn can_change(app: &App) -> bool {
    !app.editing()
        && !app.tasks.editing()
        && !app.edit_tags
        && !app.settings.open
        && app.confirm.is_none()
        && !app.moving()
}

pub(super) fn show(app: &mut App, ui: &mut Ui, colors: Palette) {
    let drag_kind = DragAndDrop::payload::<Drag>(ui.ctx());
    let moving_tag = matches!(drag_kind.as_deref(), Some(Drag::Tag { .. }))
        && ui.input(|i| i.pointer.is_decidedly_dragging());
    let sorting_tag = matches!(drag_kind.as_deref(), Some(Drag::Tag { handle: true, .. }));
    let assigning = dragging_notes(ui.ctx()).is_some()
        && (dragged_pin(app, ui.ctx()).is_none() || ui.rect_contains_pointer(ui.max_rect()));
    let mut target = None;
    let mut menu_shown = false;
    let mut tag = None;

    let height = ui.available_height();
    let gap = if height >= 490. { 16. } else { 8. };
    if height >= 1. {
        ScrollArea::vertical()
            .id_salt("tags")
            .min_scrolled_height(0.)
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if moving_tag || assigning {
                    scroll_at_edge(ui);
                }
                tag =
                    rows(app, ui, colors, &mut target, Part::Tasks, &mut menu_shown).or(tag.take());
                if tasks_expanded(ui) {
                    list::task_scopes(app, ui);
                }
                list::separator(ui, colors, gap);
                planner::sidebar(app, ui, colors);
                if !app.planner.places.is_empty() {
                    list::separator(ui, colors, gap);
                }
                if list::notes_start(app, ui, false, height >= 320.) {
                    tag = rows(
                        app,
                        ui,
                        colors,
                        &mut target,
                        Part::Snippets,
                        &mut menu_shown,
                    )
                    .or(tag.take());
                    if app.expanded_tags.contains(snippets::ROOT) {
                        tag = rows(
                            app,
                            ui,
                            colors,
                            &mut target,
                            Part::Languages,
                            &mut menu_shown,
                        )
                        .or(tag.take());
                    }
                    list::note_filters(app, ui, false);
                }

                list::files_link(app, ui, false);
                list::separator(ui, colors, gap);
                if moving_tag || assigning {
                    let (header, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), list::SECTION_HEIGHT),
                        Sense::hover(),
                    );
                    if moving_tag && !sorting_tag {
                        if ui.rect_contains_pointer(header) {
                            target = Some(Target {
                                row: None,
                                rect: header,
                                branch_bottom: None,
                            });
                        }
                        ui.painter().rect_filled(header, 7, colors.rail_hover);
                        ui.painter().text(
                            header.center(),
                            Align2::CENTER_CENTER,
                            format!("{}  В корень", icon::ARROW_BEND_UP_LEFT),
                            FontId::proportional(14.),
                            colors.rail_title,
                        );
                    } else {
                        ui.painter().text(
                            header.left_center() + vec2(10., 0.),
                            Align2::LEFT_CENTER,
                            if sorting_tag {
                                "ПОРЯДОК ТЕГОВ"
                            } else {
                                "ДОБАВИТЬ ТЕГ"
                            },
                            bold_font(11.5),
                            colors.rail_muted,
                        );
                    }
                } else {
                    list::tags_header(app, ui, colors);
                }

                search::pinned(app, ui, colors);
                tag = rows(app, ui, colors, &mut target, Part::Shared, &mut menu_shown)
                    .or(tag.take());
            });
    }
    if !menu_shown {
        app.tag_menu.take();
    }
    if let Some(query) = tag {
        if query == "#tasks" && !app.edit_tags {
            app.open_tasks();
            app.tasks.set_scope(tasks::Scope::Active);
        } else {
            app.tag_clicked(ui.ctx(), query);
        }
    }
    if let Some(source) = DragAndDrop::payload::<Drag>(ui.ctx()) {
        if !can_change(app) || !ui.input(|i| i.focused) {
            DragAndDrop::clear_payload(ui.ctx());
            return;
        }
        match source.as_ref() {
            Drag::Tag { name, handle } if moving_tag => {
                drag(app, ui, name, *handle, target, colors)
            }
            Drag::Notes { ids, .. } if assigning => drag_notes(app, ui, ids, target, colors),
            _ => {}
        }
    }
}

fn tasks_expanded(ui: &Ui) -> bool {
    ui.data(|data| data.get_temp(Id::new("tasks-open")))
        .unwrap_or_else(|| ui.clip_rect().height() >= 400.)
}

pub(crate) struct TagRow {
    part: Part,
    index: usize,
    depth: usize,
    pinned: bool,
}

// Keep drop targets and the searchable catalog in their original order.
// Build the visible order once per catalog refresh. The two permanent roots
// precede user pins. Languages in use come before the optional empty ones.
pub(crate) fn tag_rows(catalog: &crate::store::Catalog) -> Vec<TagRow> {
    let pins: std::collections::HashMap<_, _> = catalog
        .pinned_tags
        .iter()
        .filter(|name| !stash::tags::builtin(name))
        .enumerate()
        .map(|(i, name)| (name.as_str(), i))
        .collect();
    let snippet_group = pins.len();
    let unused = snippet_group + 1;
    let normal = unused + 1;
    let mut groups: Vec<Vec<TagRow>> = (0..=normal).map(|_| Vec::new()).collect();
    let mut stack = Vec::new();
    for (index, (name, count)) in catalog.tags.iter().enumerate() {
        let depth = name.matches('/').take(stash::tags::MAX_DEPTH - 1).count();
        stack.truncate(depth);
        let pin = pins.get(name.as_str());
        let (group, base) = if let Some(&group) = pin {
            (group, depth)
        } else if name.eq_ignore_ascii_case(snippets::ROOT) {
            (snippet_group, 0)
        } else if depth == 1 && *count == 0 && snippets::builtin(name) {
            (unused, 0)
        } else {
            stack.last().copied().unwrap_or((normal, 0))
        };
        groups[group].push(TagRow {
            part: part(name),
            index,
            depth: depth - base,
            pinned: pin.is_some(),
        });
        stack.push((group, base));
    }
    let mut result: Vec<_> = groups.into_iter().flatten().collect();
    result.sort_by_key(|row| row.part);
    result
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Tasks,
    Snippets,
    Languages,
    Shared,
}

fn part(path: &str) -> Part {
    if task_tags::builtin(path) {
        Part::Tasks
    } else if path.eq_ignore_ascii_case(snippets::ROOT) {
        Part::Snippets
    } else if snippets::is_snippet(path) {
        Part::Languages
    } else {
        Part::Shared
    }
}

/// Empty built-in languages remain available as drop targets and filters,
/// but only when explicitly requested. Common tags stay within easy reach.
fn languages_menu(ui: &mut Ui, c: Palette) -> bool {
    let id = Id::new("all-languages");
    let mut open = ui
        .data(|data| data.get_temp::<bool>(id))
        .unwrap_or_default();
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ui.spacing().interact_size.y));
    let button = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if button.clicked() {
        open = !open;
        ui.data_mut(|data| data.insert_temp(id, open));
    }
    let hot = button.hovered() || button.has_focus();
    list::rail_highlight(ui, id, rect, false, hot, c);
    let label = if open {
        "Скрыть пустые"
    } else {
        "Все языки"
    };
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    controls::glyph(
        ui.painter(),
        rect.left_center() + vec2(54., 0.),
        if open {
            icon::CARET_DOWN
        } else {
            icon::CARET_RIGHT
        },
        13.,
        c.rail_muted,
    );
    list::line(
        ui.painter(),
        Rect::from_min_max(rect.min + vec2(70., 0.), rect.max),
        label,
        FontId::proportional(13.),
        if hot { c.rail_title } else { c.rail_text },
    );
    open
}

fn rows(
    app: &mut App,
    ui: &mut Ui,
    colors: Palette,
    target: &mut Option<Target>,
    group: Part,
    menu_shown: &mut bool,
) -> Option<String> {
    let mut tag = None;
    let mut action = None;
    let enabled = can_change(app);
    let mut hidden_under = None;
    let mut show_unused = None;
    let mut in_target_branch = false;
    let reveal = if app
        .reveal_tag
        .as_ref()
        .is_some_and(|path| part(path) == group)
    {
        app.reveal_tag.take()
    } else {
        None
    };
    let shared = app.shared_tag().map(str::to_lowercase);
    let language = if matches!(app.page, Page::List | Page::Detail | Page::Compose) {
        app.snippet_scope().map(str::to_lowercase)
    } else {
        None
    };
    let start = app.tag_rows.partition_point(|row| row.part < group);
    let end = app.tag_rows.partition_point(|row| row.part <= group);
    let rows = &app.tag_rows[start..end];
    for (
        position,
        &TagRow {
            index,
            depth,
            pinned,
            ..
        },
    ) in rows.iter().enumerate()
    {
        let (name, count) = &app.catalog.tags[index];
        if group == Part::Languages
            && *count == 0
            && snippets::builtin(name)
            && !*show_unused.get_or_insert_with(|| languages_menu(ui, colors))
        {
            continue;
        }
        if hidden_under.is_some_and(|level| depth > level) {
            continue;
        }
        let path = name.to_lowercase();
        let parent = matches!(group, Part::Tasks | Part::Snippets)
            || rows
                .get(position + 1)
                .is_some_and(|next| next.depth > depth);
        let expanded = if group == Part::Tasks {
            tasks_expanded(ui)
        } else {
            app.expanded_tags.contains(&path)
        };
        hidden_under = (parent && !expanded).then_some(depth);
        let selected = match group {
            Part::Tasks => {
                app.task_filter()
                    && app.tasks.place().is_none()
                    && (!expanded || app.tasks.scope() == tasks::Scope::Active)
            }
            Part::Shared => shared.as_ref() == Some(&path),
            Part::Snippets | Part::Languages => {
                language.as_ref() == Some(&path)
                    || group == Part::Snippets && language.is_some() && !expanded
            }
        };
        let inset = usize::from(matches!(group, Part::Snippets | Part::Languages));
        let indent = (depth + inset).min(5) as f32 * 14.;
        let height = ui.spacing().interact_size.y;
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        if reveal.as_ref() == Some(&path) {
            ui.scroll_to_rect(area, None);
        }
        if depth == 0 {
            in_target_branch = false;
        } else if in_target_branch {
            if let Some(bottom) = target.as_mut().and_then(|t| t.branch_bottom.as_mut()) {
                *bottom = area.bottom().min(ui.clip_rect().bottom());
            }
        }
        if !ui.is_rect_visible(area) {
            continue;
        }
        let builtin = stash::tags::builtin(name);
        let root = matches!(group, Part::Tasks | Part::Snippets);
        let over = ui.rect_contains_pointer(area);
        if over {
            in_target_branch = pinned;
            *target = Some(Target {
                row: Some(index),
                rect: area.intersect(ui.clip_rect()),
                branch_bottom: pinned.then_some(area.bottom().min(ui.clip_rect().bottom())),
            });
        }
        let mut label = area;
        let mut arrow_response = None;
        let mut glyph = if app.catalog.has_children(index) {
            icon::FOLDER_SIMPLE
        } else {
            icon::HASH
        };
        if parent {
            label.min.x += indent + 19.;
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
                icon::FOLDER_OPEN
            } else {
                icon::FOLDER_SIMPLE
            };
            if arrow.clicked() {
                if group == Part::Tasks {
                    ui.data_mut(|d| d.insert_temp(Id::new("tasks-open"), !expanded));
                } else if !app.expanded_tags.remove(&path) {
                    app.expanded_tags.insert(path.clone());
                }
            }
            arrow_response = Some(arrow);
        }
        let id = Id::new(("filter-tag", name));
        let overdue = group == Part::Tasks && app.counters.tasks == TaskCounter::Overdue;
        let number = match group {
            Part::Tasks => match app.counters.tasks {
                TaskCounter::Hidden => None,
                TaskCounter::Overdue => Some(app.tasks.overdue_count(ui.ctx())).filter(|n| *n > 0),
                TaskCounter::BySection => Some(app.tasks.open_count()),
            },
            Part::Snippets | Part::Languages => {
                (app.counters.snippets && (root || *count > 0)).then_some(*count)
            }
            Part::Shared => (app.counters.tags && *count > 0).then_some(*count),
        };
        let badge = number.map(|n| {
            let color = if overdue {
                colors.rail_accent
            } else if selected {
                colors.rail_text
            } else {
                colors.rail_muted
            };
            ui.painter()
                .layout_no_wrap(n.to_string(), FontId::proportional(12.), color)
        });
        let gutter = badge.as_ref().map_or(8., |text| text.size().x + 18.);
        let grip = Rect::from_center_size(
            area.right_center() - vec2((gutter + 11.).max(35.), 0.),
            vec2(22., height),
        );
        let grip_hot = pinned && enabled && ui.rect_contains_pointer(grip);
        let sense = if builtin {
            Sense::click()
        } else {
            Sense::click_and_drag()
        };
        let row = ui.interact(label, id, sense).on_hover_cursor(if grip_hot {
            CursorIcon::Grab
        } else {
            CursorIcon::PointingHand
        });
        if !builtin
            && enabled
            && row.enabled()
            && row.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.primary_pressed())
            && app.tag_menu.is_none()
        {
            begin(
                ui.ctx(),
                Drag::Tag {
                    name: name.clone(),
                    handle: grip_hot,
                },
            );
        }
        if row.clicked() {
            if group == Part::Tasks {
                ui.data_mut(|d| d.insert_temp(Id::new("tasks-open"), true));
            } else if root && !selected {
                app.expanded_tags.insert(path);
            }
            tag = Some(format!("#{name}"));
        }
        let arrow_hot = arrow_response
            .as_ref()
            .is_some_and(|r| r.hovered() || r.has_focus());
        let hovered = row.hovered()
            || row.has_focus()
            || arrow_hot
            || (over && dragging_notes(ui.ctx()).is_some());
        let mut menu_here = false;
        if !DragAndDrop::has_payload_of_type::<Drag>(ui.ctx()) {
            if enabled && !builtin {
                for part in std::iter::once(&row).chain(arrow_response.as_ref()) {
                    if let Some(choice) =
                        tag_actions::context_menu(&mut app.tag_menu, part, colors, pinned)
                    {
                        action = Some((choice, name.clone()));
                    }
                    menu_here |= app.tag_menu.as_ref().is_some_and(|root| root.id == part.id);
                }
                *menu_shown |= menu_here;
            }
            if app.tag_menu.is_none() {
                row.on_hover_ui(|ui| {
                    // The initial tooltip estimate can overlap the next row and
                    // swallow a drag. Resolve its final bounds in this frame.
                    if ui.is_sizing_pass() {
                        ui.ctx().request_discard("Measure sidebar tag hint");
                    }
                    if app.edit_tags {
                        ui.label("Для изменения тега сначала завершите правку тегов записи");
                    } else if grip_hot {
                        ui.label("Перетащите за булавку, чтобы изменить порядок тегов");
                    } else {
                        let hint = if group == Part::Tasks {
                            "Перетащите сюда запись, чтобы превратить её в задачу"
                        } else if root {
                            "Перетащите сюда запись, чтобы определить язык автоматически"
                        } else if name.eq_ignore_ascii_case("snippets/text") {
                            "Перетащите сюда запись, чтобы сохранить её как текст без подсветки"
                        } else if builtin {
                            "Перетащите сюда запись для подсветки кода на этом языке"
                        } else if pinned {
                            "К краю строки — изменить порядок, в центр — вложить тег"
                        } else {
                            "Перетащите для переноса или нажмите правой кнопкой для изменения"
                        };
                        ui.label(format!("#{name}\n{hint}"));
                        if overdue && number.is_some() {
                            ui.label("Счётчик показывает только просроченные задачи");
                        }
                        if !builtin {
                            ui.label("Щелчок — обзор тега. Ctrl+щелчок — фильтр в разделе");
                        }
                    }
                });
            }
        }
        let p = ui.painter();
        list::rail_highlight(ui, id, area, selected, hovered || menu_here, colors);
        let icon_color = if group == Part::Tasks {
            if Rgba::from(colors.rail).intensity() < 0.5 {
                Color32::from_rgb(152, 189, 217)
            } else {
                Color32::from_rgb(74, 109, 147)
            }
        } else if selected {
            colors.rail_accent
        } else if hovered {
            colors.rail_title
        } else {
            theme::mix(colors.rail_text, colors.rail_muted, 25)
        };
        if parent {
            let center = area.left_center() + vec2(indent + 9., 0.);
            if arrow_hot {
                p.rect_filled(
                    Rect::from_center_size(center, vec2(19., 22.)),
                    6,
                    theme::mix(colors.rail_hover, colors.rail_title, 14),
                );
            }
            controls::glyph(
                p,
                center,
                if expanded {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                },
                12.,
                colors.rail_muted,
            );
        }
        // Reserve the same gutter on every level, including leaves.
        let x = indent + 26.;
        let mark = if group == Part::Tasks {
            tag_icons::Mark::Glyph(icon::CHECK_CIRCLE)
        } else if group == Part::Snippets {
            tag_icons::Mark::Glyph(icon::CODE)
        } else {
            tag_icons::get(ui.ctx(), name).unwrap_or(tag_icons::Mark::Glyph(glyph))
        };
        mark.paint(
            ui,
            area.left_center() + vec2(x, 0.),
            if group == Part::Tasks { 17. } else { 15.5 },
            icon_color,
        );
        let leaf = if group == Part::Tasks {
            "Задачи"
        } else if group == Part::Snippets {
            "Сниппеты"
        } else if builtin {
            let key = name.rsplit('/').next().unwrap_or(name);
            snippets::SYNTAXES
                .iter()
                .find(|(id, _)| id.eq_ignore_ascii_case(key))
                .map_or(key, |(_, title)| *title)
        } else if pinned {
            if grip_hot {
                p.rect_filled(
                    grip.shrink2(vec2(0., 3.)),
                    6,
                    theme::mix(colors.rail, colors.rail_accent, 20),
                );
            }
            controls::glyph(p, grip.center(), icon::PUSH_PIN, 14., colors.rail_accent);
            let full_width = p
                .layout_no_wrap(name.clone(), bold_font(14.5), icon_color)
                .size()
                .x;
            if full_width > grip.left() - area.left() - x - 22. {
                name.rsplit('/').next().unwrap_or(name)
            } else {
                name.as_str()
            }
        } else {
            name.splitn(stash::tags::MAX_DEPTH, '/')
                .last()
                .filter(|s| !s.is_empty())
                .unwrap_or(name)
        };
        let size = if group == Part::Tasks && area.width() >= 169. {
            14.
        } else {
            13.
        };
        let gutter = if pinned {
            area.right() - grip.left() + 2.
        } else {
            gutter
        };
        list::line(
            p,
            Rect::from_min_max(area.min + vec2(x + 16., 0.), area.max - vec2(gutter, 0.)),
            leaf,
            if selected || group == Part::Tasks {
                bold_font(size)
            } else {
                FontId::proportional(size)
            },
            if selected || hovered {
                colors.rail_title
            } else if *count == 0 && !root {
                colors.rail_muted
            } else {
                colors.rail_text
            },
        );
        if let Some(badge) = badge {
            let y = label_top(p, area.center().y, FontId::proportional(12.));
            let pos = pos2(area.right() - 8. - badge.size().x, y);
            p.galley(pos, badge, colors.rail_muted);
        }
    }
    if let Some((choice, source)) = action {
        choice.open(app, source);
    }
    tag
}

pub(super) fn scroll_at_edge(ui: &Ui) {
    let Some(mut pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let view = ui.clip_rect();
    // Dragging through the fixed footer should still reveal more tags.
    if pos.y > view.bottom() && pos.y <= ui.ctx().screen_rect().bottom() {
        pos.y = view.bottom();
    }
    if !view.contains(pos) {
        return;
    }
    // Stop before the centre of a fully visible target: moving from the
    // footer back onto it must not scroll the next tag under the pointer.
    let edge = 15_f32
        .min(ui.spacing().interact_size.y * 0.45)
        .min(view.height() / 3.);
    let speed = (edge - (pos.y - view.top())).max(0.) - (edge - (view.bottom() - pos.y)).max(0.);
    if speed != 0. {
        let dy = speed * 18. * ui.input(|i| i.stable_dt.min(0.03));
        ui.scroll_with_delta_animation(vec2(0., dy), style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

fn drag_notes(app: &mut App, ui: &Ui, ids: &[i64], target: Option<Target>, colors: Palette) {
    let ctx = ui.ctx();
    let released = ctx.input(|i| i.pointer.primary_released());
    if released {
        if let Some(index) = target.and_then(|t| t.row) {
            DragAndDrop::clear_payload(ctx);
            let path = app.catalog.tags[index].0.clone();
            let unused = app.catalog.tags[index].1 == 0 && snippets::builtin(&path);
            app.add_tag_to_entries(ids, &path);
            if unused {
                // First use lifts this language above the remaining empty ones.
                app.reveal_tag = Some(path.to_lowercase());
            }
            ctx.request_repaint();
        }
        return;
    }
    if dragging_notes(ctx).is_none() {
        return;
    }
    let total = ids.len();
    let mut text = if total > 1 {
        format!("Выбрано {total}  ·  Перетащите на тег")
    } else {
        "Перетащите на тег".to_owned()
    };
    let mut expand = None;
    if let Some(Target {
        row: Some(index),
        rect,
        ..
    }) = target
    {
        let path = &app.catalog.tags[index].0;
        let key = path.to_lowercase();
        let existing = app
            .rows
            .iter()
            .filter(|e| ids.binary_search(&e.id).is_ok())
            .filter(|e| e.tags.iter().any(|tag| tag.to_lowercase() == key))
            .count();
        let outline = if existing == total {
            text = format!("{}  Уже есть #{path}", icon::CHECK);
            colors.rail_muted
        } else {
            text = if task_tags::builtin(path) {
                format!("{}  Превратить в задачу", icon::CHECK_SQUARE)
            } else if snippets::builtin(path) {
                format!("{}  Назначить #{path}", icon::CODE_BLOCK)
            } else {
                format!("{}  Добавить #{path}", icon::PLUS)
            };
            colors.rail_accent
        };
        if total > 1 {
            if existing > 0 && existing < total {
                text.push_str(&format!("  ·  {} из {total}", total - existing));
            } else {
                text.push_str(&format!("  ·  {}", list::note_count(total)));
            }
        }
        ui.painter()
            .rect_stroke(rect, 7, Stroke::new(1.5_f32, outline), StrokeKind::Inside);
        if app.catalog.has_children(index) && !app.expanded_tags.contains(&key) {
            expand = Some(key);
        }
    }
    hover_branch(app, ctx, expand);
    drag_label(ctx, text, true, colors, target.map(|t| t.rect));
}

// A drop exactly on the middle of another pin moves into that pin's position.
pub(super) fn insert_after(y: f32, rect: Rect, down: bool) -> bool {
    let distance = y - rect.center().y;
    if distance.abs() < 2. {
        down
    } else {
        distance > 0.
    }
}

pub(super) fn insertion_line(ui: &Ui, rect: Rect, y: f32, color: Color32) {
    let p = ui.painter();
    p.hline(
        rect.left() + 4. ..=rect.right() - 2.,
        y,
        Stroke::new(2_f32, color),
    );
    p.circle_filled(pos2(rect.left() + 4., y), 3.5, color);
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
}

fn drag(
    app: &mut App,
    ui: &Ui,
    source: &str,
    handle: bool,
    target: Option<Target>,
    colors: Palette,
) {
    let ctx = ui.ctx();
    let released = ctx.input(|i| i.pointer.button_released(PointerButton::Primary));
    let mut text = format!("#{source}");
    let mut valid = true;
    let mut expand = None;
    // Dragging the pin itself is always order-only. With the label, leave the
    // middle of the target available for the existing move/merge gesture.
    if let Some(Target {
        row: Some(index),
        rect,
        branch_bottom: Some(bottom),
    }) = target
    {
        let y = ctx.pointer_hover_pos().map_or(rect.center().y, |p| p.y);
        let edge = (y - rect.center().y).abs() >= rect.height() * 0.25;
        let pins = &app.catalog.pinned_tags;
        if let Some(from) = pins
            .iter()
            .position(|t| t == source)
            .filter(|_| handle || edge)
        {
            let name = &app.catalog.tags[index].0;
            let to = pins.iter().position(|t| t == name).unwrap();
            let after = insert_after(y, rect, from < to);
            if from != to {
                if released {
                    let name = name.clone();
                    app.reorder_tag_pin(source, &name, after);
                    ctx.request_repaint();
                } else {
                    insertion_line(
                        ui,
                        rect,
                        if after { bottom } else { rect.top() },
                        colors.rail_accent,
                    );
                    drag_label(ctx, text, true, colors, Some(rect));
                }
            }
            hover_branch(app, ctx, None);
            return;
        }
    }
    if handle {
        if !released {
            drag_label(ctx, "К закреплённому тегу".into(), true, colors, None);
        }
        return;
    }
    if let Some(target) = target {
        let parent = target.row.map_or("", |i| app.catalog.tags[i].0.as_str());
        if source != parent {
            let result = app.catalog.tag_move(source, parent);
            if released {
                match result {
                    Ok(plan) => app.confirm = Some(Confirm::MoveOrMergeTag(plan)),
                    Err(error) => app.say(&error.to_string()),
                }
                ctx.request_repaint();
                return;
            }
            let outline = match result {
                Ok(plan) => {
                    text = if plan.is_merge() {
                        format!("{}  Объединить с #{}", icon::ARROWS_MERGE, plan.to())
                    } else {
                        format!("{}  #{}", icon::ARROW_BEND_DOWN_RIGHT, plan.to())
                    };
                    colors.rail_accent
                }
                Err(e) => {
                    valid = false;
                    text = format!("{}  {e}", icon::PROHIBIT);
                    colors.red
                }
            };
            ui.painter().rect_stroke(
                target.rect,
                7,
                Stroke::new(1.5_f32, outline),
                StrokeKind::Inside,
            );
            if let Some(i) = target.row {
                // Hovering can still reveal a deeper target before dropping.
                if snippets::is_snippet(parent) == snippets::is_snippet(source)
                    && app.catalog.has_children(i)
                    && !app.expanded_tags.contains(&parent.to_lowercase())
                {
                    expand = Some(parent.to_lowercase());
                }
            }
        }
    }
    hover_branch(app, ctx, expand);
    if !released {
        drag_label(ctx, text, valid, colors, target.map(|t| t.rect));
    }
}

fn hover_branch(app: &mut App, ctx: &Context, expand: Option<String>) {
    let timer = Id::new("tag-drag-hover");
    if let Some(path) = expand {
        let now = ctx.input(|i| i.time);
        let elapsed = ctx.data_mut(|data| {
            let entry = data.get_temp_mut_or_default::<(String, f64)>(timer);
            if entry.0 != path {
                *entry = (path.clone(), now);
            }
            now - entry.1
        });
        if elapsed >= 0.6 {
            app.expanded_tags.insert(path);
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(0.6 - elapsed));
        }
    } else {
        ctx.data_mut(|data| data.remove::<(String, f64)>(timer));
    }
}

fn drag_label(ctx: &Context, text: String, valid: bool, colors: Palette, target: Option<Rect>) {
    ctx.set_cursor_icon(if valid {
        CursorIcon::Grabbing
    } else {
        CursorIcon::NotAllowed
    });
    if let Some(pos) = ctx.pointer_hover_pos() {
        // Painter-only overlay so the cursor can still hit every target.
        let p = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("tag-drag-label")));
        let font = FontId::proportional(14.);
        let ink = if valid { colors.accent } else { colors.red };
        let width = p
            .layout_no_wrap(text.clone(), font.clone(), ink)
            .size()
            .x
            .min(400.)
            + 24.;
        let size = vec2(width, 34.);
        let bottom_right = ctx.screen_rect().max - size - vec2(5., 5.);
        // Keep the labels of adjacent tags visible when picking a target.
        let anchor = target.map_or(pos + vec2(16., 18.), |r| {
            r.right_center() + vec2(18., -size.y * 0.5)
        });
        let rect = Rect::from_min_size(anchor.min(bottom_right), size);
        p.rect_filled(rect, 8, colors.panel);
        p.rect_stroke(rect, 8, Stroke::new(1_f32, ink), StrokeKind::Inside);
        list::line(&p, rect.shrink2(vec2(12., 0.)), &text, font, ink);
    }
}

pub(super) fn confirm(app: &mut App, ctx: &Context, plan: TagMove) {
    let colors = palette(ctx);
    let count = plan.count();
    let merge = plan.is_merge();
    let (id, title, action) = if merge {
        ("merge-tags", "Объединить теги?", "Объединить")
    } else {
        ("move-tag", "Перенести тег?", "Перенести")
    };
    let mut apply = false;
    let mut cancel = false;
    let response = Modal::new(Id::new(id))
        .frame(border(colors).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(410.);
            ui.label(bold(title, 20.));
            ui.add_space(4.);
            Frame::new()
                .fill(colors.pale)
                .inner_margin(12)
                .corner_radius(9)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical().max_height(104.).show(ui, |ui| {
                        let before = format!("#{}", plan.from());
                        let after = format!("{}  #{}", icon::ARROW_BEND_DOWN_RIGHT, plan.to());
                        ui.add(Label::new(RichText::new(before).color(colors.muted)).wrap());
                        ui.add(Label::new(RichText::new(after).color(colors.accent)).wrap());
                    });
                });
            if merge {
                ui.label(format!(
                    "Тег с таким путём уже есть. Записей и файлов для обновления — {count}."
                ));
                if app.catalog.is_parent(plan.from()) {
                    ui.label("Вложенные теги сохранятся, одноимённые объединятся.");
                }
                ui.label(small(
                    "Если оба тега уже назначены, останется один. В тексте Stash сохранит первое вхождение."
                ).color(colors.muted));
            } else {
                ui.label(format!(
                    "Записей и файлов в ветке — {count}. Stash обновит пути всех её тегов, в том числе в тексте заметок."
                ));
            }
            ui.add_space(5.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 35.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    apply = primary(ui, action).clicked();
                    cancel = button(ui, "Отмена").clicked();
                },
            );
        });
    if cancel || response.should_close() {
        app.confirm = None;
    } else if apply || (!merge && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))) {
        app.confirm_action(ctx, Confirm::MoveOrMergeTag(plan));
    }
}
