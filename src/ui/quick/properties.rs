//! The controls override individual fields, never the editor's text or undo history.
//! Preview and save share the same checkbox parser and recurrence rules.
use super::*;
use crate::ui::tasks::{priority_color, properties as menus};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use stash::recurrence::Repeat;

#[derive(Default)]
pub(super) struct Properties {
    pub(super) location: Option<Location>,
    // None follows the text. Some(None) explicitly removes a detected value.
    day: Option<Option<NaiveDate>>,
    preset_day: Option<NaiveDate>,
    deadline: Option<Option<NaiveDate>>,
    slot: Option<tasks::Slot>,
    clock: Option<Option<NaiveTime>>,
    repeat: Option<Option<Repeat>>,
    priority: Option<u8>,
    done: Option<bool>,
    month: Option<NaiveDate>,
    preview: Option<(String, NaiveDateTime, tasks::Task)>,
}

impl Properties {
    pub(super) fn preset(&mut self, input: &tasks::TaskDraft) {
        self.preset_day = input.due;
        self.clock = input.time.map(Some);
        self.deadline = input.deadline.map(Some);
        self.repeat = input.repeat.map(Some);
        self.priority = (input.priority != 4).then_some(input.priority);
        self.slot = (input.slot != tasks::Slot::Inbox).then_some(input.slot);
    }

    pub(super) fn changed(&self) -> bool {
        self.location.is_some()
            || self.day.is_some()
            || self.preset_day.is_some()
            || self.slot.is_some()
            || self.deadline.is_some()
            || self.clock.is_some()
            || self.repeat.is_some()
            || self.priority.is_some()
            || self.done.is_some()
    }

    fn resolve(&self, mut draft: tasks::TaskDraft, now: NaiveDateTime) -> tasks::TaskDraft {
        draft.priority = self.priority.unwrap_or(draft.priority);
        draft.due = self.day.unwrap_or(draft.due.or(self.preset_day));
        draft.deadline = self.deadline.unwrap_or(draft.deadline);
        draft.slot = self.slot.unwrap_or(draft.slot);
        draft.time = self.clock.unwrap_or(draft.time);
        draft.repeat = self.repeat.unwrap_or(draft.repeat);
        if let Some(rule) = draft.repeat {
            draft.due = match draft.due {
                Some(start) => rule.on_or_after(start),
                None => rule.first(now, draft.time),
            };
        } else if draft.time.is_some() {
            draft.due.get_or_insert(now.date());
        }
        match (draft.due, draft.slot) {
            (None, tasks::Slot::Inbox | tasks::Slot::Evening) if self.location.is_some() => {
                draft.slot = tasks::Slot::Anytime;
            }
            (Some(_), tasks::Slot::Anytime | tasks::Slot::Someday)
            | (None, tasks::Slot::Evening) => draft.slot = tasks::Slot::Inbox,
            _ => {}
        }
        if let Some(done) = self.done {
            draft.completed = done.then_some(now.date());
        }
        draft
    }

    fn preview(&mut self, body: &str, now: NaiveDateTime) -> (tasks::TaskDraft, bool) {
        // A pasted multi-megabyte log below the title must not affect frame time.
        let first = body.trim_start().lines().next().unwrap_or_default();
        if first.len() <= task_input::MAX_LIVE_BYTES {
            let minute = now.date().and_hms_opt(now.hour(), now.minute(), 0).unwrap();
            if !self
                .preview
                .as_ref()
                .is_some_and(|(s, at, _)| s == first && *at == minute)
            {
                let source = task_input::prepare(&task_markdown(first), None, false, now);
                self.preview = tasks::parse(0, &source, &[])
                    .into_iter()
                    .next()
                    .map(|t| (first.to_owned(), minute, t));
            }
            if let Some((_, _, task)) = &self.preview {
                return (
                    self.resolve(task.into(), now),
                    self.done.unwrap_or(task.done),
                );
            }
        }
        (
            self.resolve(tasks::TaskDraft::default(), now),
            self.done.unwrap_or(false),
        )
    }

    pub(super) fn prepare(&self, body: &str, now: NaiveDateTime) -> anyhow::Result<String> {
        let mut source = task_input::prepare(&task_markdown(body.trim_start()), None, false, now);
        if !self.changed() {
            return Ok(source);
        }
        // Only the primary task is controlled by this toolbar. Child checkboxes
        // and the description retain their own tags, dates and line endings.
        let first = source.lines().next().unwrap_or_default();
        if let Some(task) = tasks::parse(0, first, &[]).first() {
            let draft = self.resolve(task.into(), now);
            let mut line = draft.line(Some(task))?;
            if let Some(done) = self.done {
                line.replace_range(1..2, if done { "x" } else { " " });
            }
            source.replace_range(task.marker..task.marker + task.source.len(), &line);
        }
        Ok(source)
    }

