//! Small controls shared by standalone tasks and checkboxes from a note.
//! The popup owns only its transient inputs. Saving still goes through the
//! same checked, undoable store operation as the full task form.
use super::*;
use stash::recurrence::DAY_NAMES;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::ui) enum Field {
    Date,
    Clock,
    Deadline,
    Repeat,
    Priority,
}

#[derive(Clone)]
struct Menu {
    owner: Id,
    month: NaiveDate,
    selected: Option<NaiveDate>,
    slot: Slot,
    destinations: bool,
    start: Option<NaiveDate>,
    time: String,
    invalid_time: bool,
}

fn id() -> Id {
    Id::new("task-property-popup")
}

impl TaskView {
    pub(crate) fn properties_open(ctx: &Context) -> bool {
        ctx.memory(|m| m.is_popup_open(id()))
    }
}

// Navigating away or changing filters can remove the anchor before egui
// receives a click outside it. Never leave a hidden popup capturing input.
pub(in crate::ui) fn finish(ctx: &Context) {
    if TaskView::properties_open(ctx) && ctx.data_mut(|d| d.remove_temp::<bool>(id())).is_none() {
        ctx.memory_mut(|m| m.close_popup());
    }
}

pub(in crate::ui) fn save(app: &mut App, ctx: &Context, task: &Task, draft: &TaskDraft) {
    if let Err(err) = app.save_task(Some(task), draft) {
        app.error(format!("Не удалось изменить задачу. {err:#}"));
        ctx.memory_mut(|m| m.close_popup());
    }
    ctx.request_repaint();
}

pub(in crate::ui) fn toolbar(app: &mut App, ui: &mut Ui, task: &Task, button: &Response) {
    if let Some(draft) = show(ui, task, [(Field::Date, button.clone())]) {
        save(app, ui.ctx(), task, &draft);
    }
}

pub(in crate::ui) fn button(
    ui: &mut Ui,
    task: &Task,
    field: Field,
    glyph: &str,
    text: &str,
    color: Color32,
    ink: Color32,
) -> Response {
    let id = Id::new(("task-property", task.entry_id, task.marker, field));
    let font = FontId::proportional(15.);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), ink);
    let (_, rect) = ui.allocate_space(vec2(galley.size().x + 30., galley.size().y.max(18.) + 8.));
    // The editor flushes on press and switches to the reader before the
    // release. A stable id keeps the original click addressed to this task.
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect.expand2(vec2(4., 0.)), 6, palette(ui.ctx()).hover);
    }
    controls::glyph(
        ui.painter(),
        rect.left_center() + vec2(12., 0.),
        glyph,
        18.,
        color,
    );
    let top = controls::label_top(ui.painter(), rect.center().y, font);
    ui.painter()
        .galley(pos2(rect.left() + 27., top), galley, ink);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub(in crate::ui) fn show<const N: usize>(
    ui: &Ui,
    task: &Task,
    buttons: [(Field, Response); N],
) -> Option<TaskDraft> {
    let ctx = ui.ctx();
    let id = id();
    let now = Local::now().naive_local();
    let today = now.date();
    let due = visible_due(task, today);
    // The toolbar reuses its button for every selection. Never transfer an
    // unconfirmed reminder or a browsed month to another task.
    let owner = |button: &Response| button.id.with((task.entry_id, task.marker));
    if let Some((field, button)) = buttons.iter().find(|(_, button)| button.clicked()) {
        let active = TaskView::properties_open(ctx)
            && ctx.data(|d| {
                d.get_temp::<Menu>(id)
                    .is_some_and(|m| m.owner == owner(button))
            });
        if active {
            ctx.memory_mut(|m| m.close_popup());
            return None;
        }
        let due = if *field == Field::Deadline {
            task.deadline
        } else {
            due
        };
        text_edit::TextEditState::default().store(ctx, id.with("clock"));
        if *field == Field::Clock {
            ctx.memory_mut(|m| m.request_focus(id.with("clock")));
        }
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Menu {
                    owner: owner(button),
                    month: due.unwrap_or(today),
                    selected: due,
                    slot: task.slot,
                    destinations: false,
                    start: task.due,
                    time: clock(task.time),
                    invalid_time: false,
                },
            )
        });
        ctx.memory_mut(|m| m.open_popup(id));
    }
    if !TaskView::properties_open(ctx) || !ui.is_enabled() {
        return None;
    }
    let mut state = ctx.data(|d| d.get_temp::<Menu>(id))?;
    let (field, button) = buttons.iter().find(|(_, b)| owner(b) == state.owner)?;
    if !ui.is_rect_visible(button.rect) {
        return None;
    }
    let change = attached(ui, id, button, |ui| match field {
        Field::Date | Field::Clock => {
            ui.set_width(238.);
            let screen = ui.ctx().screen_rect();
            let room =
                (screen.bottom() - button.rect.bottom()).max(button.rect.top() - screen.top());
            let margin = Frame::popup(ui.style()).total_margin().sum().y;
            // egui remembers the size of the previous popup under this id.
            // A priority menu must not leave a 4-row viewport for the calendar.
            ui.set_max_height((room - margin).max(100.));
            let mut scroll = ScrollArea::vertical()
                .id_salt("when")
                .stick_to_bottom(state.destinations);
            if button.clicked() {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(ui, |ui| state.date(ui, task, today)).inner
        }
        Field::Deadline => {
            ui.set_width(290.);
            if task_date::picker(ui, &mut state.selected, &mut state.month, today) {
                ui.memory_mut(|m| m.close_popup());
                if state.selected != task.deadline {
                    return Some(TaskDraft {
                        deadline: state.selected,
                        ..task.into()
                    });
                }
            }
            None
        }
        Field::Repeat => {
            let rule = repetition(ui, task.repeat, due.unwrap_or(today))?;
            let mut draft = TaskDraft::from(task);
            set_repeat(&mut draft, state.start, due, rule, now);
            Some(draft)
        }
        Field::Priority => priority(ui, task.priority).map(|priority| TaskDraft {
            priority,
            ..task.into()
        }),
    })
    .flatten();
    if TaskView::properties_open(ctx) {
        ctx.data_mut(|d| {
            d.insert_temp(id, state);
            d.insert_temp(id, true);
        });
    }
    change
}

