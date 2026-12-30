//! Shared controls stay in place when the reader hands focus to the editor.
use super::*;

pub(in crate::ui) fn begin_tags(app: &mut App, ctx: &Context) {
    app.edit_tags = !app.edit_tags;
    if app.edit_tags {
        app.end_selection();
        let entry = &app.rows[app.selected];
        app.detail_tags = App::editor_tags(entry);
        ctx.memory_mut(|m| m.request_focus(Id::new(("entry_tags", entry.id))));
    }
}

pub(super) fn target(app: &App, entry: &Entry) -> Target {
    if entry.syntax.is_some() {
        Target::Snippet(entry.id)
    } else if let Some(task) = app.primary_task(entry) {
        Target::Task(entry.id, task.marker)
    } else {
        Target::Note(entry.id)
    }
}

pub(super) fn header(app: &mut App, ctx: &Context) -> bool {
    let idx = app.selected;
    let Some(entry) = app.rows.get(idx) else {
        return false;
    };
    let target = target(app, entry);
    let c = palette(ctx);
    let batch = app.selection.as_ref().map(|ids| ids.len());
    let trash = app.filter == Filter::Trash;
    let (shelf, action) = match app.filter {
        Filter::Trash => ("Восстановить на прежнем месте", ShelfAction::Restore),
        Filter::Archive => ("Вернуть из архива", ShelfAction::Unarchive),
        _ => ("В архив", ShelfAction::Archive),
    };
    let mut pin = false;
    let mut toggle = false;
    let mut history = false;
    let mut transition = None;
    let mut convert = None;
    let mut edit_tags = false;
    let mut copy = false;
    let mut template = entry.template;
    let mut apply = false;
    let locked = app.lock_editor_navigation();
    let convertible =
        !app.filter.hidden() && !app.edit_tags && !app.editing() && !entry.body.trim().is_empty();
    // A save can remove the current row from the active filter. A release
    // over another entry must never trigger the original toolbar press.
    TopBottomPanel::top(Id::new(("reader_header", entry.id)))
        .show_separator_line(false)
        .frame(Frame::new().fill(c.panel).inner_margin(Margin::symmetric(22, 12)))
        .show(ctx, |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 38.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if locked {
                        ui.disable();
                    }
                    ui.spacing_mut().item_spacing.x = 8.;
                    if let Some(count) = batch {
                        ui.add_enabled_ui(!app.edit_tags && count > 0, |ui| {
                            if tool(ui, icon::TRASH, if trash { "Удалить навсегда" } else { "В корзину" }, c.muted).clicked() {
                                transition = Some(if trash { ShelfAction::Purge } else { ShelfAction::Trash });
                            }
                            if tool(ui, if app.filter.hidden() { icon::ARROW_BEND_UP_LEFT } else { icon::ARCHIVE }, shelf, c.muted).clicked() {
                                transition = Some(action);
                            }
                        });
                        ui.label(small(format!("Выбрано {count}")));
                        return;
                    }
                    let dots = tool(ui, icon::DOTS_THREE, "Другие действия", c.muted);
                    let id = dots.id.with("entry-actions");
                    if dots.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(id));
                    }
                    popup_below_widget(ui, id, &dots, PopupCloseBehavior::CloseOnClickOutside, |ui| {
                        ui.set_width(240.);
                        ui.spacing_mut().item_spacing.y = 2.;
                        ui.spacing_mut().interact_size.y = 29.;
                        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                            copy = ui.selectable_label(false, "Скопировать оригинал").clicked();
                            let raw = if app.raw_view { "Вернуть форматирование" } else { "Показать исходный текст" };
                            if ui.selectable_label(false, raw).clicked() {
                                app.raw_view = !app.raw_view;
                                ui.memory_mut(|m| m.close_popup());
                            }
                            if !trash {
                                edit_tags = ui.selectable_label(false, "Изменить теги").clicked();
                                if !app.edit_tags {
                                    history = ui.selectable_label(false, "История изменений").clicked();
                                }
                                if convertible {
                                    convert = list::conversion_actions(ui, target);
                                }
                                if entry.syntax.is_some() {
                                    ui.separator();
                                    ui.checkbox(&mut template, "Шаблон")
                                        .on_hover_text("При копировании и вставке можно заполнить поля вида {{hostname}}. {{date}}, {{time}} и {{uuid}} подставляются автоматически.");
                                    if template {
                                        apply = ui.selectable_label(false, "Заполнить и скопировать").clicked();
                                    }
                                    ui.horizontal(|ui| {
                                        files::tools::buttons(ui, target);
                                    });
                                }
                            }
                            ui.separator();
                            ui.add_enabled_ui(!app.edit_tags, |ui| {
                                if ui.selectable_label(false, shelf).clicked() {
                                    transition = Some(action);
                                }
                                let delete = if trash { "Удалить навсегда" } else { "В корзину" };
                                if ui.selectable_label(false, RichText::new(delete).color(c.red)).clicked() {
                                    transition = Some(if trash { ShelfAction::Purge } else { ShelfAction::Trash });
                                }
                            });
                        });
                    });
                    if !trash {
                        if app.links.get(target).is_some()
                            && tool(ui, icon::LINK, "Связать · Ссылки и обратные ссылки", c.muted).clicked()
                        {
                            links::show(ctx, target);
                        }
                        toggle = star(ui, entry.starred).clicked();
                        if crate::store::can_pin(&app.query, app.filter) {
                            pin = tool(ui, icon::PUSH_PIN, &list::pin_label(entry.pinned, &app.query),
                                if entry.pinned { c.accent } else { c.muted }).clicked();
                        }
                    }
                    if ui.available_width() > 122. {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space(6.);
                            ui.label(RichText::new(list::date(entry.created_at)).size(14.).color(c.muted));
                        });
                    }
                },
            );
        });
    if pin {
        app.toggle_note_pin(idx);
    } else if let Some(kind) = convert {
        app.convert_entry(entry.id, kind);
    } else if let Some(action) = transition {
        app.shelf_action(action);
    } else if history {
        app.show_versions();
    } else if toggle {
        app.star(idx);
    } else if edit_tags {
        begin_tags(app, ctx);
    } else if copy {
        app.copy_selected(ctx);
    } else if template != entry.template || apply {
        templates::reader(app, ctx, template, apply);
    } else {
        return false;
    }
    ctx.memory_mut(|m| m.close_popup());
    ctx.request_repaint();
    true
}

