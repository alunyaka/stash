//! Only one primary entry is loaded. Keep the SQLite snapshot and parsed
//! checklist while the card stays open, including during hover and scrolling.
use super::*;
use crate::store::{Entry, EntryKind, ShelfAction};
use properties::Field;

pub(in crate::ui::tasks) struct Detail {
    entry: Entry,
    marker: usize,
    primary: bool,
    children: Vec<Task>,
    offset: usize,
}

impl Detail {
    fn description(&self) -> &str {
        &self.entry.body[self.offset..]
    }

    fn load(app: &App, task: &Task) -> anyhow::Result<Self> {
        let entry = app.db.lock().unwrap().editor_entry(task.entry_id)?;
        let mut children = crate::store::tasks::parse(entry.id, &entry.body, entry.manual_tags());
        let primary = crate::store::tasks::primary(&entry.body, &entry.tags)
            && children.first().is_some_and(|t| t.marker == task.marker);
        let offset = entry.body.find('\n').map_or(entry.body.len(), |i| i + 1);
        children.retain(|t| t.marker >= offset);
        Ok(Self {
            entry,
            marker: task.marker,
            primary,
            children,
            offset,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Title,
    Tags,
    Description,
}

pub(in crate::ui::tasks) struct Inline {
    task: Task,
    field: Edit,
    id: Id,
    text: String,
    initial: String,
    rect: Rect,
    focus: bool,
}

impl Inline {
    fn start(app: &mut App, task: &Task, field: Edit, initial: String, checklist: bool) {
        let mut text = initial.clone();
        if checklist {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("- [ ] ");
        }
        let id = Id::new(("planner-input", task.entry_id, task.marker, field as u8));
        app.tasks.input = Some(Self {
            task: task.clone(),
            field,
            id,
            text,
            initial,
            rect: Rect::NOTHING,
            focus: true,
        });
    }

    fn commit(&self, app: &mut App) -> anyhow::Result<()> {
        if self.text == self.initial {
            return Ok(());
        }
        if self.field == Edit::Description {
            let (_, point) =
                app.db.lock().unwrap().reversible(|db| {
                    db.edit_task_description(&self.task, &self.initial, &self.text)
                })?;
            app.remember_change(point);
        } else {
            let mut draft = TaskDraft::from(&self.task);
            if self.field == Edit::Title {
                draft.title = self.text.clone();
            } else {
                draft.tags = parse_tags(&self.text);
            }
            app.save_task(Some(&self.task), &draft)?;
        }
        Ok(())
    }
}

impl TaskView {
    /// Flush on press, before a click can navigate away, save a property or
    /// use the previous marker. Suggestions receive their own clicks first.
    pub(crate) fn before_input(app: &mut App, ctx: &Context) {
        if ctx.memory(|m| m.any_popup_open()) || app.modal_open() {
            return;
        }
        let Some(input) = &app.tasks.input else {
            if app.page == Page::Tasks && !ctx.wants_keyboard_input() {
                if app.tasks.navigate_rows(ctx) {
                    return;
                }
                if let Some((id, marker)) = app.tasks.target {
                    if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
                        if let Some(task) = app
                            .tasks
                            .entry_tasks(id)
                            .iter()
                            .find(|t| t.marker == marker)
                            .cloned()
                        {
                            app.tasks.collapsed = false;
                            app.tasks.reveal = Some(id);
                            Inline::start(app, &task, Edit::Title, task.title.clone(), false);
                        }
                        return;
                    }
                }
            }
            if app.page == Page::Tasks
                && (app.tasks.heading.is_some()
                    || app.tasks.composer.is_some()
                    || app.tasks.target.is_some())
                && ctx.input(|i| i.key_pressed(Key::Escape))
                && !ctx.memory(|m| m.has_focus(Id::new("task-search")))
            {
                ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                if dismiss_suggestions(ctx) {
                    return;
                }
                if app.tasks.heading.take().is_none() && app.tasks.composer.take().is_none() {
                    if app.tasks.collapsed {
                        app.tasks.target = None;
                    } else {
                        app.tasks.collapsed = true;
                    }
                    app.tasks.detail = None;
                }
            }
            return;
        };
        if input.focus || suggest::choosing(ctx, input.id) {
            return;
        }
        let cancel = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let finish = cancel
            || app.page != Page::Tasks
            || !ctx.memory(|m| m.has_focus(input.id))
            || ctx.input(|i| {
                !i.focused
                    || i.pointer.any_pressed()
                        && i.pointer
                            .interact_pos()
                            .is_none_or(|p| !input.rect.contains(p))
                    || i.viewport().close_requested()
            })
            || ctx.input_mut(|i| {
                i.consume_key(Modifiers::CTRL, Key::Enter)
                    || i.consume_key(Modifiers::CTRL, Key::S)
                    || input.field != Edit::Description
                        && i.consume_key(Modifiers::NONE, Key::Enter)
            });
        if finish {
            let mut input = app.tasks.input.take().unwrap();
            ctx.memory_mut(|m| m.surrender_focus(input.id));
            if !cancel {
                if let Err(err) = input.commit(app) {
                    app.error(err);
                    input.focus = true;
                    app.tasks.input = Some(input);
                }
            }
        }
    }
}

fn editing(app: &mut App, ui: &mut Ui, task: &Task, field: Edit) -> bool {
    let Some(input) = app.tasks.input.as_mut().filter(|i| {
        i.field == field && i.task.entry_id == task.entry_id && i.task.marker == task.marker
    }) else {
        return false;
    };
    if input.focus {
        ui.memory_mut(|m| m.request_focus(input.id));
        text_edit::TextEditState::default().store(ui.ctx(), input.id);
        input.focus = false;
    }
    let response = if field == Edit::Tags {
        suggest::tags(
            ui,
            input.id,
            &mut input.text,
            ui.available_width(),
            &app.catalog.tags,
            true,
        )
    } else {
        task_links::field(ui, &mut input.text, input.id, field == Edit::Description)
    };
    input.rect = response.rect;
    true
}

pub(super) fn draw(app: &mut App, ui: &mut Ui, task: &Task, today: NaiveDate, c: Palette) -> bool {
    let detail = if let Some(detail) = app
        .tasks
        .detail
        .take()
        .filter(|d| d.entry.id == task.entry_id && d.marker == task.marker)
    {
        detail
    } else {
        match Detail::load(app, task) {
            Ok(detail) => detail,
            Err(err) => {
                app.error(err);
                app.tasks.target = None;
                return true;
            }
        }
    };
    ui.add_space(7.);
    let card = Frame::new()
        .fill(c.panel)
        .stroke(Stroke::new(1_f32, c.line))
        .corner_radius(10)
        .shadow(epaint::Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(if c.dark { 55 } else { 23 }),
        })
        .inner_margin(Margin::symmetric(12, 10));
    let changed = card
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6., 4.);
            ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.spacing_mut().button_padding = vec2(5., 3.);
            let top = ui.next_widget_position();
            let width = ui.available_width();
            if check(ui, top + vec2(8., 11.), task, false, c) {
                app.toggle_task(task);
                return true;
            }
            let mut collapse = false;
            ui.horizontal_top(|ui| {
                ui.add_space(23.);
                let w = (width - 56.).max(35.);
                ui.allocate_ui_with_layout(vec2(w, 22.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    if !editing(app, ui, task, Edit::Title) {
                        let title = if task.title.is_empty() {
                            "Без названия"
                        } else {
                            task.title.as_str()
                        };
                        let edit = if title.contains("[[") {
                            task_links::title(ui, title, c)
                        } else {
                            let label = ui.add(Label::new(bold(title, 16.).color(c.ink)).wrap());
                            let edit = ui
                                .interact(
                                    label.rect,
                                    Id::new(("planner-title", task.entry_id, task.marker)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(CursorIcon::Text);
                            edit.clicked()
                        };
                        if edit {
                            Inline::start(app, task, Edit::Title, task.title.clone(), false);
                        }
                    }
                });
                collapse = small_tool(ui, icon::CARET_UP, "Свернуть задачу", c.muted).clicked();
            });
            if collapse {
                app.tasks.collapsed = true;
                ui.ctx().request_repaint();
                return true;
            }
            let mut changed = false;
            ui.horizontal_top(|ui| {
                ui.add_space(23.);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    if detail.primary {
                        if !editing(app, ui, task, Edit::Description)
                            && description(ui, &detail, c, app, task)
                        {
                            changed = true;
                            return;
                        }
                        if project::location(app, ui, task, c) {
                            changed = true;
                            return;
                        }
                    } else if ui.link(format!("{}  {}", icon::NOTE, task.note)).clicked() {
                        app.open_task_note(task.entry_id);
                        changed = true;
                        return;
                    }
                    if task_links::show(app, ui, task, &detail.entry, detail.primary) {
                        edit_tags(app, task);
                    }
                    if app.page != Page::Tasks {
                        changed = true;
                        return;
                    }
                    if !editing(app, ui, task, Edit::Tags)
                        && (!task.tags.is_empty() || !task.inherited_tags.is_empty())
                    {
                        tags(app, ui, task, c);
                    }
                });
            });
            if changed {
                return true;
            }
            ui.separator();
            actions(app, ui, task, &detail, today, c)
        })
        .inner;
    ui.add_space(7.);
    if !changed && app.tasks.results.is_some() {
        app.tasks.detail = Some(detail);
    }
    changed
}

