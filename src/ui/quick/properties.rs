//! The controls override individual fields, never the editor's text or undo history.
//! Preview and save share the same checkbox parser and recurrence rules.
use super::*;
use crate::ui::tasks::priority_color;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use stash::recurrence::{Repeat, DAY_NAMES};

#[derive(Default)]
pub(super) struct Properties {
    // None follows the text. Some(None) explicitly removes a detected value.
    day: Option<Option<NaiveDate>>,
    clock: Option<Option<NaiveTime>>,
    repeat: Option<Option<Repeat>>,
    priority: Option<u8>,
    done: Option<bool>,
    month: Option<NaiveDate>,
    preview: Option<(String, NaiveDateTime, tasks::Task)>,
}

impl Properties {
    pub(super) fn changed(&self) -> bool {
        self.day.is_some()
            || self.clock.is_some()
            || self.repeat.is_some()
            || self.priority.is_some()
            || self.done.is_some()
    }

    fn resolve(&self, mut draft: tasks::TaskDraft, now: NaiveDateTime) -> tasks::TaskDraft {
        draft.priority = self.priority.unwrap_or(draft.priority);
        draft.due = self.day.unwrap_or(draft.due);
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
        let color = if done || response.hovered() || response.has_focus() || draft.priority == 4 {
            c.accent
        } else {
            priority_color(draft.priority, &c)
        };
        let fill = if done {
            color
        } else {
            theme::mix(c.panel, color, 7)
        };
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
        let ink = theme::mix(c.ink, c.muted, 55);
        let mut date = draft.due.map_or_else(
            || "Срок".to_owned(),
            |day| {
                let name = task_date::label(Some(day), today);
                if name.chars().count() > 12 {
                    day.format("%d.%m.%Y").to_string()
                } else {
                    name
                }
            },
        );
        if let Some(time) = draft.time {
            date.push_str(&format!(", {}", time.format("%H:%M")));
        }
        let repeat = draft
            .repeat
            .map_or_else(|| "Повтор".to_owned(), Repeat::label);
        let due_color = if draft.due.is_some() { c.accent } else { ink };
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            ui.spacing_mut().button_padding = vec2(3., 3.);
            let calendar = property(ui, icon::CALENDAR_BLANK, &date, due_color, due_color);
            let day = draft.due.unwrap_or(today);
            if calendar.clicked() {
                self.month = Some(day);
            }
            changed |= popup(ui, &calendar, |ui| self.calendar(ui, &draft, today));
            ui.separator();
            let rule = property(ui, icon::REPEAT, &repeat, c.muted, ink);
            changed |= popup(ui, &rule, |ui| self.repetition(ui, &draft, day));
            ui.separator();
            let flag = property(
                ui,
                icon::FLAG,
                priority_name(draft.priority),
                priority_color(draft.priority, &c),
                ink,
            );
            changed |= popup(ui, &flag, |ui| {
                ui.set_width(232.);
                for p in 1..=4 {
                    let name = if p == 4 {
                        "Без приоритета"
                    } else {
                        priority_name(p)
                    };
                    let label = RichText::new(format!("P{p}   {name}"))
                        .color(priority_color(p, &c))
                        .size(14.);
                    if ui.selectable_label(draft.priority == p, label).clicked() {
                        self.priority = Some(p);
                        ui.memory_mut(|m| m.close_popup());
                        return true;
                    }
                }
                false
            });
        });
        changed
    }

    fn calendar(&mut self, ui: &mut Ui, draft: &tasks::TaskDraft, today: NaiveDate) -> bool {
        ui.set_width(454.);
        let mut changed = false;
        let mut due = draft.due;
        let height = ui.ctx().screen_rect().height() - 30.;
        ScrollArea::vertical().max_height(height).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(290.);
                    let month = self.month.get_or_insert(today);
                    if task_date::picker(ui, &mut due, month, today) {
                        self.day = Some(due);
                        match (due, draft.repeat) {
                            (None, _) => {
                                self.repeat = Some(None);
                                self.clock = Some(None);
                                ui.memory_mut(|m| m.close_popup());
                            }
                            (Some(day), Some(Repeat::Monthly(_))) => {
                                self.repeat = Some(Some(Repeat::Monthly(day.day())))
                            }
                            (Some(day), Some(Repeat::Yearly(..))) => {
                                self.repeat = Some(Some(Repeat::Yearly(day.month(), day.day())))
                            }
                            _ => {}
                        }
                        changed = true;
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    let mut timed = draft.time.is_some();
                    let mut set = ui.checkbox(&mut timed, "Время").changed();
                    let (mut hour, mut minute) = draft
                        .time
                        .map_or((9, 0), |time| (time.hour(), time.minute()));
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
                            if edit.changed() || edit.clicked() {
                                timed = true;
                                set = true;
                            }
                        }
                    });
                    if set {
                        self.clock =
                            Some(timed.then(|| NaiveTime::from_hms_opt(hour, minute, 0).unwrap()));
                        changed = true;
                    }
                    for h in [9, 12, 15, 18] {
                        if compact_button(ui, format!("{h:02}:00")).clicked() {
                            self.clock = Some(NaiveTime::from_hms_opt(h, 0, 0));
                            changed = true;
                        }
                    }
                    if primary(ui, "Готово").clicked() {
                        ui.memory_mut(|m| m.close_popup());
                    }
                });
            });
        });
        changed
    }

    fn repetition(&mut self, ui: &mut Ui, draft: &tasks::TaskDraft, day: NaiveDate) -> bool {
        ui.set_width(278.);
        ui.spacing_mut().item_spacing.y = 3.;
        let mut next = draft.repeat;
        for choice in [
            None,
            Some(Repeat::Weekly(127)),
            Some(Repeat::Weekly(31)),
            Some(Repeat::Weekly(96)),
            Some(Repeat::Monthly(day.day())),
            Some(Repeat::Yearly(day.month(), day.day())),
        ] {
            let label = choice.map_or_else(|| "Без повтора".to_owned(), Repeat::label);
            if ui.selectable_value(&mut next, choice, label).clicked() {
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
            for (i, name) in DAY_NAMES.iter().enumerate() {
                let bit = 1 << i;
                if ui
                    .add(
                        Button::new(*name)
                            .selected(mask & bit != 0)
                            .min_size(vec2(36., 28.)),
                    )
                    .clicked()
                {
                    let days = mask ^ bit;
                    next = (days != 0).then_some(Repeat::Weekly(days));
                }
            }
        });
        if next != draft.repeat {
            if next.is_none() {
                self.day = Some(draft.due);
            }
            self.repeat = Some(next);
            return true;
        }
        false
    }
}

