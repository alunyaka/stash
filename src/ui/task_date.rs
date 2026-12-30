//! A deadline is a local calendar day, independent of the time of day.
use super::*;
use chrono::{Datelike, Months, NaiveDate, TimeDelta};

const MONTHS: [(&str, &str); 12] = [
    ("Январь", "января"),
    ("Февраль", "февраля"),
    ("Март", "марта"),
    ("Апрель", "апреля"),
    ("Май", "мая"),
    ("Июнь", "июня"),
    ("Июль", "июля"),
    ("Август", "августа"),
    ("Сентябрь", "сентября"),
    ("Октябрь", "октября"),
    ("Ноябрь", "ноября"),
    ("Декабрь", "декабря"),
];

pub(super) fn calendar_day(date: NaiveDate) -> String {
    format!("{} {}", date.day(), MONTHS[date.month0() as usize].1)
}

pub(super) fn label(due: Option<NaiveDate>, today: NaiveDate) -> String {
    let Some(date) = due else {
        return "Без срока".into();
    };
    match (date - today).num_days() {
        -1 => "Вчера".into(),
        0 => "Сегодня".into(),
        1 => "Завтра".into(),
        _ if date.year() == today.year() => calendar_day(date),
        _ => format!("{} {}", calendar_day(date), date.year()),
    }
}

fn day_button(
    ui: &Ui,
    rect: Rect,
    date: NaiveDate,
    selected: bool,
    today: bool,
    outside: bool,
) -> bool {
    let c = palette(ui.ctx());
    let response = ui
        .interact(rect, ui.id().with(("due-date", date)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, date)
    });
    let hot = response.hovered() || response.has_focus();
    let p = ui.painter();
    let center = rect.center();
    let ink = if selected {
        let fill = if hot {
            theme::mix(c.fill, c.ink, 15)
        } else {
            c.fill
        };
        p.circle_filled(center, 14., fill);
        c.on_fill
    } else {
        if hot {
            let weight = if response.is_pointer_button_down_on() {
                26
            } else {
                14
            };
            p.circle_filled(center, 14., theme::mix(c.panel, c.accent, weight));
        }
        if today {
            p.circle_stroke(center, 13.5, Stroke::new(1.2_f32, c.accent));
        }
        if today || hot {
            c.accent
        } else if outside {
            theme::mix(c.muted, c.panel, 25)
        } else {
            c.ink
        }
    };
    let font = if selected || today {
        bold_font(14.)
    } else {
        FontId::proportional(14.)
    };
    p.text(center, Align2::CENTER_CENTER, date.day(), font, ink);
    response.clicked()
}

