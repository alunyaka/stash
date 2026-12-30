//! A single, scrollable agenda. Collapsed rows have fixed height so the
//! expanded task can grow freely without rendering the rest of a long list.
use super::*;
use crate::ui::{planner, task_links};
use std::ops::Range;

mod card;
mod project;
pub(super) use card::{Detail, Inline};
pub(super) use project::{Composer, Heading};

const ROW: f32 = 48.;

pub(in crate::ui) fn board(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let today = Local::now().date_naive();
    CentralPanel::default()
        .frame(Frame::new().fill(c.panel))
        .show(ctx, |ui| {
            if app.moving() {
                return;
            }
            let area = ui.available_rect_before_wrap();
            let margin =
                ((area.width() - 770.) / 2.).max(if area.width() > 570. { 36. } else { 10. });
            let floating = margin >= 86.;
            let mut scroll = ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("agenda");
            if std::mem::take(&mut app.tasks.reset_scroll) {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                Frame::new()
                    .inner_margin(Margin::symmetric(margin.min(125.) as i8, 0))
                    .show(ui, |ui| {
                        // egui margins use i8. Keep the column centered on large monitors too.
                        let extra = (margin - 125.).max(0.);
                        let width = (ui.available_width() - 2. * extra).max(120.);
                        let rect = Rect::from_min_size(
                            ui.next_widget_position() + vec2(extra, 0.),
                            vec2(width, 0.),
                        );
                        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                            ui.set_width(width);
                            ui.add_space(28.);
                            let (destination, add) =
                                header(&mut app.tasks, ui, today, c, &app.planner, !floating);
                            if let Some(id) = destination {
                                app.go_place(id);
                                return;
                            }
                            if add {
                                app.new_planner_task();
                            }
                            let reveal = app.tasks.select_result(today, &app.planner);
                            let results = app.tasks.results.as_ref().unwrap().clone();
                            let selected = app.tasks.target.and(app.tasks.expanded_index);
                            if results.indices.is_empty() && app.tasks.place().is_none() {
                                ui.add_space(22.);
                                ui.vertical_centered(|ui| {
                                    ui.label(small(
                                        if !results.query.is_empty() || results.priority != 0 {
                                            "Задачи не найдены"
                                        } else if results.scope == Scope::Done {
                                            "Здесь будут выполненные задачи"
                                        } else {
                                            "Здесь пока нет задач"
                                        },
                                    ));
                                });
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
                                if rows(app, ui, &results, range.start..end, c) {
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
                                        let height = (ui.next_widget_position().y - top.y)
                                            .min(area.height() * 0.85);
                                        ui.scroll_to_rect(
                                            Rect::from_min_size(top, vec2(width, height)),
                                            None,
                                        );
                                    }
                                    if rows(app, ui, &results, i + 1..range.end, c) {
                                        return;
                                    }
                                }
                            }
                            project::footer(app, ui, c);
                            ui.add_space(86.);
                        });
                    });
            });
            // Keep the add button in the gutter, outside the hit rectangle
            // of every row and card. Narrow layouts put it in the header.
            if floating && app.tasks.scope != Scope::Done {
                let center = area.right_bottom() - vec2(margin - 44., 46.);
                let rect = Rect::from_center_size(center, vec2(44., 44.));
                let add = ui
                    .interact(rect, Id::new("planner-add"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Новая задача  ·  Ctrl+N");
                ui.painter().circle_filled(
                    center,
                    22.,
                    if add.hovered() {
                        mix(c.fill, c.ink, 12)
                    } else {
                        c.fill
                    },
                );
                controls::glyph(ui.painter(), center, icon::PLUS, 23., c.on_fill);
                if add.clicked() {
                    app.new_planner_task();
                }
            }
        });
}

