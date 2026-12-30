//! The sidebar and the planner use the same completion metric.
use super::*;
use stash::store::planner::Place;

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

fn add_menu(ui: &mut Ui, c: Palette) {
    let (_, head) = ui.allocate_space(vec2(ui.available_width(), list::SECTION_HEIGHT));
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
    let ink = if hot { c.rail_title } else { c.rail_muted };
    list::line(
        ui.painter(),
        Rect::from_min_max(head.min + vec2(16., 0.), head.max - vec2(32., 0.)),
        "ПРОЕКТЫ",
        bold_font(12.5),
        ink,
    );
    controls::glyph(
        ui.painter(),
        head.right_center() - vec2(20., 0.),
        icon::PLUS,
        18.,
        ink,
    );
    let popup = add.id.with("menu");
    if add.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    popup_below_widget(ui, popup, &add, PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_width(204.);
        for (project, title, glyph) in [
            (true, "Новый проект", icon::CIRCLE_HALF),
            (false, "Новая область", icon::FOLDER_SIMPLE),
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
    });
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
    if has_projects {
        let fold = fold_key(place.id);
        let mut closed = ui.data(|d| d.get_temp(fold)).unwrap_or(false);
        hit.min.x += 19.;
        let arrow = ui
            .interact(
                Rect::from_min_max(area.min, hit.left_bottom()),
                fold,
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        if arrow.clicked() {
            closed = !closed;
            ui.data_mut(|d| d.insert_temp(fold, closed));
        }
        controls::glyph(
            ui.painter(),
            area.left_center() + vec2(9., 0.),
            if closed {
                icon::CARET_RIGHT
            } else {
                icon::CARET_DOWN
            },
            12.,
            c.rail_muted,
        );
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
    let hot = row.hovered() || row.has_focus();
    list::rail_highlight(ui, row.id, area, selected, hot, c);
    let x = if place.area.is_some() { 40. } else { 26. };
    let center = area.left_center() + vec2(x, 0.);
    let color = if selected || hot {
        c.rail_title
    } else {
        c.rail_text
    };
    if place.project {
        let progress = app.planner.progress(place.id);
        ring(ui.painter(), center, 6.8, progress, c.rail_accent);
        row.clone().on_hover_text(format!(
            "{} · Выполнено {} из {}",
            place.title, progress.0, progress.1
        ));
    } else {
        controls::glyph(ui.painter(), center, icon::FOLDER_SIMPLE, 17., color);
        row.clone().on_hover_text(&place.title);
    }
    list::line(
        ui.painter(),
        Rect::from_min_max(area.min + vec2(x + 16., 0.), area.max - vec2(8., 0.)),
        &place.title,
        if selected || !place.project {
            bold_font(13.)
        } else {
            FontId::proportional(13.)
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
    add_menu(ui, c);
    let mut clicked = None;
    let mut children = std::collections::HashMap::<i64, Vec<&Place>>::new();
    for place in &app.planner.places {
        if let Some(area) = place.area {
            children.entry(area).or_default().push(place);
        }
    }
    for place in app.planner.places.iter().filter(|p| p.area.is_none()) {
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
    let c = palette(ctx);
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
                    app.tasks.set_scope(tasks::Scope::Active);
                }
                ctx.request_repaint();
                return;
            }
            Err(e) => form.error = e.to_string(),
        }
    }
    ctx.data_mut(|d| d.insert_temp(dialog(), form));
}
