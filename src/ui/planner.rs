//! The sidebar and the planner use the same completion metric.
use super::*;
use stash::store::planner::Place;

/// Draw at the same optical size in the sidebar and the larger list heading.
/// Coordinates use a 16-point square so the shapes stay crisp on HiDPI screens.
pub(super) fn scope_icon(p: &Painter, center: Pos2, size: f32, scope: tasks::Scope, c: Palette) {
    use tasks::Scope;
    let scale = size / 16.;
    let at = |x: f32, y: f32| center + vec2(x - 8., y - 8.) * scale;
    let fill = |l, t, r, b, radius: f32, color| {
        p.rect_filled(
            Rect::from_min_max(at(l, t), at(r, b)),
            radius * scale,
            color,
        );
    };
    let white = Color32::WHITE;
    match scope {
        Scope::Inbox => {
            let blue = Color32::from_rgb(0, 175, 234);
            fill(0.5, 0.5, 15.5, 15.5, 2., blue);
            fill(2.8, 3.1, 13.2, 9.5, 0.7, white);
            fill(5., 8., 11., 12.3, 1., white);
        }
        Scope::Today => {
            let gold = Color32::from_rgb(251, 208, 2);
            // One fill for all five points. Antialias only the outer edge,
            // otherwise the larger heading icon shows seams between rays.
            let mut mesh = Mesh::default();
            mesh.colored_vertex(center, gold);
            let mut outline = Vec::with_capacity(10);
            for i in 0..10 {
                let angle = std::f32::consts::PI * (i as f32 / 5. - 0.5);
                let radius = if i % 2 == 0 { 8.1 } else { 4.25 };
                let point = at(8., 8.6) + Vec2::angled(angle) * radius * scale;
                outline.push(point);
                mesh.colored_vertex(point, gold);
                mesh.add_triangle(0, i + 1, (i + 1) % 10 + 1);
            }
            p.add(mesh);
            p.add(Shape::closed_line(outline, Stroke::new(scale, gold)));
        }
        Scope::Upcoming => {
            let red = Color32::from_rgb(232, 56, 86);
            fill(0., 1., 16., 15., 2.5, red);
            fill(1.6, 5.4, 14.4, 13.5, 1., white);
            for x in [5., 11.] {
                fill(x - 0.8, 0., x + 0.8, 3., 1., red);
            }
            for x in [5., 8., 11.] {
                for y in [8., 11.] {
                    p.circle_filled(at(x, y), 0.84 * scale, Color32::from_gray(133));
                }
            }
        }
        Scope::Backlog => {
            let teal = Color32::from_rgb(40, 157, 150);
            for y in [8., 4., 0.] {
                p.add(Shape::convex_polygon(
                    vec![at(0., y + 4.), at(8., y), at(16., y + 4.), at(8., y + 8.)],
                    teal,
                    Stroke::new(0.95 * scale, white),
                ));
            }
        }
        Scope::Someday => {
            fill(1.5, 4., 14.5, 14.5, 1.2, Color32::from_rgb(201, 176, 101));
            fill(0., 1., 16., 4., 0.8, Color32::from_rgb(178, 149, 77));
            fill(1.5, 4., 14.5, 4.7, 0., white);
            fill(5., 7., 11., 8.6, 0.8, white);
        }
        Scope::Done => {
            let green = Color32::from_rgb(65, 177, 81);
            fill(1.5, 0., 14.5, 16., 2., green);
            fill(3.3, 1.4, 12.9, 2.5, 0.5, white);
            p.add(Shape::line(
                vec![at(4.6, 9.), at(7., 11.3), at(11.5, 6.2)],
                Stroke::new(1.4 * scale, white),
            ));
        }
        Scope::Active | Scope::Place(_) => {
            controls::glyph(p, center, icon::CHECK_CIRCLE, size, c.accent)
        }
    }
}

pub(super) fn ring(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    progress: (usize, usize),
    color: Color32,
) {
    let (done, total) = progress;
    let line = (radius * 0.18).clamp(1.2, 2.8);
    painter.circle_stroke(center, radius, Stroke::new(line, color));
    if done == 0 || total == 0 {
        return;
    }
    let inner = radius - line - 1.;
    if done >= total {
        painter.circle_filled(center, inner, color);
        return;
    }
    let arc = std::f32::consts::TAU * done as f32 / total as f32;
    let steps = (arc * radius / 2.).ceil().max(1.) as usize;
    // Triangle fan supports progress over 50% without a concave polygon.
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for i in 0..=steps {
        let angle = arc * i as f32 / steps as f32 - std::f32::consts::FRAC_PI_2;
        mesh.colored_vertex(center + Vec2::angled(angle) * inner, color);
        if i > 0 {
            mesh.add_triangle(0, i as u32, i as u32 + 1);
        }
    }
    painter.add(mesh);
}

#[derive(Clone, Default)]
struct Dialog {
    id: Option<i64>,
    title: String,
    project: bool,
    area: Option<i64>,
    delete: bool,
    focus: bool,
    error: String,
}

