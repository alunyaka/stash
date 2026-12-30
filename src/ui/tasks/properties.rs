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
    if let Some((field, button)) = buttons.iter().find(|(_, button)| button.clicked()) {
        let active = TaskView::properties_open(ctx)
            && ctx.data(|d| d.get_temp::<Menu>(id).is_some_and(|m| m.owner == button.id));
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
                    owner: button.id,
                    month: due.unwrap_or(today),
                    selected: due,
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
    let (field, button) = buttons.iter().find(|(_, b)| b.id == state.owner)?;
    if !ui.is_rect_visible(button.rect) {
        return None;
    }
    let change = attached(ui, id, button, |ui| match field {
        Field::Date | Field::Clock => state.date(ui, task, today),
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

impl Menu {
    fn date(&mut self, ui: &mut Ui, task: &Task, today: NaiveDate) -> Option<TaskDraft> {
        ui.set_width(290.);
        let day_picked = task_date::picker(ui, &mut self.selected, &mut self.month, today);
        ui.separator();
        let mut apply = day_picked;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::BELL)
                    .size(18.)
                    .color(palette(ui.ctx()).muted),
            )
            .on_hover_text("Время напоминания");
            let edit = ui.add(
                TextEdit::singleline(&mut self.time)
                    .id(id().with("clock"))
                    .desired_width(62.)
                    .hint_text("ЧЧ:ММ")
                    .char_limit(5)
                    .margin(Margin::symmetric(8, 6)),
            );
            if edit.changed() {
                self.invalid_time = false;
            }
            if !self.time.is_empty()
                && small_tool(ui, icon::X, "Убрать напоминание", palette(ui.ctx()).muted).clicked()
            {
                self.time.clear();
                apply = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                apply |= primary(ui, "Готово").clicked()
                    || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            });
        });
        let mut slot = None;
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for (value, label) in [
                (Slot::Evening, "Этим вечером"),
                (Slot::Inbox, "Входящие"),
                (Slot::Anytime, "В любое время"),
                (Slot::Someday, "Когда-нибудь"),
            ] {
                if ui
                    .selectable_label(
                        task.slot == value && (value == Slot::Evening || task.due.is_none()),
                        label,
                    )
                    .clicked()
                {
                    slot = Some(value);
                }
            }
        });
        if let Some(value) = slot {
            let mut draft = TaskDraft::from(task);
            if value == Slot::Evening {
                set_day(&mut draft, Some(today));
            } else {
                set_day(&mut draft, None);
            }
            draft.slot = value;
            ui.memory_mut(|m| m.close_popup());
            return (draft != task.into()).then_some(draft);
        }
        if apply {
            let mut draft = TaskDraft::from(task);
            if self.selected != visible_due(task, today) || day_picked && self.selected.is_none() {
                set_day(&mut draft, self.selected);
                if self.selected.is_none() {
                    self.time.clear();
                }
            }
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
            ui.memory_mut(|m| m.close_popup());
            return (draft != task.into()).then_some(draft);
        }
        if self.invalid_time {
            ui.colored_label(palette(ui.ctx()).red, "Укажите время в формате ЧЧ:ММ");
        }
        None
    }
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