fn description(ui: &mut Ui, detail: &Detail, c: Palette, app: &mut App, task: &Task) -> bool {
    let mut edit = false;
    let mut cursor = detail.offset;
    let body = &detail.entry.body;
    if detail.description().trim().is_empty() {
        edit = ui
            .add(Label::new(small("Добавить описание…")).sense(Sense::click()))
            .on_hover_cursor(CursorIcon::Text)
            .clicked();
    }
    for local in &detail.children {
        let start = body[..local.marker].rfind('\n').map_or(0, |i| i + 1);
        if start > cursor {
            edit |= task_links::paragraph(ui, &body[cursor..start], c);
        }
        let mut toggle = false;
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
            toggle = check(ui, r.center(), local, true, c);
            let label = RichText::new(&local.title)
                .color(if local.done { c.muted } else { c.ink })
                .size(14.);
            edit |= ui
                .add(
                    Label::new(if local.done {
                        label.strikethrough()
                    } else {
                        label
                    })
                    .sense(Sense::click())
                    .wrap(),
                )
                .on_hover_cursor(CursorIcon::Text)
                .clicked();
        });
        if toggle {
            app.toggle_task(local);
            return true;
        }
        cursor = local.marker + local.source.len();
    }
    if cursor < body.len() {
        edit |= task_links::paragraph(ui, &body[cursor..], c);
    }
    if edit {
        Inline::start(
            app,
            task,
            Edit::Description,
            detail.description().into(),
            false,
        );
    }
    false
}