pub(super) fn attached<R>(
    ui: &Ui,
    id: Id,
    button: &Response,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let screen = ui.ctx().screen_rect();
    let below = screen.bottom() - button.rect.bottom();
    let above = button.rect.top() - screen.top();
    let side = if above > below {
        AboveOrBelow::Above
    } else {
        AboveOrBelow::Below
    };
    popup_above_or_below_widget(
        ui,
        id,
        button,
        side,
        PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            ui.spacing_mut().interact_size.y = 30.;
            content(ui)
        },
    )
}

/// The same compact menu is anchored to the selected row's toolbar, the
/// expanded task, or a checkbox in a note. Only an explicit choice commits.
impl Menu {
    fn date(&mut self, ui: &mut Ui, task: &Task, today: NaiveDate) -> Option<TaskDraft> {
        let c = palette(ui.ctx());
        ui.spacing_mut().item_spacing = vec2(3., 1.);
        ui.spacing_mut().interact_size.y = 24.;
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
        ui.painter().text(
            header.center(),
            Align2::CENTER_CENTER,
            "Когда",
            bold_font(13.),
            c.muted,
        );
        ui.painter().hline(
            header.x_range(),
            header.bottom(),
            Stroke::new(1_f32, c.line),
        );
        ui.add_space(3.);
        let mut apply = false;
        let evening = self.slot == Slot::Evening;
        for (scope, slot) in [(Some(Scope::Today), Slot::Inbox), (None, Slot::Evening)] {
            let active = self.selected == Some(today) && evening == (slot == Slot::Evening);
            if shortcut(ui, scope, active) {
                self.selected = Some(today);
                self.slot = slot;
                apply = true;
            }
        }
        if let Some(day) = task_date::mini(ui, self.selected, &mut self.month, today) {
            self.selected = Some(day);
            self.slot = Slot::Inbox;
            apply = true;
        }
        ui.separator();
        let mut destination = None;
        if shortcut(ui, Some(Scope::Someday), self.slot == Slot::Someday) {
            destination = Some(Slot::Someday);
        }
        apply |= self.reminder(ui, task, c);

        if self.destinations {
            for (scope, slot) in [(Scope::Inbox, Slot::Inbox), (Scope::Backlog, Slot::Anytime)] {
                let active = self.selected.is_none() && self.slot == slot;
                if shortcut(ui, Some(scope), active) {
                    destination = Some(slot);
                }
            }
        }
        ui.add_space(2.);
        ui.horizontal(|ui| {
            let clear = Button::new(RichText::new("Очистить").size(13.))
                .corner_radius(10)
                .stroke(Stroke::NONE);
            if ui
                .add_sized([ui.available_width() - 26., 26.], clear)
                .on_hover_text("Убрать дату, повтор и напоминание")
                .clicked()
            {
                destination = Some(Slot::Inbox);
            }
            let arrow = if self.destinations {
                icon::CARET_DOWN
            } else {
                icon::CARET_UP
            };
            if small_tool(ui, arrow, "Без даты · Входящие или В любое время", c.muted).clicked()
            {
                self.destinations = !self.destinations;
            }
        });

        if destination.is_none() && !apply {
            return None;
        }
        let mut draft = TaskDraft::from(task);
        if let Some(slot) = destination {
            set_day(&mut draft, None);
            draft.slot = slot;
        } else {
            if self.selected != visible_due(task, today) {
                set_day(&mut draft, self.selected);
            }
            draft.slot = self.slot;
            draft.time = if self.time.trim().is_empty() {
                None
            } else if let Ok(time) = NaiveTime::parse_from_str(self.time.trim(), "%H:%M") {
                if draft.due.is_none() {
                    set_day(&mut draft, Some(today));
                }
                Some(time)
            } else {
                self.invalid_time = true;
                ui.memory_mut(|m| m.request_focus(id().with("clock")));
                return None;
            };
        }
        ui.memory_mut(|m| m.close_popup());
        (draft != task.into()).then_some(draft)
    }

