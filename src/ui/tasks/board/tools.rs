//! Fixed actions for the current selection. Date and project use the same
//! popovers as the open card, so their save and validation paths stay in sync.
use super::*;

pub(super) fn show(app: &mut App, ctx: &Context, c: Palette) {
    let selected = app
        .tasks
        .target
        .and_then(|(id, marker)| {
            app.tasks
                .entry_tasks(id)
                .iter()
                .find(|t| t.marker == marker)
        })
        .cloned();
    let can_move = selected.as_ref().is_some_and(|t| {
        app.links
            .task_block(t.entry_id)
            .is_some_and(|b| b.marker == t.marker)
    });
    TopBottomPanel::bottom("planner-tools")
        .exact_height(42.)
        .show_separator_line(false)
        .frame(Frame::new().fill(c.panel))
        .show(ctx, |ui| {
            let rect = ui.max_rect();
            ui.painter()
                .hline(rect.x_range(), rect.top(), Stroke::new(1_f32, c.line));
            let step = (rect.width() / 5.).min(92.);
            let action = |n: f32, id: &str, glyph: &str, hint: &str, enabled: bool| {
                let center = rect.center() + vec2(step * (n - 2.), 0.);
                let area = Rect::from_center_size(center, vec2(step.min(44.), 32.));
                let r = ui.interact(
                    area,
                    Id::new(id),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, hint));
                let hover = enabled && (r.hovered() || r.has_focus());
                if hover {
                    ui.painter().rect_filled(area, 6, c.hover);
                }
                let ink = if enabled {
                    if hover {
                        c.accent
                    } else {
                        mix(c.ink, c.panel, 23)
                    }
                } else {
                    mix(c.panel, c.ink, 37)
                };
                controls::glyph(ui.painter(), center, glyph, 18., ink);
                if enabled {
                    r.on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(hint)
                } else {
                    r.on_hover_text(if n == 3. && selected.is_some() {
                        "В проект можно перенести отдельную задачу"
                    } else {
                        "Сначала выберите задачу"
                    })
                }
            };
            let add = action(
                0.,
                "planner-add",
                icon::PLUS,
                "Новая задача  ·  Ctrl+N",
                true,
            );
            let tag = action(
                1.,
                "planner-tags",
                icon::TAG,
                "Изменить теги",
                selected.is_some(),
            );
            let date = action(
                2.,
                "planner-when",
                icon::CALENDAR_DOTS,
                "Когда",
                selected.is_some(),
            );
            let place = action(
                3.,
                "planner-move",
                icon::ARROW_RIGHT,
                "Переместить в проект или область",
                can_move,
            );
            let search = action(
                4.,
                "planner-search",
                icon::MAGNIFYING_GLASS,
                "Поиск в списке  ·  Ctrl+F",
                true,
            );
            if add.clicked() {
                app.new_planner_task();
            }
            if let Some(task) = selected {
                if tag.clicked() {
                    card::edit_tags(app, &task);
                }
                properties::toolbar(app, ui, &task, &date);
                if can_move {
                    project::move_popup(app, ui, &task, &place);
                }
            }
            if search.clicked() {
                app.tasks.focus_search(ctx);
            }
        });
}