fn dialog() -> Id {
    Id::new("place-dialog")
}

pub(crate) fn dialog_open(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<Dialog>(dialog()).is_some())
}

fn open(ui: &Ui, form: Dialog) {
    ui.data_mut(|d| {
        d.insert_temp(
            dialog(),
            Dialog {
                focus: true,
                ..form
            },
        )
    });
}

pub(super) fn add_menu(ui: &mut Ui, head: Rect, narrow: bool, c: Palette) {
    let add = ui
        .interact(head, Id::new("add-place"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    add.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            ui.is_enabled(),
            "Добавить проект или область",
        )
    });
    let hot = add.hovered() || add.has_focus();
    list::rail_highlight(ui, add.id, head, false, hot, c);
    let ink = if hot { c.rail_title } else { c.rail_text };
    if !narrow {
        list::line(
            ui.painter(),
            Rect::from_min_max(head.min + vec2(28., 0.), head.max),
            "Новый список",
            FontId::proportional(13.),
            ink,
        );
    }
    controls::glyph(
        ui.painter(),
        if narrow {
            head.center()
        } else {
            head.left_center() + vec2(14., 0.)
        },
        icon::PLUS,
        15.,
        ink,
    );
    let add = if narrow {
        add.on_hover_text("Новый список")
    } else {
        add
    };
    let popup = add.id.with("menu");
    if add.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    popup_above_or_below_widget(
        ui,
        popup,
        &add,
        AboveOrBelow::Above,
        PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.set_width(204.);
            for (project, title, glyph) in [
                (true, "Новый проект", icon::CIRCLE_HALF),
                (false, "Новая область", icon::CUBE),
            ] {
                if list::menu_button(ui, glyph, title, c.ink) {
                    open(
                        ui,
                        Dialog {
                            project,
                            ..Default::default()
                        },
                    );
                }
            }
        },
    );
}

fn fold_key(id: i64) -> Id {
    Id::new(("area-closed", id))
}

fn item(app: &App, ui: &mut Ui, place: &Place, c: Palette, has_projects: bool) -> bool {
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), ui.spacing().interact_size.y));
    if !ui.is_rect_visible(area) {
        return false;
    }
    let selected = app.page == Page::Tasks && app.tasks.place() == Some(place.id);
    let mut hit = area;
    let mut disclosure = None;
    if has_projects {
        let fold = fold_key(place.id);
        let mut closed = ui.data(|d| d.get_temp(fold)).unwrap_or(false);
        hit.max.x -= 24.;
        let arrow = ui
            .interact(
                Rect::from_min_max(hit.right_top(), area.max),
                fold,
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        if arrow.clicked() {
            closed = !closed;
            ui.data_mut(|d| d.insert_temp(fold, closed));
        }
        let label = if closed {
            "Развернуть область"
        } else {
            "Свернуть область"
        };
        arrow.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
        disclosure = Some((arrow.on_hover_text(label), closed));
    }
    let row = ui
        .interact(hit, Id::new(("place", place.id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    row.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            &place.title,
        )
    });
    let hot = row.hovered()
        || row.has_focus()
        || disclosure
            .as_ref()
            .is_some_and(|(arrow, _)| arrow.hovered() || arrow.has_focus());
    list::rail_highlight(ui, row.id, area, selected, hot, c);
    if let Some((arrow, closed)) = disclosure {
        if closed || hot {
            controls::glyph(
                ui.painter(),
                arrow.rect.center(),
                if closed {
                    icon::CARET_RIGHT
                } else {
                    icon::CARET_DOWN
                },
                12.,
                c.rail_muted,
            );
        }
    }
    let center = area.left_center() + vec2(14., 0.);
    let color = if selected || hot {
        c.rail_title
    } else {
        c.rail_text
    };
    if place.project {
        let progress = app.planner.progress(place.id);
        ring(
            ui.painter(),
            center,
            6.4,
            progress,
            if selected {
                c.rail_accent
            } else {
                c.rail_muted
            },
        );
        row.clone().on_hover_text(format!(
            "{} · Выполнено {} из {}",
            place.title, progress.0, progress.1
        ));
    } else {
        controls::glyph(ui.painter(), center, icon::CUBE, 17., c.rail_muted);
        row.clone().on_hover_text(&place.title);
    }
    list::line(
        ui.painter(),
        Rect::from_min_max(hit.min + vec2(28., 0.), hit.max - vec2(5., 0.)),
        &place.title,
        if place.project {
            FontId::proportional(14.)
        } else {
            bold_font(14.)
        },
        color,
    );
    row.context_menu(|ui| {
        ui.set_width(204.);
        if !place.project && list::menu_button(ui, icon::PLUS, "Новый проект", c.ink) {
            open(
                ui,
                Dialog {
                    project: true,
                    area: Some(place.id),
                    ..Default::default()
                },
            );
        }
        for (delete, glyph, text, color) in [
            (false, icon::PENCIL_SIMPLE, "Изменить", c.ink),
            (true, icon::TRASH, "Удалить", c.red),
        ] {
            if list::menu_button(ui, glyph, text, color) {
                open(
                    ui,
                    Dialog {
                        id: Some(place.id),
                        title: place.title.clone(),
                        project: place.project,
                        area: place.area,
                        delete,
                        ..Default::default()
                    },
                );
            }
        }
    });
    row.clicked()
}

