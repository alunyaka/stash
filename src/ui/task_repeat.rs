//! A weekly schedule can be set directly in the task form without opening a menu.
use super::*;
use chrono::{Datelike, NaiveDate};
use stash::recurrence::{Repeat, DAY_NAMES};

fn preset_name(rule: Option<Repeat>) -> &'static str {
    match rule {
        None => "Без повтора",
        Some(Repeat::Weekly(127)) => "Каждый день",
        Some(Repeat::Weekly(31)) => "По будням",
        Some(Repeat::Weekly(96)) => "По выходным",
        Some(Repeat::Weekly(_)) => "По дням недели",
        Some(Repeat::Monthly(_)) => "Ежемесячно",
        Some(Repeat::Yearly(..)) => "Ежегодно",
    }
}

pub(super) fn picker(ui: &mut Ui, selected: &mut Option<Repeat>, day: NaiveDate) -> bool {
    let c = palette(ui.ctx());
    let before = *selected;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        ui.label(
            RichText::new(icon::REPEAT)
                .size(18.)
                .color(if selected.is_some() {
                    c.accent
                } else {
                    c.muted
                }),
        )
        .on_hover_text("Повторять задачу");
        ComboBox::from_id_salt("repeat-preset")
            .width(165.)
            .height(260.)
            .selected_text(preset_name(*selected))
            .show_ui(ui, |ui| {
                for choice in [
                    None,
                    Some(Repeat::Weekly(127)),
                    Some(Repeat::Weekly(31)),
                    Some(Repeat::Weekly(96)),
                    Some(Repeat::Weekly(1 << day.weekday().num_days_from_monday())),
                    Some(Repeat::Monthly(day.day())),
                    Some(Repeat::Yearly(day.month(), day.day())),
                ] {
                    let name = preset_name(choice);
                    if ui
                        .selectable_label(preset_name(*selected) == name, name)
                        .clicked()
                    {
                        if preset_name(*selected) != name {
                            *selected = choice;
                        }
                        ui.close_menu();
                    }
                }
            });
        ui.add_space(4.);
        match *selected {
            Some(rule @ (Repeat::Monthly(_) | Repeat::Yearly(..))) => {
                ui.label(small(rule.label()))
                    .on_hover_text("Выберите другую дату в календаре, чтобы изменить день повтора");
            }
            _ => {
                let mask = match *selected {
                    Some(Repeat::Weekly(mask)) => mask,
                    _ => 0,
                };
                ui.spacing_mut().button_padding = vec2(4., 4.);
                for (i, name) in DAY_NAMES.iter().enumerate() {
                    let bit = 1 << i;
                    let active = mask & bit != 0;
                    let color = if active { c.on_fill } else { c.ink };
                    let mut button = Button::new(RichText::new(*name).size(13.5).color(color))
                        .corner_radius(10)
                        .min_size(vec2(38., 32.))
                        .stroke(Stroke::NONE);
                    if active {
                        button = button.fill(c.fill);
                    }
                    if ui
                        .add(button)
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        let days = mask ^ bit;
                        *selected = (days != 0).then_some(Repeat::Weekly(days));
                    }
                }
            }
        }
        if selected.is_some() && small_tool(ui, icon::X, "Убрать повтор", c.muted).clicked()
        {
            *selected = None;
        }
    });
    before != *selected
}
