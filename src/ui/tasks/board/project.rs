//! Projects and areas own a position, independent of a task's planned day.
use super::*;
use crate::store::Draft;
use std::borrow::Cow;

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
        let input = self.composer.get_or_insert(Composer {
            location,
            title: String::new(),
            focus: true,
        });
        if input.title.is_empty() {
            input.location = location;
        }
        input.focus = true;
    }
}

pub(super) fn add_heading(app: &mut App) {
    if app
        .tasks
        .place()
        .and_then(|id| app.planner.place(id))
        .is_some_and(|p| p.project)
    {
        app.tasks
            .heading
            .get_or_insert(Heading {
                id: None,
                text: String::new(),
                focus: true,
            })
            .focus = true;
    }
}

pub(super) fn intro(app: &mut App, ui: &mut Ui, c: Palette) {
    let Some(place) = app.tasks.place() else {
        return;
    };
    ui.add_space(7.);
    description(app, ui, place, c);
    filters(&mut app.tasks, &app.planner, ui, place, c);
    ui.add_space(13.);
}

fn description(app: &mut App, ui: &mut Ui, place: i64, c: Palette) {
    let id = Id::new(("planner-description", app.storage_path(), place));
    let saved = app.planner.description(place);
    // Keep a failed write editable even when switching lists. Never silently
    // rebase this draft if an intervening refresh has loaded another version.
    let draft = ui.data(|d| d.get_temp::<(String, String)>(id));
    let mut text = Cow::Borrowed(draft.as_ref().map_or(saved, |(_, s)| s.as_str()));
    let edit = ui.add(
        TextEdit::multiline(&mut text)
            .id(id)
            .frame(false)
            .margin(Margin::ZERO)
            .font(FontId::proportional(15.))
            .text_color(c.ink)
            .desired_width(f32::INFINITY)
            .desired_rows(1)
            .hint_text(RichText::new("Добавить описание…").color(c.muted)),
    );
    let mut save = edit.changed();
    if let Some((original, _)) = &draft {
        let cancel = ui
            .horizontal(|ui| {
                ui.label(small("Описание не сохранено").color(c.red));
                if original == saved {
                    save |= ui.link("Повторить").clicked();
                }
                ui.link("Отменить правки").clicked()
            })
            .inner;
        if cancel {
            ui.data_mut(|d| d.remove::<(String, String)>(id));
            return;
        }
        if original != saved {
            if edit.changed() {
                ui.data_mut(|d| d.insert_temp(id, (original.clone(), text.to_string())));
            }
            return;
        }
    }
    if save {
        let text = text.into_owned();
        let result = app
            .planner
            .save_description(&mut app.db.lock().unwrap(), place, &text);
        match result {
            Ok(()) => ui.data_mut(|d| d.remove::<(String, String)>(id)),
            Err(err) => {
                let original = app.planner.description(place).to_owned();
                ui.data_mut(|d| d.insert_temp(id, (original, text)));
                app.error(format!("Не удалось сохранить описание. {err:#}"));
            }
        }
    }
}

fn quiet_buttons(ui: &mut Ui) {
    let inactive = &mut ui.visuals_mut().widgets.inactive;
    inactive.weak_bg_fill = Color32::TRANSPARENT;
    inactive.bg_stroke = Stroke::NONE;
    ui.spacing_mut().interact_size.y = 22.;
    ui.spacing_mut().button_padding = vec2(6., 1.);
}

fn pill(ui: &mut Ui, label: &str, active: bool, c: Palette) -> bool {
    let ink = if active { c.panel } else { c.muted };
    let mut button = Button::new(RichText::new(label).size(13.).color(ink))
        .corner_radius(11)
        .stroke(Stroke::NONE)
        .truncate();
    if active {
        button = button.fill(c.muted);
    }
    ui.add(button).clicked()
}