pub(super) fn edit_tags(app: &mut App, task: &Task) {
    let labels = task
        .tags
        .iter()
        .map(|s| format!("#{s}"))
        .collect::<Vec<_>>()
        .join(" ");
    app.tasks.collapsed = false;
    app.tasks.reveal = Some(task.entry_id);
    Inline::start(app, task, Edit::Tags, labels, false);
}

fn tags(app: &mut App, ui: &mut Ui, task: &Task, c: Palette) {
    ui.horizontal_wrapped(|ui| {
        for name in &task.tags {
            if tag_chip(ui, &format!("#{name}")).clicked() {
                app.tag_clicked(ui.ctx(), format!("#{name}"));
            }
        }
        for name in &task.inherited_tags {
            if task
                .tags
                .iter()
                .any(|s| s.to_lowercase() == name.to_lowercase())
            {
                continue;
            }
            let label = small(format!("{}  #{name}", icon::LINK_SIMPLE)).color(c.muted);
            if ui
                .add(
                    Button::new(label)
                        .fill(mix(c.panel, c.ink, 9))
                        .corner_radius(12),
                )
                .on_hover_text("Унаследованный тег")
                .clicked()
            {
                app.tag_clicked(ui.ctx(), format!("#{name}"));
            }
        }
    });
}