pub(super) fn header(
    view: &mut TaskView,
    ui: &mut Ui,
    today: NaiveDate,
    c: Palette,
    planner: &Planner,
    header_add: bool,
) -> (Option<i64>, bool) {
    let mut add = false;
    let place = view.place().and_then(|id| planner.place(id));
    let mut destination = None;
    let progress = place.filter(|p| p.project).map(|p| planner.progress(p.id));
    let show_progress = ui.available_width() >= 410.;
    let header_add = header_add && place.is_none() && view.scope != Scope::Done;
    if let Some(area) = place.and_then(|p| p.area).and_then(|id| planner.place(id)) {
        if ui
            .link(format!("{}   {}", icon::FOLDER, area.title))
            .clicked()
        {
            destination = Some(area.id);
        }
        ui.add_space(7.);
    }
    let (glyph, ink) = match view.scope {
        Scope::Active => (icon::CHECK_CIRCLE, c.accent),
        Scope::Inbox => (icon::TRAY, priority_color(3, &c)),
        Scope::Today => (icon::SUN, c.gold),
        Scope::Upcoming => (icon::CALENDAR, c.red),
        Scope::Backlog => (icon::STACK, c.muted),
        Scope::Someday => (icon::MOON, c.accent),
        Scope::Done => (icon::BOOK_OPEN, c.accent),
        Scope::Place(_) => (icon::FOLDER, c.accent),
    };
    let label = place.map_or(SCOPES[view.scope.index()].1, |p| p.title.as_str());
    ui.horizontal(|ui| {
        let compact = ui.available_width() < 400.;
        let size = if compact { 21. } else { 30. };
        let (icon_rect, _) = ui.allocate_exact_size(vec2(size + 4., size + 12.), Sense::hover());
        if let Some(project) = place.filter(|p| p.project) {
            planner::ring(
                ui.painter(),
                icon_rect.center(),
                size * 0.43,
                planner.progress(project.id),
                c.accent,
            );
        } else {
            controls::glyph(ui.painter(), icon_rect.center(), glyph, size + 2., ink);
        }
        let tools = if view.priority > 0 { 95. } else { 57. };
        let extra = if show_progress && progress.is_some() {
            154.
        } else if header_add {
            34.
        } else {
            0.
        };
        let max = (ui.available_width() - tools - extra).max(26.);
        let title = ui
            .painter()
            .layout_no_wrap(label.into(), bold_font(size), c.ink);
        ui.add_sized(
            [title.size().x.min(max), size + 12.],
            Label::new(bold(label, size)).truncate(),
        );
        if let Some((done, total)) = progress.filter(|_| show_progress) {
            let percent = (100 * done + total / 2)
                .checked_div(total)
                .unwrap_or_default();
            ui.label(small(format!("{done} из {total} · {percent} %")));
        }
        if view.scope == Scope::Today && ui.available_width() > 280. {
            let days = [
                "Понедельник",
                "Вторник",
                "Среда",
                "Четверг",
                "Пятница",
                "Суббота",
                "Воскресенье",
            ];
            let month = task_date::calendar_day(today);
            ui.label(small(format!(
                "{}, {month}",
                days[today.weekday().num_days_from_monday() as usize]
            )));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.menu_button(
                RichText::new(icon::DOTS_THREE).size(21.).color(c.muted),
                |ui| {
                    ui.set_width(175.);
                    if ui.button("Поиск   ·   Ctrl+F").clicked() {
                        ui.memory_mut(|m| m.request_focus(Id::new("task-search")));
                        ui.close_menu();
                    }
                    if progress.is_some()
                        && ui
                            .checkbox(&mut view.show_completed, "Показать выполненные")
                            .clicked()
                    {
                        ui.close_menu();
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
            );
            if header_add {
                add = small_tool(ui, icon::PLUS, "Новая задача  ·  Ctrl+N", c.accent).clicked();
            }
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
    });
    if !view.tag.is_empty() && tag_chip(ui, &format!("#{}  {}", view.tag, icon::X)).clicked() {
        view.tag.clear();
        view.reset_scroll = true;
    }
    if ui.memory(|m| m.has_focus(Id::new("task-search"))) || !view.query.is_empty() {
        ui.add_space(10.);
        search(view, ui, ui.available_width(), c);
    }
    ui.add_space(18.);
    (destination, add)
}

fn section_label(ui: &mut Ui, section: Section, scope: Scope, today: NaiveDate, c: Palette) {
    let (label, color) = match section {
        Section::Late => ("Просрочено".to_owned(), c.red),
        Section::Today if scope == Scope::Active => ("Сегодня".into(), c.gold),
        Section::Evening => (format!("{}  Этим вечером", icon::MOON), c.accent),
        Section::Future(day) | Section::Journal(Reverse(Some(day))) => {
            (task_date::label(Some(day), today), c.ink)
        }
        Section::Journal(Reverse(None)) => ("Ранее".into(), c.muted),
        Section::Anytime if scope == Scope::Active => ("В любое время".into(), c.muted),
        Section::Inbox if scope == Scope::Active => ("Входящие".into(), c.muted),
        Section::Someday if scope == Scope::Active => ("Когда-нибудь".into(), c.muted),
        _ => return,
    };
    ui.add_space(17.);
    ui.horizontal(|ui| {
        ui.add_space(14.);
        ui.label(bold(label, 16.).color(color));
    });
    ui.add_space(9.);
}

fn rows(app: &mut App, ui: &mut Ui, results: &Results, range: Range<usize>, c: Palette) -> bool {
    if range.is_empty() {
        return false;
    }
    let start = ui.next_widget_position().y;
    let height = |y: f32| ((y - start) / ROW).max(0.);
    let skip = (height(ui.clip_rect().min.y).floor() as usize).min(range.len());
    let end = (height(ui.clip_rect().max.y).ceil() as usize).min(range.len());
    ui.add_space(ROW * skip as f32);
    for offset in skip..end {
        let index = range.start + offset;
        let task = &app.tasks.items[results.indices[index]];
        let target = Target::Task(task.entry_id, task.marker);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        let mut body = rect;
        body.min.x += 44.;
        let resp = ui
            .interact(
                body,
                Id::new(("planner-row", task.entry_id, task.marker)),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() || resp.has_focus() {
            ui.painter()
                .rect_filled(rect.shrink2(vec2(0., 1.)), 9, c.hover);
        }
        if offset > 0 {
            ui.painter().hline(
                rect.left() + 18. ..=rect.right() - 18.,
                rect.top(),
                Stroke::new(1_f32, c.line),
            );
        }
        if check(ui, rect.left_center() + vec2(26., 0.), task, false, c) {
            app.toggle_task(&task.clone());
            return true;
        }
        let p = ui.painter();
        let mut right = body.right() - 18.;
        let mut hint = |text: String, color: Color32| {
            let size = FontId::proportional(13.);
            let label = p.layout_no_wrap(text, size, color);
            if right - label.size().x < body.left() + body.width() * 0.45 {
                return;
            }
            right -= label.size().x;
            p.galley(
                pos2(right, body.center().y - label.size().y / 2.),
                label,
                color,
            );
            right -= 14.;
        };
        if let Some(tag) = task.tags.iter().chain(&task.inherited_tags).next() {
            hint(
                format!("#{}", tag.chars().take(24).collect::<String>()),
                c.muted,
            );
        }
        if let Some(time) = task.time {
            hint(
                format!("{}  {}", icon::BELL, time.format("%H:%M")),
                c.accent,
            );
        }
        if task.repeat.is_some() {
            hint(icon::REPEAT.into(), c.muted);
        }
        if let Some(date) = task.deadline {
            hint(
                format!("{} {}", icon::FLAG, date.format("%d.%m")),
                if date < results.date { c.red } else { c.gold },
            );
        }
        if app.tasks.place().is_some() {
            if let Some(day) = visible_due(task, results.date) {
                hint(task_date::label(Some(day), results.date), c.muted);
            }
        } else if let Some(place) = app
            .planner
            .location(task.entry_id)
            .and_then(|loc| app.planner.place(loc.place))
        {
            hint(place.title.clone(), c.muted);
        }
        body.max.x = right.max(body.left() + 5.);
        let title = if task.title.is_empty() {
            "Без названия"
        } else {
            &task.title
        };
        links::task_title(ui, body, title, target, task.done, c);
        if resp.clicked() {
            app.tasks.target = Some((task.entry_id, task.marker));
            app.tasks.expanded_index = Some(index);
            app.tasks.detail = None;
            app.visit(target);
            ui.ctx().request_repaint();
        }
    }
    ui.add_space(ROW * (range.len() - end) as f32);
    false
}

fn check(ui: &Ui, center: Pos2, task: &Task, local: bool, c: Palette) -> bool {
    let id = Id::new(("planner-check", task.entry_id, task.marker));
    let rect = Rect::from_center_size(center, Vec2::splat(if local { 22. } else { 30. }));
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
    } else {
        priority_color(task.priority, &c)
    };
    let fill = if task.done {
        color
    } else {
        Color32::TRANSPARENT
    };
    let stroke = Stroke::new(1.5_f32, color);
    if local {
        ui.painter().rect(
            Rect::from_center_size(center, Vec2::splat(15.)),
            3,
            fill,
            stroke,
            StrokeKind::Inside,
        );
    } else {
        ui.painter().circle(center, 9., fill, stroke);
    }
    if task.done {
        controls::glyph(
            ui.painter(),
            center,
            icon::CHECK,
            if local { 12. } else { 14. },
            c.on_fill,
        );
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
