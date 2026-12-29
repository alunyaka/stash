use super::*;
use crate::app::triage::Action::*;

pub(super) fn bar(app: &mut App, ctx: &Context) {
    if !app.reviewing() {
        return;
    }
    let colors = palette(ctx);
    TopBottomPanel::top("review-actions")
        .frame(
            Frame::new()
                .fill(colors.panel)
                .inner_margin(Margin::symmetric(12, 7)),
        )
        .show(ctx, |ui| {
            let count = app
                .selection
                .as_ref()
                .map_or_else(|| usize::from(!app.rows.is_empty()), |ids| ids.len());
            ui.horizontal_wrapped(|ui| {
                if app.rows.is_empty() {
                    ui.label(bold("Разобрано", 15.));
                } else {
                    for (action, label, enabled) in [
                        (Tag, "Теги · T", count > 0),
                        (
                            Repeat,
                            "Повторить · R",
                            count > 0 && !app.review.last.is_empty(),
                        ),
                        (Task, "Задача · D", count == 1),
                        (Snippet, "Сниппет · S", count > 0),
                        (Merge, "Объединить · M", count > 1),
                        (Archive, "Архив · A", count > 0),
                        (Trash, "Корзина · Del", count > 0),
                    ] {
                        let mut button = ui
                            .add_enabled_ui(enabled, |ui| compact_button(ui, label))
                            .inner;
                        if action == Repeat {
                            button = button
                                .on_hover_text(format!("#{}", app.review.last.join(" #")))
                                .on_disabled_hover_text("Сначала назначьте теги");
                        }
                        if button.clicked() {
                            app.review_action(ctx, action);
                        }
                    }
                }
                if app.can_undo() && compact_button(ui, "Отменить · Ctrl+Z").clicked() {
                    app.undo_action();
                }
                if small_tool(ui, icon::X, "Завершить разбор · Esc", colors.muted).clicked()
                {
                    app.toggle_review(ctx);
                }
            });
        });
}

pub(super) fn dialog(app: &mut App, ctx: &Context) {
    let Some(mut d) = app.review.dialog.take() else {
        return;
    };
    let colors = palette(ctx);
    let mut cancel = false;
    let mut apply = false;
    let (heading, submit) = match d.action {
        Tag => ("Назначить теги", "Назначить"),
        Task => ("Превратить в задачу", "Создать задачу"),
        Snippet => ("Перенести в сниппеты", "Перенести"),
        Merge => ("Объединить записи", "Объединить"),
        _ => return,
    };
    let hint = match d.action {
        Task => "Первая строка станет задачей. Остальной текст и вложения сохранятся. Можно указать срок словами.".into(),
        Merge => format!(
            "Выбрано {}. Текст и вложения будут скопированы в порядке списка. Исходники переместятся в архив.",
            d.ids.len()
        ),
        Tag => format!("Выбрано {}", d.ids.len()),
        _ => String::new(),
    };
    let modal = Modal::new(Id::new("review-dialog"))
        .frame(border(colors).corner_radius(14).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(410.);
            ui.label(bold(heading, 20.));
            if !hint.is_empty() {
                ui.label(small(hint).color(colors.muted));
            }
            ui.add_space(6.);
            if matches!(d.action, Task | Merge) {
                let id = Id::new("review-title");
                if d.focus {
                    let mut state = text_edit::TextEditState::default();
                    state.cursor.set_char_range(Some(text::CCursorRange::two(
                        text::CCursor::new(0),
                        text::CCursor::new(d.title.chars().count()),
                    )));
                    state.store(ctx, id);
                }
                let field = ui.add(
                    TextEdit::singleline(&mut d.title)
                        .id(id)
                        .hint_text("Название")
                        .desired_width(f32::INFINITY),
                );
                if d.focus {
                    field.request_focus();
                }
            }
            if d.action == Snippet {
                ui.horizontal_wrapped(|ui| {
                    for &(key, label) in crate::store::SYNTAXES {
                        ui.selectable_value(&mut d.syntax, key, label);
                    }
                });
            } else {
                let id = Id::new("review-tags");
                if d.focus {
                    text_edit::TextEditState::default().store(ctx, id);
                }
                let field = Frame::new()
                    .stroke(Stroke::new(1_f32, colors.line))
                    .corner_radius(8)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        suggest::tags(
                            ui,
                            id,
                            &mut d.tags,
                            ui.available_width(),
                            &app.catalog.tags,
                            d.action == Task,
                        )
                    })
                    .inner;
                if d.focus && d.action == Tag {
                    field.request_focus();
                }
            }
            d.focus = false;
            let valid = match d.action {
                Tag => !crate::app::parse_tags(&d.tags).is_empty(),
                Task | Merge => !d.title.trim().is_empty(),
                _ => true,
            };
            ui.add_space(8.);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                apply = ui
                    .add_enabled_ui(valid, |ui| primary(ui, submit))
                    .inner
                    .clicked();
                cancel = button(ui, "Отмена").clicked();
            });
            apply |= valid && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        });
    if cancel || modal.should_close() {
        return;
    }
    if apply {
        app.review_apply(ctx, d);
    } else {
        app.review.dialog = Some(d);
    }
}