pub(super) fn sidebar(app: &mut App, ui: &mut Ui, c: Palette) {
    let mut clicked = None;
    let mut children = std::collections::HashMap::<i64, Vec<&Place>>::new();
    for place in &app.planner.places {
        if let Some(area) = place.area {
            children.entry(area).or_default().push(place);
        }
    }
    for (index, place) in app
        .planner
        .places
        .iter()
        .filter(|p| p.area.is_none())
        .enumerate()
    {
        if index > 0 && !place.project {
            ui.add_space(11.);
        }
        let nested = children.get(&place.id);
        if item(app, ui, place, c, nested.is_some()) {
            clicked = Some(place.id);
        }
        if let Some(projects) = nested {
            if ui.data(|d| d.get_temp(fold_key(place.id))).unwrap_or(false) {
                continue;
            }
            for project in projects {
                if item(app, ui, project, c, false) {
                    clicked = Some(project.id);
                }
            }
        }
    }
    if let Some(id) = clicked {
        app.go_place(id);
    }
}

pub(super) fn modal(app: &mut App, ctx: &Context) {
    let Some(mut form) = ctx.data_mut(|d| d.remove_temp::<Dialog>(dialog())) else {
        return;
    };
    let c = tasks::palette(ctx);
    let mut cancel = false;
    let mut apply = false;
    let title = match (form.project, form.delete, form.id.is_some()) {
        (true, true, _) => "Удалить проект?",
        (false, true, _) => "Удалить область?",
        (true, _, true) => "Изменить проект",
        (false, _, true) => "Изменить область",
        (true, ..) => "Новый проект",
        (false, ..) => "Новая область",
    };
    let modal = Modal::new(dialog())
        .frame(border(c).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(360.);
            ui.label(bold(title, 19.));
            ui.add_space(8.);
            if form.delete {
                ui.label(format!("«{}»", form.title));
                ui.label(if form.project {
                    "Все задачи сохранятся без проекта."
                } else {
                    "Проекты и задачи сохранятся без области."
                });
            } else {
                let field = ui.add(
                    TextEdit::singleline(&mut form.title)
                        .id(Id::new("place-title"))
                        .hint_text("Название")
                        .desired_width(f32::INFINITY),
                );
                if form.focus {
                    field.request_focus();
                    form.focus = false;
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    apply = true;
                }
                if form.project {
                    ui.add_space(4.);
                    let selected = form
                        .area
                        .and_then(|id| app.planner.place(id))
                        .map_or("Без области", |p| p.title.as_str());
                    ComboBox::from_id_salt("project-area")
                        .selected_text(selected)
                        .width(ui.available_width())
                        .truncate()
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut form.area, None, "Без области");
                            for place in app.planner.places.iter().filter(|p| !p.project) {
                                ui.selectable_value(&mut form.area, Some(place.id), &place.title);
                            }
                        });
                }
            }
            if !form.error.is_empty() {
                ui.colored_label(c.red, &form.error);
            }
            ui.add_space(10.);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if form.delete {
                    apply = destructive(ui, "Удалить").clicked();
                } else {
                    apply |= ui
                        .add_enabled_ui(!form.title.trim().is_empty(), |ui| {
                            primary(
                                ui,
                                if form.id.is_some() {
                                    "Сохранить"
                                } else {
                                    "Создать"
                                },
                            )
                        })
                        .inner
                        .clicked();
                }
                cancel = button(ui, "Отмена").clicked();
            });
        });
    if cancel || modal.should_close() {
        return;
    }
    if apply && (form.delete || !form.title.trim().is_empty()) {
        let name = form.title.trim();
        let result = {
            let mut db = app.db.lock().unwrap();
            match form.id {
                Some(id) if form.delete => db.delete_place(id).map(|_| None),
                Some(id) => db.rename_place(id, name, form.area).map(|_| Some(id)),
                None => db.add_place(name, form.project, form.area).map(Some),
            }
        };
        match result {
            Ok(id) => {
                let removed =
                    app.page == Page::Tasks && app.tasks.place() == form.id && form.delete;
                app.changed();
                if let Some(id) = id {
                    if let Some(area) = form.area {
                        ctx.data_mut(|d| d.remove::<bool>(fold_key(area)));
                    }
                    if form.id.is_none() {
                        app.go_place(id);
                    }
                } else if removed {
                    app.open_tasks();
                    app.tasks.today();
                }
                ctx.request_repaint();
                return;
            }
            Err(e) => form.error = e.to_string(),
        }
    }
    ctx.data_mut(|d| d.insert_temp(dialog(), form));
}
