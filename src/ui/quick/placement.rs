//! A task can belong to a project, an area, or a project section independently
//! of which note (if any) points to it.
use super::*;
use stash::store::planner::{Place, Section};
use std::collections::HashMap;

pub(in crate::ui) fn placement_title(planner: &Planner, location: Option<Location>) -> String {
    let Some(location) = location else {
        return "Проект или область".into();
    };
    let Some(place) = planner.place(location.place) else {
        return "Проект или область недоступны".into();
    };
    if let Some(section) = location.section {
        if let Some(row) = planner
            .sections
            .iter()
            .find(|row| row.project == place.id && row.id == section)
        {
            return format!("{} / {}", place.title, row.title);
        }
        return "Раздел недоступен".into();
    }
    place.title.clone()
}

pub(super) fn show(
    ui: &mut Ui,
    planner: &Planner,
    location: &mut Option<Location>,
    c: Palette,
) -> bool {
    let title = placement_title(planner, *location);
    let mark = if location
        .and_then(|loc| planner.place(loc.place))
        .is_some_and(|place| place.project)
    {
        icon::CIRCLE_HALF
    } else {
        icon::FOLDER_SIMPLE
    };
    let ink = if location.is_some() {
        c.accent
    } else {
        c.muted
    };
    let (area, button) =
        ui.allocate_exact_size(vec2(ui.available_width() * 0.36, 39.), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &title));
    let hot = button.hovered() || button.has_focus();
    let p = ui.painter();
    p.rect_filled(area, 8, if hot { c.selected } else { c.pale });
    glyph(p, area.left_center() + vec2(18., 0.), mark, 17., ink);
    glyph(
        p,
        area.right_center() - vec2(16., 0.),
        icon::CARET_DOWN,
        13.,
        c.muted,
    );
    list::line(
        p,
        area.shrink2(vec2(32., 0.)),
        &title,
        FontId::proportional(13.5),
        ink,
    );
    let button = button
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(title);
    let popup = button.id.with("places");
    if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    popup_above_or_below_widget(
        ui,
        popup,
        &button,
        AboveOrBelow::Above,
        PopupCloseBehavior::CloseOnClickOutside,
        |ui| placement_menu(ui, planner, location),
    )
    .unwrap_or(false)
}

pub(in crate::ui) fn placement_menu(
    ui: &mut Ui,
    planner: &Planner,
    location: &mut Option<Location>,
) -> bool {
    let mut projects: HashMap<i64, Vec<&Place>> = HashMap::new();
    let mut sections: HashMap<i64, Vec<&Section>> = HashMap::new();
    for place in &planner.places {
        if let Some(id) = place.area {
            projects.entry(id).or_default().push(place);
        }
    }
    for section in &planner.sections {
        sections.entry(section.project).or_default().push(section);
    }
    let c = palette(ui.ctx());
    let mut changed = false;
    ui.set_width(270.);
    ui.spacing_mut().item_spacing.y = 2.;
    ScrollArea::vertical().max_height(212.).show(ui, |ui| {
        let mut row = |title: &str, glyph: &str, depth: usize, value: Option<Location>| {
            let selected = *location == value;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
            if !ui.is_rect_visible(rect) {
                return;
            }
            r.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    selected,
                    title,
                )
            });
            let ink = if selected { c.accent } else { c.ink };
            let p = ui.painter();
            if selected || r.hovered() || r.has_focus() {
                p.rect_filled(rect, 6, if selected { c.selected } else { c.hover });
            }
            let mut line = rect.shrink2(vec2(30., 0.));
            line.min.x += depth as f32 * 16.;
            controls::glyph(p, line.left_center() - vec2(15., 0.), glyph, 16., ink);
            list::line(p, line, title, FontId::proportional(13.5), ink);
            if selected {
                controls::glyph(
                    p,
                    rect.right_center() - vec2(14., 0.),
                    icon::CHECK,
                    14.,
                    ink,
                );
            }
            if r.on_hover_text(title)
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                *location = value;
                changed = true;
            }
        };
        row("Без проекта и области", icon::X, 0, None);
        for root in planner.places.iter().filter(|p| p.area.is_none()) {
            for place in
                std::iter::once(root).chain(projects.get(&root.id).into_iter().flatten().copied())
            {
                let depth = usize::from(place.area.is_some());
                let glyph = if place.project {
                    icon::CIRCLE_HALF
                } else {
                    icon::FOLDER_SIMPLE
                };
                row(
                    &place.title,
                    glyph,
                    depth,
                    Some(Location {
                        place: place.id,
                        section: None,
                    }),
                );
                if let Some(children) = sections.get(&place.id) {
                    for section in children {
                        row(
                            &section.title,
                            icon::LIST,
                            depth + 1,
                            Some(Location {
                                place: place.id,
                                section: Some(section.id),
                            }),
                        );
                    }
                }
            }
        }
        if planner.places.is_empty() {
            ui.label(small("Создайте проект или область на боковой панели").color(c.muted));
        }
    });
    if changed {
        ui.memory_mut(|m| m.close_popup());
        ui.ctx().request_repaint();
    }
    changed
}