    pub(super) fn circle(&mut self, ui: &mut Ui, body: &str) -> bool {
        let now = Local::now().naive_local();
        let (draft, done) = self.preview(body, now);
        let (rect, response) = ui.allocate_exact_size(vec2(24., 30.), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), done, &draft.title)
        });
        let c = palette(ui.ctx());
        let color = if done || response.hovered() || response.has_focus() {
            c.accent
        } else if draft.priority == 4 {
            c.muted
        } else {
            priority_color(draft.priority, &c)
        };
        let fill = if done { color } else { Color32::TRANSPARENT };
        ui.painter()
            .circle(rect.center(), 10., fill, Stroke::new(1.6_f32, color));
        if done {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                icon::CHECK,
                FontId::proportional(16.),
                c.on_fill,
            );
        }
        let hint = if done {
            "Вернуть в работу"
        } else if draft.repeat.is_some() {
            "Выполнить и перенести на следующую дату"
        } else {
            "Выполнить задачу"
        };
        if response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked()
        {
            if let (false, Some(rule), Some(day)) = (done, draft.repeat, draft.due) {
                self.day = rule.after(day.max(now.date())).map(Some);
            } else {
                self.done = Some(!done);
            }
            return true;
        }
        false
    }

    pub(super) fn show(&mut self, ui: &mut Ui, body: &str) -> bool {
        let now = Local::now().naive_local();
        let today = now.date();
        let (draft, _) = self.preview(body, now);
        let c = palette(ui.ctx());
        let ink = theme::mix(c.ink, c.muted, 46);
        let when = match (draft.due, draft.slot) {
            (Some(day), tasks::Slot::Evening) if day == today => "Этим вечером".into(),
            (Some(day), _) => date_name(day, today),
            (None, tasks::Slot::Anytime) => "В любое время".into(),
            (None, tasks::Slot::Someday) => "Когда-нибудь".into(),
            _ => "Входящие".into(),
        };
        let day = draft.due.unwrap_or(today);
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.spacing_mut().button_padding = vec2(5., 3.);
            let (symbol, color) = if draft.slot == tasks::Slot::Evening {
                (icon::MOON, c.accent)
            } else if draft.due == Some(today) {
                (icon::SUN, c.gold)
            } else {
                (
                    icon::CALENDAR_BLANK,
                    if draft.due.is_some() { c.accent } else { ink },
                )
            };
            let calendar = property(ui, symbol, &when, color).on_hover_text("Запланировать задачу");
            if calendar.clicked() {
                self.month = Some(day);
            }
            changed |= popup(ui, &calendar, |ui| self.calendar(ui, &draft, today));
            let clock = draft
                .time
                .map_or_else(|| "Напомнить".into(), |t| t.format("%H:%M").to_string());
            let alarm = property(
                ui,
                icon::BELL,
                &clock,
                if draft.time.is_some() { c.accent } else { ink },
            );
            changed |= popup(ui, &alarm, |ui| self.clock_menu(ui, &draft));
            ui.separator();
            let end = draft.deadline.map_or_else(
                || "Крайний срок".into(),
                |day| {
                    if day == today {
                        "Сегодня".into()
                    } else if today.succ_opt() == Some(day) {
                        "До завтра".into()
                    } else if day < today {
                        format!("До {}", day.format("%d.%m.%Y"))
                    } else {
                        format!("До {}", date_name(day, today))
                    }
                },
            );
            let flag = property(
                ui,
                icon::FLAG,
                &end,
                if draft.deadline.is_some() {
                    c.gold
                } else {
                    ink
                },
            )
            .on_hover_text("Крайний срок");
            if flag.clicked() {
                self.month = Some(draft.deadline.unwrap_or(day));
            }
            changed |= popup(ui, &flag, |ui| {
                ui.set_width(290.);
                let mut end = draft.deadline;
                let month = self.month.get_or_insert(today);
                if task_date::picker(ui, &mut end, month, today) {
                    self.deadline = Some(end);
                    ui.memory_mut(|m| m.close_popup());
                    return true;
                }
                false
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let priority = if draft.priority == 4 {
                    tool(ui, icon::DOTS_THREE, "Приоритет", c.muted)
                } else {
                    let color = priority_color(draft.priority, &c);
                    property(ui, icon::FLAG, &format!("P{}", draft.priority), color)
                        .on_hover_text(menus::priority_name(draft.priority))
                };
                changed |= popup(ui, &priority, |ui| {
                    if let Some(next) = menus::priority(ui, draft.priority) {
                        self.priority = Some(next);
                        return true;
                    }
                    false
                });
                let rule = tool(
                    ui,
                    icon::REPEAT,
                    &draft.repeat.map_or_else(|| "Повтор".into(), Repeat::label),
                    if draft.repeat.is_some() {
                        c.accent
                    } else {
                        c.muted
                    },
                );
                changed |= popup(ui, &rule, |ui| {
                    if let Some(next) = menus::repetition(ui, draft.repeat, day) {
                        if next.is_none() {
                            self.day = Some(draft.due);
                        }
                        self.repeat = Some(next);
                        return true;
                    }
                    false
                });
            });
        });
        changed
    }

    fn calendar(&mut self, ui: &mut Ui, draft: &tasks::TaskDraft, today: NaiveDate) -> bool {
        use tasks::Slot;
        ui.set_width(454.);
        let mut chosen = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(290.);
                let mut due = draft.due;
                let month = self.month.get_or_insert(today);
                if task_date::picker(ui, &mut due, month, today) {
                    chosen = Some((due, Slot::Inbox));
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                for (label, slot) in [
                    ("Входящие", Slot::Inbox),
                    ("Этим вечером", Slot::Evening),
                    ("В любое время", Slot::Anytime),
                    ("Когда-нибудь", Slot::Someday),
                ] {
                    if self.location.is_some() && slot == Slot::Inbox {
                        continue;
                    }
                    if compact_button(ui, label).clicked() {
                        chosen = Some(((slot == Slot::Evening).then_some(today), slot));
                    }
                }
            });
        });
        let Some((due, slot)) = chosen else {
            return false;
        };
        self.day = Some(due);
        self.slot = Some(slot);
        match (due, draft.repeat) {
            (None, _) => {
                self.repeat = Some(None);
                self.clock = Some(None);
            }
            (Some(day), Some(Repeat::Monthly(_))) => {
                self.repeat = Some(Some(Repeat::Monthly(day.day())))
            }
            (Some(day), Some(Repeat::Yearly(..))) => {
                self.repeat = Some(Some(Repeat::Yearly(day.month(), day.day())))
            }
            _ => {}
        }
        ui.memory_mut(|m| m.close_popup());
        true
    }

    fn clock_menu(&mut self, ui: &mut Ui, draft: &tasks::TaskDraft) -> bool {
        ui.set_width(182.);
        ui.spacing_mut().item_spacing.y = 6.;
        let (mut hour, mut minute) = draft.time.map_or((9, 0), |t| (t.hour(), t.minute()));
        let mut set = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.x = 40.;
            for (number, max) in [(&mut hour, 23), (&mut minute, 59)] {
                if max == 59 {
                    ui.label(":");
                }
                let edit = ui.add(
                    DragValue::new(number)
                        .range(0..=max)
                        .custom_formatter(|n, _| format!("{:02}", n as u32)),
                );
                set |= edit.changed() || edit.clicked();
            }
            if compact_button(ui, "Готово").clicked() {
                set = true;
                ui.memory_mut(|m| m.close_popup());
            }
        });
        if set {
            self.clock = Some(NaiveTime::from_hms_opt(hour, minute, 0));
        }
        for h in [9, 12, 15, 18] {
            if compact_button(ui, format!("{h:02}:00")).clicked() {
                self.clock = Some(NaiveTime::from_hms_opt(h, 0, 0));
                ui.memory_mut(|m| m.close_popup());
                return true;
            }
        }
        if compact_button(ui, "Без напоминания").clicked() {
            self.clock = Some(None);
            self.day = Some(draft.due);
            ui.memory_mut(|m| m.close_popup());
            return true;
        }
        set
    }
}