/// Stay aligned with the content even when a long note scrolls off screen.
fn footer(ctx: &Context, render: impl FnOnce(&mut Ui)) {
    let c = palette(ctx);
    let pad = if ctx.available_rect().height() > 550. {
        24
    } else {
        8
    };
    TopBottomPanel::bottom("entry-footer")
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(12, 0)),
        )
        .show(ctx, |ui| {
            ui.scope_builder(note_column(ui, false), |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.spacing_mut().interact_size.y = 32.;
                ui.separator();
                ui.add_space(pad as f32);
                ui.horizontal(|ui| {
                    ui.set_height(32.);
                    ui.spacing_mut().item_spacing.x = 6.;
                    render(ui);
                });
                ui.add_space(pad as f32);
            });
        });
}

fn tag_input(ui: &mut Ui, id: Id, tags: &mut String, catalog: &[(String, usize)]) -> (bool, bool) {
    let c = palette(ui.ctx());
    let mut parsed = crate::app::parse_tags(tags);
    let task = parsed.iter().any(|t| task_model::builtin(t));
    let mut changed = false;
    if tool(
        ui,
        icon::CHECK_CIRCLE,
        if task {
            "Убрать тег #tasks"
        } else {
            "Добавить тег #tasks"
        },
        if task { c.accent } else { c.muted },
    )
    .clicked()
    {
        if task {
            parsed.retain(|t| !task_model::builtin(t));
        } else {
            task_model::assign(&mut parsed);
        }
        *tags = parsed.join(" ");
        changed = true;
    }
    changed |= note_syntax::tag_menu(ui, tags);
    if changed {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let width = (ui.available_width() - 40.).max(52.);
    let response = suggest::tags(ui, id, tags, width, catalog, false);
    let done = tool(ui, icon::CHECK, "Применить теги", c.accent).clicked()
        || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
    (changed || response.changed(), done)
}

fn chip(ui: &mut Ui, tag: &str, c: Palette) -> Response {
    let color = if task_model::builtin(tag) {
        c.accent
    } else if stash::snippets::is_snippet(tag) {
        tasks::priority_color(3, &c)
    } else {
        theme::mix(c.ink, c.muted, 65)
    };
    let text = format!("#{tag}");
    let galley = ui
        .painter()
        .layout_no_wrap(text.clone(), FontId::proportional(14.), color);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 23., 30.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &text));
    if ui.is_rect_visible(rect) {
        let hot = response.hovered() || response.has_focus();
        let fill = theme::mix(c.panel, color, if hot { 18 } else { 9 });
        ui.painter().rect_filled(rect, 15, fill);
        let top = label_top(ui.painter(), rect.center().y, FontId::proportional(14.));
        ui.painter().galley(
            pos2(rect.center().x - galley.size().x * 0.5, top),
            galley,
            color,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn ribbon(ui: &mut Ui, tags: &[String], task: bool, editable: bool) -> (Option<String>, bool) {
    let mut query = None;
    let mut edit = false;
    let c = palette(ui.ctx());
    ScrollArea::horizontal()
        .id_salt("entry-tags")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                let special = |s: &str| task_model::builtin(s) || stash::snippets::is_snippet(s);
                if task
                    && !tags.iter().any(|s| task_model::builtin(s))
                    && chip(ui, task_model::ROOT, c).clicked()
                {
                    query = Some(format!("#{}", task_model::ROOT));
                }
                for tag in tags
                    .iter()
                    .filter(|s| special(s))
                    .chain(tags.iter().filter(|s| !special(s)))
                {
                    if chip(ui, tag, c).clicked() {
                        query = Some(format!("#{tag}"));
                    }
                }
                if editable {
                    edit = tool(ui, icon::PLUS, "Добавить или изменить теги", c.muted).clicked();
                }
            });
        });
    (query, edit)
}