    fn reminder(&mut self, ui: &mut Ui, task: &Task, c: Palette) -> bool {
        let clock = id().with("clock");
        let mut apply = false;
        ui.horizontal(|ui| {
            let editing =
                !self.time.is_empty() || task.time.is_some() || ui.memory(|m| m.has_focus(clock));
            let (mark, hint, width) = if editing {
                (icon::BELL, "ЧЧ:ММ", ui.available_width() - 82.)
            } else {
                (
                    icon::PLUS,
                    "Добавить напоминание",
                    ui.available_width() - 32.,
                )
            };
            let edit = ui.add(
                TextEdit::singleline(&mut self.time)
                    .id(clock)
                    .desired_width(width)
                    .font(FontId::proportional(14.))
                    .hint_text(RichText::new(hint).color(c.muted))
                    .char_limit(5)
                    .frame(false)
                    .margin(Margin {
                        left: 30,
                        right: 2,
                        top: 4,
                        bottom: 4,
                    }),
            );
            let ink = if edit.hovered() || edit.has_focus() {
                c.accent
            } else {
                c.muted
            };
            controls::glyph(
                ui.painter(),
                edit.rect.left_center() - vec2(15., 0.),
                mark,
                16.,
                ink,
            );
            if edit.gained_focus() {
                edit.scroll_to_me(None);
            }
            if edit.changed() {
                self.invalid_time = false;
            }
            if editing {
                if small_tool(ui, icon::X, "Убрать напоминание", c.muted).clicked()
                {
                    self.time.clear();
                    apply = true;
                }
                apply |= small_tool(ui, icon::CHECK, "Сохранить напоминание", c.accent).clicked()
                    || edit.lost_focus()
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            }
        });
        if self.invalid_time {
            ui.label(
                RichText::new("Укажите время в формате ЧЧ:ММ")
                    .size(13.)
                    .color(c.red),
            );
        }
        apply
    }
}

