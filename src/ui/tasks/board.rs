//! The planner owns the whole workspace to the right of the navigation rail.
//! Only paint visible rows, plus the single variable-height open task.
use super::*;
use crate::ui::{planner, task_links};
use std::ops::Range;

mod card;
mod project;
mod tools;
pub(super) use card::{Detail, Inline};
pub(super) use project::{Composer, Heading};

pub(in crate::ui) fn board(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    if !app.moving() {
        tools::show(app, ctx, c);
    }
    CentralPanel::default()
        .frame(Frame::new().fill(c.panel))
        .show(ctx, |ui| {
            if app.moving() {
                return;
            }
            let area = ui.available_rect_before_wrap();
            if ui
                .interact(area, Id::new("planner-background"), Sense::click())
                .clicked()
            {
                app.tasks.target = None;
                app.tasks.detail = None;
            }
            let margin =
                ((area.width() - 770.) / 2.).max(((area.width() - 260.) * 0.175).clamp(14., 48.));
            let mut scroll = ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("agenda");
            if std::mem::take(&mut app.tasks.reset_scroll) {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let width = (ui.available_width() - 2. * margin).max(120.);
                let rect = Rect::from_min_size(
                    ui.next_widget_position() + vec2(margin, 0.),
                    vec2(width, 0.),
                );
                ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                    ui.set_width(width);
                    agenda(app, ui, area.height(), c);
                });
            });
        });
}

fn agenda(app: &mut App, ui: &mut Ui, height: f32, c: Palette) {
    let today = Local::now().date_naive();
    let (destination, add_heading) = header(&mut app.tasks, ui, c, &app.planner, &app.catalog.tags);
    if let Some(id) = destination {
        app.go_place(id);
        return;
    }
    if add_heading {
        project::add_heading(app);
    }
    if app.tasks.place().is_some() {
        project::intro(app, ui, c);
    }
    let reveal = app.tasks.select_result(today, &app.planner);
    let results = app.tasks.results.as_ref().unwrap().clone();
    if results.scope == Scope::Today && !results.schedule.is_empty() {
        schedule(app, ui, &results, c);
    }
    let selected = app
        .tasks
        .target
        .and(app.tasks.selected_index)
        .filter(|_| !app.tasks.collapsed);
    if results.indices.is_empty() && app.tasks.place().is_none() {
        ui.add_space(18.);
        ui.label(
            small(
                if !results.query.is_empty() || results.priority != 0 || !results.tag.is_empty() {
                    "Задачи не найдены"
                } else if results.scope == Scope::Done {
                    "Здесь будут выполненные задачи"
                } else {
                    "Здесь пока нет задач"
                },
            )
            .color(c.muted),
        );
    }
    for (group, range) in &results.groups {
        if let Section::Heading(id) = *group {
            if project::section(app, ui, id, c) {
                return;
            }
        } else {
            section_label(ui, *group, results.scope, today, c);
        }
        let expanded = selected.filter(|i| range.contains(i));
        let end = expanded.unwrap_or(range.end);
        if rows(app, ui, &results, range.start..end, reveal, c) {
            return;
        }
        if let Some(i) = expanded {
            let index = results.indices[i];
            let Some(task) = app.tasks.items.get(index).cloned() else {
                return;
            };
            let top = ui.next_widget_position();
            if card::draw(app, ui, &task, today, c) {
                return;
            }
            if reveal.is_some() {
                let height = (ui.next_widget_position().y - top.y).min(height * 0.85);
                ui.scroll_to_rect(
                    Rect::from_min_size(top, vec2(ui.available_width(), height)),
                    None,
                );
            }
            if rows(app, ui, &results, i + 1..range.end, reveal, c) {
                return;
            }
        }
    }
    project::footer(app, ui, c);
    ui.add_space(56.);
}