/// Returns true only for an explicit day or shortcut, including clearing a date.
pub(super) fn picker(
    ui: &mut Ui,
    due: &mut Option<NaiveDate>,
    month: &mut NaiveDate,
    today: NaiveDate,
) -> bool {
    let c = palette(ui.ctx());
    let width = ui.available_width().min(290.);
    let (area, _) = ui.allocate_exact_size(vec2(width, 288.), Sense::hover());
    let first = month.with_day(1).unwrap();
    let title = format!("{} {}", MONTHS[first.month0() as usize].0, first.year());
    ui.painter().text(
        area.min + vec2(6., 15.),
        Align2::LEFT_CENTER,
        title,
        bold_font(16.),
        c.ink,
    );
    let mut arrows = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                area.right_top() - vec2(58., 0.),
                vec2(58., 30.),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    arrows.spacing_mut().item_spacing.x = 8.;
    for (glyph, hint, next) in [
        (
            icon::CARET_LEFT,
            "Предыдущий месяц",
            first.checked_sub_months(Months::new(1)),
        ),
        (
            icon::CARET_RIGHT,
            "Следующий месяц",
            first.checked_add_months(Months::new(1)),
        ),
    ] {
        if small_tool(&mut arrows, glyph, hint, c.muted).clicked() {
            if let Some(next) = next {
                *month = next;
                ui.ctx().request_repaint();
            }
        }
    }

    // Six fixed rows keep the shortcuts still when switching months.
    let cell = vec2(width / 7., 31.);
    for (col, name) in ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"]
        .iter()
        .enumerate()
    {
        let center = area.min + vec2((col as f32 + 0.5) * cell.x, 44.);
        ui.painter()
            .text(center, Align2::CENTER_CENTER, name, bold_font(12.), c.muted);
    }
    let offset = i64::from(first.weekday().num_days_from_monday());
    let mut choice = None;
    for index in 0..42 {
        let Some(date) = first.checked_add_signed(TimeDelta::days(index - offset)) else {
            continue;
        };
        let origin = area.min
            + vec2(
                (index % 7) as f32 * cell.x,
                57. + (index / 7) as f32 * cell.y,
            );
        let rect = Rect::from_min_size(origin, cell);
        if day_button(
            ui,
            rect,
            date,
            *due == Some(date),
            date == today,
            date.month() != first.month(),
        ) {
            choice = Some(Some(date));
        }
    }
    ui.painter().hline(
        area.x_range(),
        area.bottom() - 39.,
        Stroke::new(1_f32, c.line),
    );
    for (index, (title, date)) in [
        ("Сегодня", Some(today)),
        ("Завтра", today.succ_opt()),
        ("Без срока", None),
    ]
    .into_iter()
    .enumerate()
    {
        let center = area.left_bottom() + vec2((index as f32 + 0.5) * width / 3., -15.);
        let mut item = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_center_size(center, vec2(width / 3., 30.)))
                .layout(Layout::centered_and_justified(Direction::LeftToRight)),
        );
        if compact_button(&mut item, title).clicked() {
            choice = Some(date);
        }
    }
    if let Some(date) = choice {
        *due = date;
    }
    choice.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn russian_deadlines_use_calendar_days_across_year_boundaries() {
        let today = date(2026, 12, 31);
        assert_eq!(label(None, today), "Без срока");
        assert_eq!(label(today.pred_opt(), today), "Вчера");
        assert_eq!(label(Some(today), today), "Сегодня");
        assert_eq!(label(today.succ_opt(), today), "Завтра");
        assert_eq!(label(Some(date(2026, 5, 12)), today), "12 мая");
        assert_eq!(label(Some(date(2027, 1, 2)), today), "2 января 2027");
    }

    #[test]
    fn browsing_preserves_the_deadline_until_a_day_or_shortcut_is_chosen() {
        let ctx = Context::default();
        setup(&ctx);
        theme::STASH.apply(&ctx);
        let today = date(2024, 1, 31);
        let mut month = today;
        let mut due = Some(today);
        let mut frame = |events| {
            let mut selected = false;
            let output = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let calendar = ui.scope(|ui| picker(ui, &mut due, &mut month, today));
                        selected = calendar.inner;
                        assert_eq!(calendar.response.rect.size(), vec2(290., 288.));
                    });
                },
            );
            (output, selected, month, due)
        };
        let mut click = |name: &str| {
            let (output, ..) = frame(vec![]);
            let pos = output
                .shapes
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == name => Some(t.pos + t.galley.size() / 2.),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing control {name}"));
            let button = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), button(true)]);
            let (_, selected, month, due) = frame(vec![button(false)]);
            (selected, month, due)
        };
        let february = date(2024, 2, 1);
        assert_eq!(click(icon::CARET_RIGHT), (false, february, Some(today)));
        assert_eq!(click("29"), (true, february, Some(date(2024, 2, 29))));
        assert_eq!(click("Без срока"), (true, february, None));
        assert_eq!(click("Сегодня"), (true, february, Some(today)));
        assert_eq!(click("Завтра"), (true, february, Some(february)));
        assert_eq!(
            click(icon::CARET_LEFT),
            (false, date(2024, 1, 1), Some(february))
        );
    }
}
