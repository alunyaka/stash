//! Projects and areas own a position, independent of a task's planned day.
use super::*;
use crate::store::Draft;

pub(in crate::ui::tasks) struct Composer {
    location: Location,
    title: String,
    focus: bool,
}

pub(in crate::ui::tasks) struct Heading {
    id: Option<i64>,
    text: String,
    focus: bool,
}

impl TaskView {
    pub(crate) fn create_here(&mut self) {
        if let Some(place) = self.place() {
            self.compose_at(Location {
                place,
                section: None,
            });
        }
    }

    fn compose_at(&mut self, location: Location) {
        self.composer
            .get_or_insert(Composer {
                location,
                title: String::new(),
                focus: true,
            })
            .focus = true;
    }
}

fn input(app: &mut App, ui: &mut Ui, location: Location, c: Palette) -> bool {
    let Some(value) = app
        .tasks
        .composer
        .as_mut()
        .filter(|s| s.location == location)
    else {
        return false;
    };
    let id = Id::new(("planner-compose", location.place, location.section));
    let mut save = false;
    let mut cancel = false;
    let frame = Frame::new()
        .fill(c.pale)
        .corner_radius(10)
        .inner_margin(9)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 75.).max(40.);
                ui.allocate_ui_with_layout(vec2(width, 26.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    if value.focus {
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    let edit = task_links::field(ui, &mut value.title, id, false);
                    save = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                });
                save |=
                    small_tool(ui, icon::CHECK, "Добавить задачу  ·  Enter", c.accent).clicked();
                cancel = small_tool(ui, icon::X, "Отмена", c.muted).clicked();
            });
        });
    if value.focus {
        frame.response.scroll_to_me(None);
        value.focus = false;
    }
    ui.add_space(5.);
    if cancel {
        app.tasks.composer = None;
    } else if save {
        let text = value.title.trim();
        if text.is_empty() {
            app.tasks.composer = None;
            return false;
        }
        let body = task_input::prepare(
            &format!("- [ ] {text}"),
            None,
            false,
            Local::now().naive_local(),
        );
        let mut draft = app.tasks.new_draft();
        if let Some(item) = crate::store::tasks::parse(0, &body, &[]).first() {
            let mut task = TaskDraft::from(item);
            if task.due.is_none() && task.slot == Slot::Inbox {
                task.slot = Slot::Anytime;
            }
            if task.priority == 4 {
                task.priority = draft.priority;
            }
            task.tags.append(&mut draft.tags);
            draft = task;
        }
        let result = draft.line(None).and_then(|line| {
            app.db.lock().unwrap().insert_at(
                &Draft {
                    body: format!("- {line}"),
                    tags: vec![crate::store::tasks::ROOT.into()],
                    ..Default::default()
                },
                Some(location),
            )
        });
        match result {
            Ok(id) => {
                app.tasks.composer = None;
                app.tasks.query.clear();
                app.tasks.reveal = Some(id);
                app.changed();
                ui.ctx().request_repaint();
                return true;
            }
            Err(err) => app.error(err),
        }
    }
    false
}

fn heading_input(app: &mut App, ui: &mut Ui, project: i64, c: Palette) -> bool {
    let Some(value) = &mut app.tasks.heading else {
        return false;
    };
    let mut save = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        let edit = ui.add(
            TextEdit::singleline(&mut value.text)
                .font(bold_font(17.))
                .hint_text("Название раздела")
                .desired_width((ui.available_width() - 82.).max(40.)),
        );
        if value.focus {
            edit.request_focus();
            edit.scroll_to_me(None);
            value.focus = false;
        }
        save = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
            || small_tool(ui, icon::CHECK, "Сохранить раздел", c.accent).clicked();
        cancel = small_tool(ui, icon::X, "Отмена", c.muted).clicked();
    });
    if cancel {
        app.tasks.heading = None;
    } else if save {
        let result = {
            let mut db = app.db.lock().unwrap();
            if let Some(id) = value.id {
                db.rename_section(id, &value.text)
            } else {
                db.add_section(project, &value.text).map(|_| ())
            }
        };
        match result {
            Ok(()) => {
                app.tasks.heading = None;
                app.changed();
                return true;
            }
            Err(err) => app.error(err),
        }
    }
    false
}