pub(super) fn header(
    view: &mut TaskView,
    ui: &mut Ui,
    c: Palette,
    planner: &Planner,
    tags: &[(String, usize)],
) -> (Option<i64>, bool) {
    let mut add = false;
    let place = view.place().and_then(|id| planner.place(id));
    let mut destination = None;
    let progress = place.filter(|p| p.project).map(|p| planner.progress(p.id));
    if let Some(area) = place.and_then(|p| p.area).and_then(|id| planner.place(id)) {
        ui.add_space(11.);
        ui.vertical_centered(|ui| {
            if ui
                .add(
                    Button::new(
                        RichText::new(format!("{}  {}", area.title, icon::CARET_UP_DOWN))
                            .size(13.)
                            .color(c.muted),
                    )
                    .frame(false)
                    .truncate(),
                )
                .clicked()
            {
                destination = Some(area.id);
            }
        });
        ui.add_space(18.);
    } else {
        ui.add_space(38.);
    }
    let label = place.map_or(SCOPES[view.scope.index()].1, |p| p.title.as_str());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        let size = if ui.available_width() < 300. {
            20.
        } else {
            23.
        };
        let (rect, hover) = ui.allocate_exact_size(vec2(size, size + 9.), Sense::hover());
        if let Some((done, total)) = progress {
            planner::ring(
                ui.painter(),
                rect.center(),
                size * 0.44,
                (done, total),
                c.accent,
            );
            let percent = (100 * done + total / 2)
                .checked_div(total)
                .unwrap_or_default();
            hover.on_hover_text(format!("{done} из {total} · {percent} %"));
        } else if place.is_some() {
            controls::glyph(ui.painter(), rect.center(), icon::CUBE, size, c.accent);
        } else {
            planner::scope_icon(ui.painter(), rect.center(), size, view.scope, c);
        }
        let tools = if view.priority > 0 { 83. } else { 36. };
        let max = (ui.available_width() - tools).max(26.);
        let title = ui
            .painter()
            .layout_no_wrap(label.into(), bold_font(size), c.ink);
        ui.add_sized(
            [title.size().x.min(max), size + 9.],
            Label::new(bold(label, size).color(c.ink)).truncate(),
        );
        ui.spacing_mut().button_padding = vec2(4., 2.);
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.menu_button(
            RichText::new(icon::DOTS_THREE).size(20.).color(c.muted),
            |ui| {
                ui.set_width(202.);
                ui.spacing_mut().item_spacing.y = 3.;
                if view.scope != Scope::Active && ui.button("Все открытые задачи").clicked()
                {
                    view.reset_filters();
                    ui.close_menu();
                }
                if progress.is_some() && ui.button("Добавить раздел").clicked() {
                    add = true;
                    ui.close_menu();
                }
                if progress.is_some()
                    && ui
                        .checkbox(&mut view.show_completed, "Показать выполненные")
                        .clicked()
                {
                    ui.close_menu();
                }
                if ui.button("Поиск   ·   Ctrl+F").clicked() {
                    view.focus_search(ui.ctx());
                    ui.close_menu();
                }
                if place.is_none() {
                    ui.menu_button("Фильтр по тегу", |ui| {
                        ui.set_width(196.);
                        ScrollArea::vertical().max_height(230.).show(ui, |ui| {
                            if ui
                                .selectable_label(view.tag.is_empty(), "Все теги")
                                .clicked()
                            {
                                view.tag.clear();
                                view.reset_scroll = true;
                                ui.close_menu();
                            }
                            for (tag, _) in tags.iter().filter(|(t, _)| !stash::tags::builtin(t)) {
                                if ui
                                    .selectable_label(view.tag == *tag, format!("#{tag}"))
                                    .clicked()
                                {
                                    view.toggle_tag(tag);
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                }
                ui.separator();
                for p in 0..=4 {
                    let name = if p == 0 {
                        "Все приоритеты"
                    } else {
                        properties::priority_name(p)
                    };
                    if ui.selectable_label(view.priority == p, name).clicked() {
                        view.priority = p;
                        view.reset_scroll = true;
                        ui.close_menu();
                    }
                }
            },
        )
        .response
        .on_hover_text("Действия со списком");
        if view.priority > 0
            && ui
                .link(format!("P{}", view.priority))
                .on_hover_text("Все приоритеты")
                .clicked()
        {
            view.priority = 0;
            view.reset_scroll = true;
        }
    });
    if place.is_none()
        && !view.tag.is_empty()
        && tag_chip(ui, &format!("#{}  {}", view.tag, icon::X)).clicked()
    {
        view.tag.clear();
        view.reset_scroll = true;
    }
    if ui.memory(|m| m.has_focus(Id::new("task-search"))) || !view.query.is_empty() {
        ui.add_space(10.);
        search(view, ui, ui.available_width(), c);
    }
    ui.add_space(if place.is_some() { 6. } else { 13. });
    (destination, add)
}

fn schedule(app: &mut App, ui: &mut Ui, results: &Results, c: Palette) {
    // A compact overview of today's reminders. A large agenda is independently
    // scrollable so that the main task list stays within reach.
    Frame::new()
        .fill(c.pale)
        .corner_radius(9)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt("reminders")
                .max_height(6. * 18.)
                .show_rows(ui, 18., results.schedule.len(), |ui, range| {
                    for &index in &results.schedule[range] {
                        let task = &app.tasks.items[results.indices[index]];
                        let (rect, r) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::click());
                        if r.hovered() {
                            ui.painter().rect_filled(rect, 4, c.selected);
                        }
                        let time = task.time.unwrap().format("%H:%M").to_string();
                        let color = if task.slot == Slot::Evening && !c.dark {
                            Color32::from_rgb(59, 129, 55)
                        } else {
                            c.accent
                        };
                        ui.painter().text(
                            rect.left_center(),
                            Align2::LEFT_CENTER,
                            time,
                            FontId::proportional(13.),
                            color,
                        );
                        let mut title = rect;
                        title.min.x += 48.;
                        list::line(
                            ui.painter(),
                            title,
                            &task.title,
                            FontId::proportional(13.),
                            mix(c.ink, c.panel, 15),
                        );
                        if r.on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Открыть задачу")
                            .clicked()
                        {
                            app.tasks.target = Some((task.entry_id, task.marker));
                            app.tasks.selected_index = Some(index);
                            app.tasks.collapsed = false;
                            app.tasks.reveal = Some(task.entry_id);
                            ui.ctx().request_repaint();
                        }
                    }
                });
        });
    ui.add_space(21.);
}

fn section_label(ui: &mut Ui, section: Section, scope: Scope, today: NaiveDate, c: Palette) {
    let (label, color) = match section {
        Section::Late if scope != Scope::Today => ("Просрочено".to_owned(), c.red),
        Section::Today if scope == Scope::Active => ("Сегодня".into(), c.gold),
        Section::Evening => ("Этим вечером".into(), c.ink),
        Section::Future(day) | Section::Journal(Reverse(Some(day))) => {
            (task_date::label(Some(day), today), c.ink)
        }
        Section::Journal(Reverse(None)) => ("Ранее".into(), c.muted),
        Section::Anytime if scope == Scope::Active => ("В любое время".into(), c.muted),
        Section::Inbox if scope == Scope::Active => ("Входящие".into(), c.muted),
        Section::Someday if scope == Scope::Active => ("Когда-нибудь".into(), c.muted),
        _ => return,
    };
    ui.add_space(if section == Section::Evening {
        29.
    } else {
        13.
    });
    ui.horizontal(|ui| {
        if section == Section::Evening {
            let (r, _) = ui.allocate_exact_size(vec2(15., 20.), Sense::hover());
            let p = ui.painter();
            p.circle_filled(r.center(), 6.6, mix(c.panel, c.accent, 57));
            p.circle_filled(r.center() + vec2(3., -3.), 6., c.panel);
        }
        ui.label(bold(label, 15.).color(color));
    });
    ui.add_space(4.);
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.next_widget_position().y,
        Stroke::new(1_f32, c.line),
    );
    ui.add_space(6.);
}