fn date_name(day: NaiveDate, today: NaiveDate) -> String {
    let date = task_date::label(Some(day), today);
    if date.chars().count() > 11 {
        day.format("%d.%m.%Y").to_string()
    } else {
        date
    }
}

fn property(ui: &mut Ui, glyph: &str, name: &str, ink: Color32) -> Response {
    let font = FontId::proportional(13.5);
    let galley = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font.clone(), ink);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 32., 30.), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
    let p = ui.painter();
    if r.hovered() || r.has_focus() {
        p.rect_filled(rect, 6, palette(ui.ctx()).hover);
    }
    controls::glyph(p, rect.left_center() + vec2(13., 0.), glyph, 16., ink);
    p.galley(
        pos2(
            rect.left() + 27.,
            controls::label_top(p, rect.center().y, font),
        ),
        galley,
        ink,
    );
    r.on_hover_cursor(CursorIcon::PointingHand)
}

fn popup(ui: &mut Ui, button: &Response, content: impl FnOnce(&mut Ui) -> bool) -> bool {
    let id = button.id.with("property");
    if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    popup_below_widget(
        ui,
        id,
        button,
        PopupCloseBehavior::CloseOnClickOutside,
        content,
    )
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 8, 21)
            .unwrap()
            .and_hms_opt(17, 0, 0)
            .unwrap()
    }

    #[test]
    fn overrides_preserve_tags_line_breaks_and_child_tasks() {
        let body =
            "- [ ] Проверить #логи завтра в 10:30 @p1  \r\nОписание\r\n- [x] Отправить @p3\r\n";
        let mut controls = Properties {
            priority: Some(2),
            repeat: Some(Some(Repeat::Weekly(31))),
            done: Some(true),
            ..Default::default()
        };
        let preview = controls.preview(body, now());
        let saved = controls.prepare(body, now()).unwrap();
        assert_eq!(saved, "- [x] Проверить #логи @due(2026-08-24T10:30) @repeat(mo,tu,we,th,fr) @p2 @done(2026-08-21)  \r\nОписание\r\n- [x] Отправить @p3\r\n");
        let task = &tasks::parse(0, &saved, &[])[0];
        assert_eq!(preview, (task.into(), true));
    }

    #[test]
    fn clear_detected_schedule_and_preserve_chosen_priority() {
        let body = "каждый понедельник в 16:30 Статус";
        let controls = Properties {
            day: Some(None),
            clock: Some(None),
            repeat: Some(None),
            priority: Some(1),
            ..Default::default()
        };
        assert_eq!(controls.prepare(body, now()).unwrap(), "- [ ] Статус @p1");
    }

    #[test]
    fn invalid_override_never_silently_saves_a_different_task() {
        let controls = Properties {
            day: Some(NaiveDate::from_ymd_opt(10000, 1, 1)),
            ..Default::default()
        };
        assert!(controls.prepare("Напомнить", now()).is_err());
    }

    #[test]
    fn undated_recurrence_skips_a_time_that_already_passed_today() {
        let controls = Properties {
            clock: Some(NaiveTime::from_hms_opt(10, 0, 0)),
            repeat: Some(Some(Repeat::Weekly(31))),
            ..Default::default()
        };
        assert_eq!(
            controls.prepare("Статус", now()).unwrap(),
            "- [ ] Статус @due(2026-08-24T10:00) @repeat(mo,tu,we,th,fr)"
        );
    }

    #[test]
    fn quick_properties_are_clickable_in_small_viewport() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut controls = Properties::default();
        let title = "Позвонить";
        let mut frame = |events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 330.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.add_space(52.);
                        controls.circle(ui, title);
                        controls.show(ui, title);
                    });
                },
            )
        };
        let mut click = |name: &str| {
            frame(vec![]);
            let output = frame(vec![]);
            let pos = output
                .shapes
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    Shape::Circle(c) if name == "Выполнить" && c.radius == 10. => {
                        Some(c.center)
                    }
                    Shape::Text(t) if t.galley.text().ends_with(name) => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {name}"));
            assert!(ctx.screen_rect().contains(pos), "{name} at {pos}");
            for pressed in [true, false] {
                frame(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
        };
        for name in [
            "Входящие",
            "Завтра",
            "Напомнить",
            "12:00",
            "Крайний срок",
            "Сегодня",
            icon::REPEAT,
            "Каждый день",
            icon::DOTS_THREE,
            "Высокий приоритет",
            "Выполнить",
        ] {
            click(name);
        }
        // As in the library, completing a repeating task advances its date.
        let after_tomorrow = Local::now().date_naive().succ_opt().unwrap().succ_opt();
        assert_eq!(controls.day, Some(after_tomorrow));
        assert_eq!(controls.deadline, Some(Some(Local::now().date_naive())));
        assert!(controls.done.is_none());
        assert_eq!(controls.clock, Some(NaiveTime::from_hms_opt(12, 0, 0)));
        assert_eq!(controls.repeat, Some(Some(Repeat::Weekly(127))));
        assert_eq!(controls.priority, Some(2));
    }
}