fn priority_name(p: u8) -> &'static str {
    match p {
        1 => "Срочный приоритет",
        2 => "Высокий приоритет",
        3 => "Средний приоритет",
        _ => "Приоритет",
    }
}

fn property(ui: &mut Ui, glyph: &str, name: &str, color: Color32, ink: Color32) -> Response {
    let mut label = text::LayoutJob::default();
    for (text, size, color, indent) in [(glyph, 17., color, 0.), (name, 14., ink, 6.)] {
        label.append(
            text,
            indent,
            TextFormat {
                font_id: FontId::proportional(size),
                color,
                valign: Align::Center,
                ..Default::default()
            },
        );
    }
    ui.add(Button::new(label).frame(false))
        .on_hover_cursor(CursorIcon::PointingHand)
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
        assert_eq!(saved, "- [x] Проверить #логи @due(2026-08-24T10:30) @repeat(mo,tu,we,th,fr) @p2  \r\nОписание\r\n- [x] Отправить @p3\r\n");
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
            "Срок",
            "Завтра",
            "12:00",
            "Готово",
            "Повтор",
            "Каждый день",
            "Приоритет",
            "Высокий приоритет",
            "Выполнить",
        ] {
            click(name);
        }
        // As in the library, completing a repeating task advances its date.
        let after_tomorrow = Local::now().date_naive().succ_opt().unwrap().succ_opt();
        assert_eq!(controls.day, Some(after_tomorrow));
        assert!(controls.done.is_none());
        assert_eq!(controls.clock, Some(NaiveTime::from_hms_opt(12, 0, 0)));
        assert_eq!(controls.repeat, Some(Some(Repeat::Weekly(127))));
        assert_eq!(controls.priority, Some(2));
    }
}
