//! Tag actions are scoped to the right-clicked row, independently of the search filter.
use super::*;
use crate::store::TagMove;

pub(super) enum Action {
    Pin,
    Rename,
    Icon,
    Delete,
}

impl Action {
    pub(super) fn open(self, app: &mut App, source: String) {
        match self {
            Self::Pin => app.toggle_tag_pin(&source),
            Self::Rename => {
                app.confirm = Some(Confirm::RenameTag {
                    name: leaf(&source).to_owned(),
                    source,
                    focus: true,
                });
            }
            Self::Icon => app.confirm = Some(Confirm::Icon(IconPicker::new(source))),
            Self::Delete => match app.catalog.tag_delete(&source) {
                Ok(plan) => app.confirm = Some(Confirm::DeleteTag(plan)),
                Err(err) => app.error(err),
            },
        }
    }
}

fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn context_menu(
    manager: &mut menu::MenuRootManager,
    part: &Response,
    colors: Palette,
    pinned: bool,
) -> Option<Action> {
    let owns_menu = manager.as_ref().is_some_and(|root| root.id == part.id);
    if !part.secondary_clicked() && !owns_menu {
        return None;
    }
    menu::MenuRoot::context_click_interaction(part, manager);
    // egui returns the inner response only when the menu closes.
    manager
        .show(part, |ui| menu_items(ui, colors, pinned))?
        .inner
}

fn menu_items(ui: &mut Ui, colors: Palette, pinned: bool) -> Option<Action> {
    ui.set_min_width(176.);
    ui.spacing_mut().button_padding = vec2(10., 6.);
    ui.spacing_mut().item_spacing.y = 2.;
    let mut selected = None;
    for (icon, label, color, action) in [
        if pinned {
            (
                icon::PUSH_PIN_SLASH,
                "Открепить тег",
                colors.ink,
                Action::Pin,
            )
        } else {
            (icon::PUSH_PIN, "Закрепить тег", colors.ink, Action::Pin)
        },
        (icon::PENCIL, "Переименовать", colors.ink, Action::Rename),
        (icon::SHAPES, "Выбрать значок…", colors.ink, Action::Icon),
        (icon::TRASH, "Удалить", colors.red, Action::Delete),
    ] {
        let text = RichText::new(format!("{icon}   {label}")).color(color);
        if ui
            .add(Button::new(text).min_size(vec2(176., 32.)))
            .clicked()
        {
            selected = Some(action);
            ui.close_menu();
        }
    }
    selected
}

fn path_label(ui: &mut Ui, path: &str, color: Color32) {
    let label = format!("#{path}");
    ui.add(Label::new(RichText::new(&label).color(color)).truncate())
        .on_hover_text(label);
}

pub(super) fn rename(app: &mut App, ctx: &Context, source: String, mut name: String, focus: bool) {
    let colors = palette(ctx);
    let mut apply = false;
    let mut cancel = false;
    let response = Modal::new(Id::new("rename-tag"))
        .frame(border(colors).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(410.);
            ui.label(bold("Переименовать тег", 20.));
            path_label(ui, &source, colors.muted);
            let id = Id::new("tag-name");
            if focus {
                let mut state = text_edit::TextEditState::default();
                state.cursor.set_char_range(Some(text::CCursorRange::two(
                    text::CCursor::new(0),
                    text::CCursor::new(name.chars().count()),
                )));
                state.store(ctx, id);
            }
            let active = focus || ctx.memory(|m| m.has_focus(id));
            let input = Frame::new()
                .stroke(Stroke::new(1_f32, if active { colors.accent } else { colors.line }))
                .corner_radius(8)
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.add(TextEdit::singleline(&mut name)
                        .id(id)
                        .frame(false)
                        .hint_text("Новое имя")
                        .desired_width(f32::INFINITY))
                })
                .inner;
            let plan = app.catalog.tag_rename(&source, &name);
            let merge = plan.as_ref().is_ok_and(TagMove::is_merge);
            let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            if focus || (enter && plan.is_err()) {
                input.request_focus();
            }
            ui.scope(|ui| {
                ui.set_min_height(46.);
                match &plan {
                    Ok(plan) => {
                        path_label(ui, plan.to(), colors.accent);
                        let hint = if merge {
                            "Такой тег уже есть. Можно объединить теги без повторов.".to_owned()
                        } else {
                            format!("Записей и файлов для обновления — {}. Теги в тексте тоже изменятся.", plan.count())
                        };
                        ui.label(small(hint).color(colors.muted));
                    }
                    Err(_) if name == leaf(&source) => {
                        ui.label(small(
                            "Введите новое имя. Stash обновит тег у записей и файлов, в том числе в тексте заметок.",
                        ).color(colors.muted));
                    }
                    Err(err) => {
                        ui.colored_label(colors.red, err.to_string());
                    }
                }
            });
            ui.add_space(5.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 35.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let label = if merge { "Объединить…" } else { "Переименовать" };
                    apply = ui
                        .add_enabled_ui(plan.is_ok(), |ui| primary(ui, label))
                        .inner
                        .clicked();
                    cancel = button(ui, "Отмена").clicked();
                },
            );
            apply |= plan.is_ok() && enter;
        });
    let action = Confirm::RenameTag {
        source,
        name,
        focus: false,
    };
    if cancel || response.should_close() {
        app.confirm = None;
    } else if apply {
        app.confirm_action(ctx, action);
    } else {
        app.confirm = Some(action);
    }
}

pub(super) fn delete(app: &mut App, ctx: &Context, plan: TagMove) {
    let colors = palette(ctx);
    let mut apply = false;
    let mut cancel = false;
    let response = Modal::new(Id::new("delete-tag"))
        .frame(border(colors).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(410.);
            ui.label(bold("Удалить тег?", 20.));
            path_label(ui, plan.from(), colors.accent);
            ui.label(format!(
                "Stash уберёт тег из текста и списка тегов. Записей и файлов для обновления — {}.",
                plan.count()
            ));
            if app.catalog.is_parent(plan.from()) {
                ui.label("Вложенные теги поднимутся на уровень выше.");
            }
            ui.label(small(
                "Заметки и вложения сохранятся. Если в заметке только этот тег, останется его имя без решётки.",
            ).color(colors.muted));
            ui.add_space(5.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 35.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    apply = destructive(ui, "Удалить тег").clicked();
                    cancel = button(ui, "Отмена").clicked();
                },
            );
        });
    if cancel || response.should_close() {
        app.confirm = None;
    } else if apply {
        app.confirm_action(ctx, Confirm::DeleteTag(plan));
    }
}