fn attach(ui: &mut Ui, app: &mut App) {
    let c = palette(ui.ctx());
    #[cfg(windows)]
    if tool(ui, icon::PAPERCLIP, "Прикрепить файлы", c.muted).clicked() {
        if let Some(paths) = rfd::FileDialog::new().pick_files() {
            let ctx = ui.ctx();
            if app.page != Page::Compose {
                app.append_at_end(ctx);
                if !app.editing() {
                    return;
                }
            }
            app.receive_files(ctx, paths.into_iter().map(Incoming::File).collect());
        }
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        ui.add_enabled_ui(false, |ui| {
            tool(ui, icon::PAPERCLIP, "Перетащите файлы сюда", c.muted)
        })
        .response
        .on_disabled_hover_text("Перетащите файлы сюда");
    }
}

pub(super) fn detail_footer(app: &mut App, ctx: &Context) -> Option<String> {
    let idx = app.selected;
    let mut query = None;
    let mut edit = false;
    let mut done = false;
    footer(ctx, |ui| {
        if app.edit_tags {
            let id = Id::new(("entry_tags", app.rows[idx].id));
            done = tag_input(ui, id, &mut app.detail_tags, &app.catalog.tags).1;
        } else {
            let editable =
                app.rows[idx].trashed_at.is_none() && app.selection.is_none() && !app.moving();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if editable {
                    attach(ui, app);
                    let entry = &app.rows[idx];
                    if entry.syntax.is_none()
                        && !app.filter.hidden()
                        && !entry.body.is_empty()
                        && app.primary_task(entry).is_none()
                    {
                        super::super::embedded::button(ui, Some(entry.id));
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let entry = &app.rows[idx];
                    (query, edit) = ribbon(
                        ui,
                        &entry.tags,
                        entry.syntax.is_none() && task_model::primary(&entry.body, &entry.tags),
                        editable,
                    );
                });
            });
        }
    });
    if edit {
        begin_tags(app, ctx);
    }
    if done && !app.settings.open && app.article.is_none() {
        app.update_tags();
    }
    query
}