fn filters(view: &mut TaskView, planner: &Planner, ui: &mut Ui, place: i64, c: Palette) {
    let mut tags = planner.tags(place, view.show_completed).peekable();
    let active = &view.tag;
    if tags.peek().is_none() && active.is_empty() {
        return;
    }
    ui.add_space(17.);
    let mut picked = None;
    ui.horizontal(|ui| {
        quiet_buttons(ui);
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().button_padding = vec2(8., 1.);
        if pill(ui, "Все", active.is_empty(), c) {
            picked = Some("");
        }
        // Reserve the active pill's space, but keep the labels in order
        // so they stay under the pointer when a filter is selected.
        let measure = |ui: &Ui, tag: &str| {
            ui.painter()
                .layout_no_wrap(tag.into(), FontId::proportional(13.), c.muted)
                .size()
                .x
                + 2. * ui.spacing().button_padding.x
                + ui.spacing().item_spacing.x
        };
        let current = active.to_lowercase();
        let mut reserve = if active.is_empty() {
            0.
        } else {
            measure(ui, active)
        };
        let more = 38.;
        while let Some(&tag) = tags.peek() {
            let selected = reserve > 0. && tag.to_lowercase() == current;
            let room = ui.available_width() - more - if selected { 0. } else { reserve };
            if measure(ui, tag) > room {
                break;
            }
            if pill(ui, tag, selected, c) {
                picked = Some(tag);
            }
            if selected {
                reserve = 0.;
            }
            tags.next();
        }
        // A very long tag or the last completed task must never leave an
        // invisible filter in effect.
        if reserve > 0. {
            let width = (ui.available_width() - more).max(20.);
            if ui
                .allocate_ui(vec2(width, 22.), |ui| pill(ui, active, true, c))
                .inner
            {
                picked = Some(active.as_str());
            }
        }
        let mut rest = tags
            .filter(|tag| reserve == 0. || tag.to_lowercase() != current)
            .peekable();
        if rest.peek().is_some() {
            ui.menu_button(
                RichText::new(icon::DOTS_THREE).size(17.).color(c.muted),
                |ui| {
                    ui.set_width(220.);
                    ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                        for tag in rest {
                            if ui
                                .add(Button::new(tag).truncate())
                                .on_hover_text(tag)
                                .clicked()
                            {
                                picked = Some(tag);
                                ui.close_menu();
                            }
                        }
                    });
                },
            );
        }
    });
    if let Some(tag) = picked.map(str::to_owned) {
        view.toggle_tag(&tag);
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
                app.tasks.collapsed = false;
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
                .font(bold_font(15.))
                .text_color(priority_color(3, &c))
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
        ui.add_space(19.);
        if app.tasks.heading.as_ref().is_some_and(|h| h.id == Some(id)) {
            if heading_input(app, ui, place, c) {
                return true;
            }
        } else if let Some(heading) = app.planner.sections.iter().find(|s| s.id == id) {
            let mut delete = false;
            let mut rename = false;
            let blue = c.accent;
            ui.horizontal(|ui| {
                quiet_buttons(ui);
                let label = Label::new(bold(&heading.title, 15.).color(blue))
                    .truncate()
                    .sense(Sense::click());
                let width = (ui.available_width() - 46.).max(30.);
                rename = ui
                    .allocate_ui_with_layout(
                        vec2(width, 26.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.add(label)
                                .on_hover_text("Переименовать раздел")
                                .double_clicked()
                        },
                    )
                    .inner;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.menu_button(
                        RichText::new(icon::DOTS_THREE).size(19.).color(blue),
                        |ui| {
                            if ui.button("Новая задача").clicked() {
                                app.tasks.compose_at(location);
                                ui.close_menu();
                            }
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
                        },
                    );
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
        let line = ui.available_rect_before_wrap();
        ui.painter()
            .hline(line.x_range(), line.top(), Stroke::new(1_f32, c.line));
        ui.add_space(4.);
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
        } else {
            let empty = app.planner.progress(id).1 == 0
                && !app.planner.sections.iter().any(|s| s.project == id);
            let footer =
                Rect::from_min_size(ui.next_widget_position(), vec2(ui.available_width(), 32.));
            if (empty || ui.rect_contains_pointer(footer))
                && ui
                    .add(
                        Button::new(small(format!("{}  Добавить раздел", icon::PLUS))).frame(false),
                    )
                    .clicked()
            {
                add_heading(app);
            }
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
    let label = quick::placement_title(&app.planner, current);
    let response = ui.add(
        Button::new(
            small(format!("{}  {label}  {}", icon::FOLDER, icon::CARET_DOWN)).color(c.muted),
        )
        .truncate()
        .frame(false),
    );
    move_popup(app, ui, task, &response)
}

pub(super) fn move_popup(app: &mut App, ui: &mut Ui, task: &Task, response: &Response) -> bool {
    let current = app.planner.location(task.entry_id);
    let mut next = current;
    let id = response.id.with("location");
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    properties::attached(ui, id, response, |ui| {
        quick::placement_menu(ui, &app.planner, &mut next, palette(ui.ctx()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_intro_saves_inline_and_filters_only_this_list() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = crate::store::Store::open(dir.path())?;
        let place = db.add_place("Рим", true, None)?;
        let loc = Location {
            place,
            section: None,
        };
        for body in ["Билеты #важно", "Отель #бронь"] {
            db.insert_at(
                &Draft {
                    body: body.into(),
                    tags: vec!["tasks".into()],
                    ..Default::default()
                },
                Some(loc),
            )?;
        }
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, db, stash::location::Location::new(dir.path())?);
        app.go_place(place);
        let frame = |app: &mut App, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390., 260.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| intro(app, ui, palette(ctx)));
                    app.tasks
                        .prepare_results(Local::now().date_naive(), &app.planner);
                },
            )
        };
        let click = |app: &mut App, label: &str| {
            let pos = frame(app, vec![])
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label}"));
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut app, "Добавить описание…");
        let description = "14–22 июня\nБронь #отель";
        frame(&mut app, vec![Event::Paste(description.into())]);
        app.reload_catalog();
        assert_eq!(app.planner.description(place), description);
        click(&mut app, "важно");
        assert_eq!(app.tasks.tag, "важно");
        assert_eq!(app.tasks.results.as_ref().unwrap().indices.len(), 1);
        assert_eq!(app.tasks.new_draft().tags, ["важно"]);
        click(&mut app, "Все");
        assert_eq!(app.tasks.results.as_ref().unwrap().indices.len(), 2);
        assert!(app.errors.is_empty());
        Ok(())
    }
}