fn rows(
    app: &mut App,
    ui: &mut Ui,
    results: &Results,
    range: Range<usize>,
    reveal: Option<usize>,
    c: Palette,
) -> bool {
    if range.is_empty() {
        return false;
    }
    let project = app.tasks.place().is_some();
    let row = if project { 28. } else { 38. };
    let start = ui.next_widget_position().y;
    if let Some(index) = reveal.filter(|i| range.contains(i)) {
        let pos = ui.next_widget_position() + vec2(0., row * (index - range.start) as f32);
        ui.scroll_to_rect(
            Rect::from_min_size(pos, vec2(ui.available_width(), row)),
            None,
        );
    }
    let height = |y: f32| ((y - start) / row).max(0.);
    let skip = (height(ui.clip_rect().min.y).floor() as usize).min(range.len());
    let end = (height(ui.clip_rect().max.y).ceil() as usize).min(range.len());
    ui.add_space(row * skip as f32);
    for offset in skip..end {
        let index = range.start + offset;
        let task = &app.tasks.items[results.indices[index]];
        let key = (task.entry_id, task.marker);
        let target = Target::Task(task.entry_id, task.marker);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::hover());
        let mut body = rect;
        body.min.x += 22.;
        let resp = ui
            .interact(
                body,
                Id::new(("planner-row", task.entry_id, task.marker)),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        let selected = app.tasks.target == Some(key);
        if selected || resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(
                rect.expand2(vec2(8., -0.5)),
                5,
                if selected { c.selected } else { c.hover },
            );
        }
        if check(ui, rect.left_center() + vec2(7., 0.), task, false, c) {
            app.toggle_task(&task.clone());
            return true;
        }
        let p = ui.painter();
        let due = visible_due(task, results.date);
        if project && !task.done && due == Some(results.date) {
            planner::scope_icon(p, body.left_center() + vec2(7., 0.), 13., Scope::Today, c);
            body.min.x += 19.;
        }
        let mut right = body.right();
        let mut hint = |text: String, color: Color32| {
            let label = p.layout_no_wrap(text, FontId::proportional(12.5), color);
            if right - label.size().x < body.left() + body.width() * 0.5 {
                return;
            }
            right -= label.size().x;
            p.galley(
                pos2(right, rect.center().y - label.size().y / 2.),
                label,
                color,
            );
            right -= 10.;
        };
        if let Some(date) = task.deadline {
            hint(
                format!("{} {}", icon::FLAG, date.format("%d.%m")),
                if date < results.date { c.red } else { c.gold },
            );
        }
        if let Some(day) = due {
            if !task.done && (day < results.date || project && day > results.date) {
                hint(
                    task_date::label(Some(day), results.date),
                    if day < results.date { c.red } else { c.muted },
                );
            }
        }
        if task.repeat.is_some() {
            hint(icon::REPEAT.into(), c.muted);
        }
        if let Some(time) = task
            .time
            .filter(|_| results.scope != Scope::Today || due != Some(results.date))
        {
            hint(time.format("%H:%M").to_string(), c.muted);
        }
        body.max.x = right.max(body.left() + 5.);
        let location = app
            .planner
            .location(task.entry_id)
            .and_then(|loc| app.planner.place(loc.place));
        let subtitle = location.map(|l| l.title.as_str()).or_else(|| {
            app.links
                .get(Target::Note(task.entry_id))
                .map(|item| item.title.as_str())
        });
        if let Some(text) = subtitle.filter(|_| !project) {
            let mut sub = body;
            sub.min.y = body.center().y + 0.5;
            sub.max.y -= 3.;
            list::line(p, sub, text, FontId::proportional(12.5), c.muted);
            body.max.y = body.center().y + 4.;
        }
        let title = if task.title.is_empty() {
            "Без названия"
        } else {
            &task.title
        };
        let width = links::task_title(ui, body, title, target, task.done, c);
        let mut after = body.left() + width + 6.;
        if after + 13. < right
            && app.links.preview(target).is_some_and(|t| {
                t.split_once('\n')
                    .is_some_and(|(_, s)| !s.trim().is_empty())
            })
        {
            controls::glyph(
                p,
                pos2(after + 5., body.center().y),
                icon::FILE_TEXT,
                12.,
                c.muted,
            );
            after += 17.;
        }
        if let Some(tag) = task
            .tags
            .iter()
            .chain(&task.inherited_tags)
            .find(|tag| !stash::tags::builtin(tag))
        {
            let galley = p.layout_no_wrap(tag.clone(), FontId::proportional(11.5), c.muted);
            let w = galley.size().x + 12.;
            if after + w < right {
                let r = Rect::from_center_size(pos2(after + w / 2., body.center().y), vec2(w, 15.));
                p.rect_stroke(
                    r,
                    8,
                    Stroke::new(1_f32, mix(c.panel, c.muted, 46)),
                    StrokeKind::Inside,
                );
                p.galley(r.center() - galley.size() / 2., galley, c.muted);
            }
        }
        resp.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                title,
            )
        });
        if resp.clicked() {
            app.tasks.target = Some(key);
            app.tasks.selected_index = Some(index);
            app.tasks.collapsed = !resp.double_clicked();
            app.tasks.detail = None;
            if !app.tasks.collapsed {
                app.tasks.reveal = Some(key.0);
                app.visit(target);
            }
            ui.ctx().request_repaint();
        }
    }
    ui.add_space(row * (range.len() - end) as f32);
    false
}

