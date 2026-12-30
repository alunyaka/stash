//! A standalone task owns the opening checkbox. Its description remains
//! ordinary Markdown, with all other checkboxes bound to their stored offsets.
use super::*;
use crate::store::tasks::Task;

pub(crate) enum Action {
    Toggle,
    Edit,
}

pub(super) fn description(body: &str, task: &Task) -> usize {
    body.get(task.marker..)
        .and_then(|s| s.find('\n'))
        .map_or(body.len(), |n| task.marker + n + 1)
}

fn completion(ui: &mut Ui, task: &Task, c: Palette) -> bool {
    let (area, response) = ui.allocate_exact_size(vec2(32., 42.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            ui.is_enabled(),
            task.done,
            &task.title,
        )
    });
    let center = area.center();
    let color = if task.done || response.hovered() || response.has_focus() {
        c.accent
    } else {
        tasks::priority_color(task.priority, &c)
    };
    let fill = if task.done {
        color
    } else {
        theme::mix(c.panel, color, 7)
    };
    ui.painter()
        .circle(center, 13., fill, Stroke::new(2_f32, color));
    if task.done {
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(19.),
            c.on_fill,
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if task.done {
            "Вернуть в работу"
        } else if task.repeat.is_some() {
            "Выполнить и перенести на следующую дату"
        } else {
            "Выполнить задачу"
        })
        .clicked()
}

fn property(ui: &mut Ui, icon: &str, text: &str, color: Color32, ink: Color32) -> bool {
    let mut label = text::LayoutJob::default();
    for (text, size, color, space) in [(icon, 19., color, 0.), (text, 15., ink, 6.)] {
        label.append(
            text,
            space,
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
        .on_hover_text("Изменить свойства задачи")
        .clicked()
}

pub(crate) fn heading(ui: &mut Ui, task: &Task, enabled: bool) -> Option<Action> {
    let c = palette(ui.ctx());
    let mut action = None;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            if completion(ui, task, c) {
                action = Some(Action::Toggle);
            }
            if links::task_heading(ui, task, c) {
                action = Some(Action::Edit);
            }
        });
        ui.add_space(20.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = vec2(2., 4.);
            ui.spacing_mut().item_spacing.x = 16.;
            let today = chrono::Local::now().date_naive();
            let due = tasks::visible_due(task, today);
            let mut date = task_date::label(due, today);
            if let Some(time) = task.time {
                date.push_str(&format!(", {}", time.format("%H:%M")));
            }
            let ink = theme::mix(c.ink, c.muted, 55);
            let color = if !task.done && due.is_some_and(|d| d <= today) {
                c.accent
            } else {
                ink
            };
            let mut edit = property(ui, icon::CALENDAR_BLANK, &date, color, color);
            let rule = task
                .repeat
                .map_or_else(|| "Без повтора".into(), |r| r.label());
            ui.separator();
            edit |= property(ui, icon::REPEAT, &rule, c.muted, ink);
            let priority = match task.priority {
                1 => "Срочный приоритет",
                2 => "Высокий приоритет",
                3 => "Средний приоритет",
                _ => "Обычный приоритет",
            };
            ui.separator();
            edit |= property(
                ui,
                icon::FLAG,
                priority,
                tasks::priority_color(task.priority, &c),
                ink,
            );
            if edit {
                action = Some(Action::Edit);
            }
        });
        ui.add_space(30.);
    });
    action
}

/// All external operations (paste, fragments, transforms, autosave) address
/// the full source. Only the description's TextEdit uses local coordinates.
fn cursor(ctx: &Context, shift: impl Fn(usize) -> usize, reset: bool) {
    let id = Id::new("edit-body");
    let Some(mut state) = TextEdit::load_state(ctx, id) else {
        return;
    };
    if reset {
        state.clear_undoer();
    }
    if let Some(mut range) = state.cursor.char_range() {
        range.primary.index = shift(range.primary.index);
        range.secondary.index = shift(range.secondary.index);
        state.cursor.set_char_range(Some(range));
    }
    state.store(ctx, id);
}

pub(crate) fn reset_after_conversion(ctx: &Context, prefix_chars: usize) {
    cursor(ctx, |n| n.saturating_sub(prefix_chars), true);
}

pub(super) fn edit(
    ui: &mut Ui,
    draft: &mut crate::store::Draft,
    start: usize,
    draw: impl FnOnce(&mut Ui, &mut crate::store::Draft) -> Response,
) -> Response {
    if start == 0 {
        return draw(ui, draft);
    }
    // The first line stays byte-identical, including its CRLF terminator.
    // A one-line task acquires a separator only when text is actually added.
    let mut title = draft.body.drain(..start).collect::<String>();
    let removed = title.chars().count();
    cursor(ui.ctx(), |n| n.saturating_sub(removed), false);
    let response = draw(ui, draft);
    if !title.ends_with('\n') && !draft.body.is_empty() {
        title.push('\n');
    }
    let restored = title.chars().count();
    draft.body.insert_str(0, &title);
    cursor(ui.ctx(), |n| n.saturating_add(restored), false);
    response
}