// Evening is the only shortcut without a matching sidebar list.
fn shortcut(ui: &mut Ui, scope: Option<Scope>, active: bool) -> bool {
    let c = palette(ui.ctx());
    let label = scope.map_or("Этим вечером", |scope| SCOPES[scope.index()].1);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), active, label)
    });
    let hot = response.hovered() || response.has_focus();
    let p = ui.painter();
    let ink = if active {
        let fill = if hot { mix(c.fill, c.ink, 12) } else { c.fill };
        p.rect_filled(rect, 6, fill);
        c.on_fill
    } else {
        if hot {
            p.rect_filled(rect, 6, c.hover);
        }
        c.ink
    };
    let center = rect.left_center() + vec2(15., 0.);
    if let Some(scope) = scope {
        planner::scope_icon(p, center, 14., scope, c);
    } else {
        let moon = if active { ink } else { priority_color(3, &c) };
        controls::glyph(p, center, icon::MOON, 16., moon);
    }
    let font = FontId::proportional(14.);
    let top = controls::label_top(p, center.y, font.clone());
    p.text(
        pos2(rect.left() + 30., top),
        Align2::LEFT_TOP,
        label,
        font,
        ink,
    );
    if active {
        controls::glyph(
            p,
            rect.right_center() - vec2(15., 0.),
            icon::CHECK,
            16.,
            ink,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub(super) fn set_day(draft: &mut TaskDraft, due: Option<NaiveDate>) {
    if due.is_none() || draft.slot != Slot::Evening {
        draft.slot = Slot::Inbox;
    }
    draft.due = due;
    match (due, draft.repeat) {
        (None, _) => {
            draft.time = None;
            draft.repeat = None;
        }
        (Some(day), Some(rule @ Repeat::Weekly(_))) => draft.due = rule.on_or_after(day),
        (Some(day), Some(Repeat::Monthly(_))) => draft.repeat = Some(Repeat::Monthly(day.day())),
        (Some(day), Some(Repeat::Yearly(..))) => {
            draft.repeat = Some(Repeat::Yearly(day.month(), day.day()))
        }
        _ => {}
    }
}

pub(super) fn set_repeat(
    draft: &mut TaskDraft,
    start: Option<NaiveDate>,
    visible: Option<NaiveDate>,
    repeat: Option<Repeat>,
    now: NaiveDateTime,
) {
    draft.repeat = repeat;
    if repeat.is_some() && draft.slot != Slot::Evening {
        draft.slot = Slot::Inbox;
    }
    draft.due = match repeat {
        Some(rule) => match start.filter(|day| *day > now.date()) {
            Some(start) => rule.on_or_after(start),
            None => rule.first(now, draft.time),
        },
        // When stopping an old series, keep the visible occurrence.
        None => visible,
    };
}

pub(in crate::ui) fn priority_name(p: u8) -> &'static str {
    match p {
        1 => "Срочный приоритет",
        2 => "Высокий приоритет",
        3 => "Средний приоритет",
        _ => "Обычный приоритет",
    }
}

// Keep a light selection even on saturated themes. Keyboard focus and
// hover have a separate tint, including on an already selected weekday.
fn choice(ui: &mut Ui, label: &str, active: bool, width: f32, c: Palette) -> (Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), active, label)
    });
    let hot = response.hovered() || response.has_focus();
    let fill = if response.is_pointer_button_down_on() {
        mix(c.panel, c.accent, 23)
    } else if hot {
        mix(if active { c.selected } else { c.panel }, c.accent, 11)
    } else if active {
        c.selected
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7, fill);
    (rect, response.on_hover_cursor(CursorIcon::PointingHand))
}

fn option(ui: &mut Ui, label: &str, active: bool, priority: Option<u8>) -> bool {
    let c = palette(ui.ctx());
    let (rect, response) = choice(ui, label, active, ui.available_width(), c);
    let p = ui.painter();
    let mut pos = rect.left_center() + vec2(10., 0.);
    if let Some(n) = priority {
        p.text(
            pos,
            Align2::LEFT_CENTER,
            format!("P{n}"),
            bold_font(14.),
            priority_color(n, &c),
        );
        pos.x += 30.;
    }
    p.text(
        pos,
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.),
        c.ink,
    );
    if active {
        controls::glyph(
            p,
            rect.right_center() - vec2(15., 0.),
            icon::CHECK,
            16.,
            c.accent,
        );
    }
    response.clicked()
}

pub(in crate::ui) fn priority(ui: &mut Ui, current: u8) -> Option<u8> {
    ui.set_width(232.);
    for p in 1..=4 {
        if option(ui, priority_name(p), current == p, Some(p)) {
            ui.memory_mut(|m| m.close_popup());
            return (current != p).then_some(p);
        }
    }
    None
}

pub(in crate::ui) fn repetition(
    ui: &mut Ui,
    current: Option<Repeat>,
    day: NaiveDate,
) -> Option<Option<Repeat>> {
    ui.set_width(278.);
    ui.spacing_mut().item_spacing.y = 3.;
    let mut next = current;
    for choice in [
        None,
        Some(Repeat::Weekly(127)),
        Some(Repeat::Weekly(31)),
        Some(Repeat::Weekly(96)),
        Some(Repeat::Monthly(day.day())),
        Some(Repeat::Yearly(day.month(), day.day())),
    ] {
        let label = choice.map_or_else(|| "Без повтора".to_owned(), Repeat::label);
        if option(ui, &label, current == choice, None) {
            next = choice;
            ui.memory_mut(|m| m.close_popup());
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        let mask = if let Some(Repeat::Weekly(days)) = next {
            days
        } else {
            0
        };
        let c = palette(ui.ctx());
        let width = (ui.available_width() - 6. * ui.spacing().item_spacing.x) / 7.;
        for (i, name) in DAY_NAMES.iter().enumerate() {
            let bit = 1 << i;
            let active = mask & bit != 0;
            let (rect, response) = choice(ui, name, active, width, c);
            let (font, ink) = if active {
                (bold_font(13.5), mix(c.accent, c.ink, 24))
            } else {
                (FontId::proportional(13.5), c.muted)
            };
            ui.painter()
                .text(rect.center(), Align2::CENTER_CENTER, *name, font, ink);
            if response.clicked() {
                let days = mask ^ bit;
                next = (days != 0).then_some(Repeat::Weekly(days));
            }
        }
    });
    (next != current).then_some(next)
}