pub(super) fn section(app: &mut App, ui: &mut Ui, id: Option<i64>, c: Palette) -> bool {
    let Some(place) = app.tasks.place() else {
        return false;
    };
    let location = Location { place, section: id };
    if let Some(id) = id {
        ui.add_space(24.);
        if app.tasks.heading.as_ref().is_some_and(|h| h.id == Some(id)) {
            if heading_input(app, ui, place, c) {
                return true;
            }
        } else if let Some(heading) = app.planner.sections.iter().find(|s| s.id == id) {
            let mut delete = false;
            let mut rename = false;
            ui.horizontal(|ui| {
                let label = Label::new(bold(&heading.title, 18.).color(c.accent))
                    .truncate()
                    .sense(Sense::click());
                let width = (ui.available_width() - 78.).max(30.);
                rename = ui
                    .allocate_ui_with_layout(
                        vec2(width, 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.add(label)
                                .on_hover_text("Переименовать раздел")
                                .double_clicked()
                        },
                    )
                    .inner;
                if small_tool(ui, icon::PLUS, "Задача в этом разделе", c.muted).clicked()
                {
                    app.tasks.compose_at(location);
                }
                ui.menu_button(icon::DOTS_THREE, |ui| {
                    if ui.button("Переименовать").clicked() {
                        rename = true;
                        ui.close_menu();
                    }
                    if ui
                        .button("Удалить раздел")
                        .on_hover_text("Задачи останутся в проекте")
                        .clicked()
                    {
                        delete = true;
                        ui.close_menu();
                    }
                });
            });
            if rename {
                app.tasks.heading = Some(Heading {
                    id: Some(id),
                    text: heading.title.clone(),
                    focus: true,
                });
            }
            if delete {
                let result = app.db.lock().unwrap().delete_section(id);
                match result {
                    Ok(()) => {
                        if let Some(input) = app
                            .tasks
                            .composer
                            .as_mut()
                            .filter(|s| s.location == location)
                        {
                            input.location.section = None;
                        }
                        app.changed();
                        return true;
                    }
                    Err(err) => app.error(err),
                }
            }
        }
        ui.separator();
    } else if app.tasks.composer.is_none() {
        if ui
            .add(Button::new(small(format!("{}  Новая задача", icon::PLUS))).frame(false))
            .clicked()
        {
            app.tasks.compose_at(location);
        }
        ui.add_space(7.);
    }
    input(app, ui, location, c)
}

pub(super) fn footer(app: &mut App, ui: &mut Ui, c: Palette) {
    let Some(place) = app.tasks.place().and_then(|id| app.planner.place(id)) else {
        return;
    };
    let id = place.id;
    ui.add_space(23.);
    if place.project {
        if app.planner.progress(id).0 > 0 {
            let caption = if app.tasks.show_completed {
                "Скрыть выполненные"
            } else {
                "Показать выполненные"
            };
            if ui
                .add(Button::new(small(format!("{}  {caption}", icon::CHECK_CIRCLE))).frame(false))
                .clicked()
            {
                app.tasks.show_completed = !app.tasks.show_completed;
                ui.ctx().request_repaint();
            }
            ui.add_space(6.);
        }
        if app.tasks.heading.as_ref().is_some_and(|h| h.id.is_none()) {
            heading_input(app, ui, id, c);
        } else if ui
            .add(Button::new(small(format!("{}  Добавить раздел", icon::PLUS))).frame(false))
            .clicked()
        {
            app.tasks.heading = Some(Heading {
                id: None,
                text: String::new(),
                focus: true,
            });
        }
    } else {
        let mut destination = None;
        for project in app.planner.places.iter().filter(|p| p.area == Some(id)) {
            let (rect, go) =
                ui.allocate_exact_size(vec2(ui.available_width(), 43.), Sense::click());
            if go.hovered() {
                ui.painter().rect_filled(rect, 7, c.hover);
            }
            let progress = app.planner.progress(project.id);
            planner::ring(
                ui.painter(),
                rect.left_center() + vec2(17., 0.),
                9.,
                progress,
                c.accent,
            );
            let title = Rect::from_min_max(rect.min + vec2(40., 0.), rect.max - vec2(64., 0.));
            ui.painter()
                .with_clip_rect(title.intersect(ui.clip_rect()))
                .text(
                    title.left_center(),
                    Align2::LEFT_CENTER,
                    &project.title,
                    bold_font(16.),
                    c.ink,
                );
            ui.painter().text(
                rect.right_center() - vec2(12., 0.),
                Align2::RIGHT_CENTER,
                format!("{}/{}", progress.0, progress.1),
                FontId::proportional(13.),
                c.muted,
            );
            if go.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                destination = Some(project.id);
            }
        }
        if let Some(id) = destination {
            app.go_place(id);
        }
    }
}

pub(super) fn location(app: &mut App, ui: &mut Ui, task: &Task, c: Palette) -> bool {
    let current = app.planner.location(task.entry_id);
    let mut next = current;
    let label = quick::placement_title(&app.planner, current);
    let response = ui.add(
        Button::new(
            small(format!("{}  {label}  {}", icon::FOLDER, icon::CARET_DOWN)).color(c.muted),
        )
        .truncate()
        .frame(false),
    );
    let id = response.id.with("location");
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    properties::attached(ui, id, &response, |ui| {
        quick::placement_menu(ui, &app.planner, &mut next)
    });
    if next != current {
        let result = app.db.lock().unwrap().assign_task(task.entry_id, next);
        match result {
            Ok(()) => {
                app.changed();
                app.tasks.reveal = Some(task.entry_id);
                return true;
            }
            Err(err) => app.error(err),
        }
    }
    false
}