pub(super) fn compose_footer(app: &mut App, ctx: &Context, snippet: bool, body_id: Id) -> bool {
    let c = palette(ctx);
    let editing = app.editing();
    let tag_id = Id::new(if editing { "edit-tags" } else { "draft_tags" });
    let key = tag_id.with(app.edit.as_ref().map(|edit| edit.original.id));
    let mut open =
        ctx.memory(|m| m.has_focus(tag_id)) || ctx.data(|d| d.get_temp(key)).unwrap_or(false);
    let mut changed = false;
    footer(ctx, |ui| {
        if open {
            let (draft, tags) = match &mut app.edit {
                Some(edit) => (&mut edit.draft, &mut edit.tags),
                None => (&mut app.draft, &mut app.draft_tags),
            };
            let initial = key.with("initial-task");
            let task = !editing
                && ctx.data_mut(|d| {
                    *d.get_temp_mut_or_insert_with(initial, || {
                        crate::app::parse_tags(tags)
                            .iter()
                            .any(|s| task_model::builtin(s))
                    })
                });
            let (modified, done) = tag_input(ui, tag_id, tags, &app.catalog.tags);
            changed |= modified;
            if done || ctx.memory(|m| m.has_focus(body_id)) {
                if task {
                    let mut labels = crate::app::parse_tags(tags);
                    if !labels.iter().any(|s| task_model::builtin(s)) {
                        draft.body = task_model::unassign(&draft.body, &mut labels);
                        changed = true;
                    }
                }
                ctx.data_mut(|d| d.remove::<bool>(initial));
                open = false;
                app.focus = done;
            }
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            attach(ui, app);
            #[cfg(windows)]
            if tool(ui, icon::CLIPBOARD, "Вставить из буфера обмена", c.muted).clicked()
            {
                match crate::capture::paste_files_or_image() {
                    Ok(files) if files.is_empty() => {
                        app.focus = true;
                        ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                    }
                    Ok(files) => app.receive_files(ctx, files),
                    Err(e) => app.error(e),
                }
            }
            if !snippet {
                super::super::embedded::button(ui, None);
            }
            if !snippet
                && tool(ui, icon::CHECK_SQUARE, "Пункт чек-листа в заметке", c.muted).clicked()
            {
                insert_task(ctx, body_id, &mut app.active_draft().body);
                changed = true;
            }
            if ui.available_width() > 260. || app.lock_editor_navigation() {
                ui.label(
                    small(app.live.status()).color(if app.lock_editor_navigation() {
                        c.red
                    } else {
                        c.muted
                    }),
                );
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let (draft, tags) = match &app.edit {
                    Some(edit) => (&edit.draft, &edit.tags),
                    None => (&app.draft, &app.draft_tags),
                };
                let mut labels = crate::app::parse_tags(tags);
                if draft.body.contains('#')
                    && (!snippet || !labels.iter().any(|s| stash::snippets::is_snippet(s)))
                {
                    type Cache = cache::FrameCache<Vec<String>, InlineTags>;
                    let inline = ui.memory_mut(|m| m.caches.cache::<Cache>().get(&draft.body));
                    let manual = labels
                        .iter()
                        .map(|s| s.to_lowercase())
                        .collect::<std::collections::HashSet<_>>();
                    labels.extend(
                        inline
                            .into_iter()
                            .filter(|s| !manual.contains(&s.to_lowercase())),
                    );
                }
                let (tag, edit) = ribbon(ui, &labels, false, true);
                if edit || tag.is_some() {
                    app.focus = false;
                    open = true;
                    ctx.memory_mut(|m| m.request_focus(tag_id));
                    ctx.request_repaint();
                }
            });
        });
    });
    ctx.data_mut(|d| d.insert_temp(key, open));
    changed
}