fn check(ui: &Ui, center: Pos2, task: &Task, local: bool, c: Palette) -> bool {
    let id = Id::new((
        if local {
            "planner-local-check"
        } else {
            "planner-check"
        },
        task.entry_id,
        task.marker,
    ));
    let rect = Rect::from_center_size(center, Vec2::splat(if local { 22. } else { 25. }));
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    resp.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            ui.is_enabled(),
            task.done,
            &task.title,
        )
    });
    let color = if task.done || resp.hovered() || resp.has_focus() {
        c.accent
    } else if (1..=3).contains(&task.priority) {
        priority_color(task.priority, &c)
    } else {
        mix(c.panel, c.ink, if c.dark { 42 } else { 29 })
    };
    let fill = if task.done {
        color
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect(
        Rect::from_center_size(center, Vec2::splat(13.)),
        3,
        fill,
        Stroke::new(1.15_f32, color),
        StrokeKind::Inside,
    );
    if task.done {
        controls::glyph(ui.painter(), center, icon::CHECK, 11., c.on_fill);
    }
    resp.on_hover_text(if task.done {
        "Вернуть в работу"
    } else if task.repeat.is_some() {
        "Выполнить и перенести на следующую дату"
    } else {
        "Отметить выполненной"
    })
    .clicked()
}