fn actions(
    app: &mut App,
    ui: &mut Ui,
    task: &Task,
    detail: &Detail,
    today: NaiveDate,
    c: Palette,
) -> bool {
    let mut result = false;
    ui.horizontal_wrapped(|ui| {
        let narrow = ui.available_width() < 460.;
        ui.spacing_mut().item_spacing = vec2(if narrow { 2. } else { 7. }, 4.);
        let due = visible_due(task, today);
        let label = match (due, task.slot) {
            (_, Slot::Evening) if due == Some(today) => "Этим вечером".into(),
            (None, Slot::Anytime) => "В любое время".into(),
            (None, Slot::Someday) => "Когда-нибудь".into(),
            (None, _) => "Когда".into(),
            _ => task_date::label(due, today),
        };
        let (symbol, tint) = if task.slot == Slot::Evening {
            (icon::MOON, c.accent)
        } else if due == Some(today) {
            (icon::SUN, c.gold)
        } else {
            (icon::CALENDAR_BLANK, c.muted)
        };
        let date = properties::button(ui, task, Field::Date, symbol, &label, tint, tint);
        let reminder = clock(task.time);
        let ink = if reminder.is_empty() {
            c.muted
        } else {
            c.accent
        };
        let time = properties::button(ui, task, Field::Clock, icon::BELL, &reminder, ink, ink)
            .on_hover_text("Время напоминания");
        let until = task.deadline.map_or_else(
            || "Срок".to_owned(),
            |date| format!("До {}", date.format("%d.%m")),
        );
        let ink = match task.deadline {
            Some(day) if day < today => c.red,
            Some(_) => c.gold,
            None => c.muted,
        };
        let deadline = properties::button(ui, task, Field::Deadline, icon::FLAG, &until, ink, ink)
            .on_hover_text("Крайний срок");
        // In a wrapped layout available_width() is the entire row, even
        // after the calendar and clock have consumed their space.
        let gap = ui.available_size_before_wrap().x - if narrow { 120. } else { 145. };
        if gap > 0. {
            ui.add_space(gap);
        }
        let ink = priority_color(task.priority, &c);
        let priority = properties::button(
            ui,
            task,
            Field::Priority,
            icon::LIST_NUMBERS,
            &format!("P{}", task.priority),
            ink,
            ink,
        )
        .on_hover_text(properties::priority_name(task.priority));
        let repeat = properties::button(
            ui,
            task,
            Field::Repeat,
            icon::REPEAT,
            "",
            if task.repeat.is_some() {
                c.accent
            } else {
                c.muted
            },
            c.muted,
        )
        .on_hover_text(
            task.repeat
                .map_or_else(|| "Без повтора".into(), Repeat::label),
        );
        ui.menu_button(RichText::new(icon::DOTS_THREE).size(18.), |ui| {
            if ui.button("Изменить название").clicked() {
                Inline::start(app, task, Edit::Title, task.title.clone(), false);
                ui.close_menu();
            }
            if detail.primary {
                if ui.button("Изменить описание").clicked() {
                    Inline::start(
                        app,
                        task,
                        Edit::Description,
                        detail.description().into(),
                        false,
                    );
                    ui.close_menu();
                }
                if ui.button("Добавить пункт списка").clicked() {
                    Inline::start(
                        app,
                        task,
                        Edit::Description,
                        detail.description().into(),
                        true,
                    );
                    ui.close_menu();
                }
                if ui.button("Преобразовать в заметку").clicked() {
                    ui.close_menu();
                    app.convert_entry(task.entry_id, EntryKind::Note);
                    result = true;
                }
                if ui.button("Преобразовать в сниппет").clicked() {
                    ui.close_menu();
                    app.convert_entry(task.entry_id, EntryKind::Snippet);
                    result = true;
                }
                ui.separator();
                if ui.button("В архив").clicked() {
                    ui.close_menu();
                    app.shelf_targets(vec![task.entry_id], ShelfAction::Archive);
                    result = true;
                }
                if ui.button(RichText::new("В корзину").color(c.red)).clicked() {
                    ui.close_menu();
                    app.shelf_targets(vec![task.entry_id], ShelfAction::Trash);
                    result = true;
                }
            } else if ui.button("Открыть заметку").clicked() {
                ui.close_menu();
                app.open_task_note(task.entry_id);
                result = true;
            }
        });
        if let Some(draft) = properties::show(
            ui,
            task,
            [
                (Field::Date, date),
                (Field::Clock, time),
                (Field::Deadline, deadline),
                (Field::Priority, priority),
                (Field::Repeat, repeat),
            ],
        ) {
            properties::save(app, ui.ctx(), task, &draft);
            result = true;
        }
    });
    result
}
