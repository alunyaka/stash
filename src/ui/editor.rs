pub use super::thumbnails::Previews;
use super::*;
use crate::store::{Attachment, Filter, Incoming, ShelfAction, TRASH_LIFETIME};

pub use crate::store::is_image;

#[cfg(windows)]
fn ocr_supported(name: &str) -> bool {
    matches!(
        name.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg"
    )
}

#[cfg(windows)]
fn ocr_controls(
    ui: &mut Ui,
    result: Option<&Result<String, String>>,
    editable: bool,
    inline: bool,
) -> Option<crate::ocr::Mode> {
    use crate::ocr::{self, Mode};
    let mut retry = None;
    match result {
        Some(Ok(text)) if !text.trim().is_empty() => {
            if compact_button(ui, "Скопировать текст с картинки").clicked()
            {
                ui.ctx().copy_text(text.clone());
                if inline {
                    ui.close_menu();
                }
            }
        }
        Some(Ok(_)) => {
            ui.label(small("Текст на картинке не найден"));
        }
        Some(Err(err)) if editable => {
            if compact_button(ui, "Повторить распознавание")
                .on_hover_text(err)
                .clicked()
            {
                retry = Some(Mode::Auto);
            }
        }
        None if editable => {
            ui.label(small("Распознавание текста…"));
        }
        _ => {}
    }
    if editable && result.is_some() {
        let hint = if ocr::russian_unavailable() {
            ui.label(small("Русское распознавание недоступно"))
                .on_hover_text(ocr::RUSSIAN_HELP);
            ocr::RUSSIAN_HELP
        } else {
            "Заменить сохранённый текст и обновить поиск с помощью русского распознавания Windows"
        };
        if compact_button(ui, "Распознать по-русски")
            .on_hover_text(hint)
            .clicked()
        {
            retry = Some(Mode::Russian);
        }
    }
    if retry.is_some() && inline {
        ui.close_menu();
    }
    retry
}

pub(super) fn tag_field(
    ui: &mut Ui,
    id: Id,
    buffer: &mut String,
    width: f32,
    colors: Palette,
    tags: &[(String, usize)],
    task: bool,
) -> Response {
    ui.label(RichText::new(icon::TAG).size(19.).color(colors.muted));
    suggest::tags(ui, id, buffer, width, tags, task)
}

pub(super) fn insert_task(ctx: &Context, id: Id, text: &mut String) {
    use eframe::egui::text::{CCursor, CCursorRange};
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("- [ ] ");
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(text.chars().count()))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

#[derive(Default)]
struct InlineTags;
impl cache::ComputerMut<&str, Vec<String>> for InlineTags {
    fn compute(&mut self, text: &str) -> Vec<String> {
        stash::tags::inline(text)
    }
}

fn live_tags(ui: &mut Ui, body: &str, manual: &str) {
    if !body.contains('#') {
        return;
    }
    type Cache = cache::FrameCache<Vec<String>, InlineTags>;
    let mut tags = ui.memory_mut(|m| m.caches.cache::<Cache>().get(body));
    let manual = crate::app::parse_tags(manual);
    tags.retain(|t| !manual.iter().any(|m| m.to_lowercase() == t.to_lowercase()));
    if !tags.is_empty() {
        ScrollArea::horizontal()
            .id_salt("inline-tags")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.;
                    for tag in tags {
                        tag_chip(ui, &format!("#{tag}")).on_hover_text("Тег из текста заметки");
                    }
                });
            });
    }
}

fn note_column(ui: &Ui, raw: bool) -> UiBuilder {
    let available = ui.available_width();
    let margin = ((available - 345.) * 0.18).max(6.);
    let width = (available - 2. * margin).clamp(1., if raw { 960. } else { 710. });
    let mut column = ui.max_rect();
    column.min.x += (available - width) / 2.;
    column.max.x = column.min.x + width;
    UiBuilder::new().max_rect(column)
}

pub fn compose(app: &mut App, ctx: &Context) {
    let mut changed = false;
    let colors = palette(ctx);
    let editing = app.editing();
    let snippet = match &app.edit {
        Some(edit) => note_syntax::snippet(&edit.draft.body, &edit.tags),
        None => note_syntax::snippet(&app.draft.body, &app.draft_tags),
    };
    let body_id = Id::new(if editing { "edit-body" } else { "draft" });
    // Dispatch after the editor so a paste and save in one frame never lose text.
    let save = app.confirm.is_none()
        && app.commands.is_none()
        && app.article.is_none()
        && app.template_form.is_none()
        && app.transform.is_none()
        && app.fragment.is_none()
        && !app.settings.open
        && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
    if editing {
        if header(app, ctx) {
            return;
        }
    } else {
        TopBottomPanel::top("composer")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(colors.panel)
                    .inner_margin(Margin::symmetric(16, 9)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(40.);
                    if tool(ui, icon::ARROW_LEFT, "Назад", colors.muted).clicked() {
                        app.leave_editor(ctx);
                        if app.page == Page::Compose
                            && !app.importing()
                            && !app.lock_editor_navigation()
                        {
                            app.navigate(Page::List);
                        }
                    }
                    ui.label(small(if snippet.is_some() {
                        "Новый сниппет"
                    } else {
                        "Новая заметка"
                    }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if star(ui, app.draft.starred).clicked() {
                            app.draft.starred = !app.draft.starred;
                            changed = true;
                        }
                        if app.has_draft()
                            && tool(ui, icon::TRASH, "Очистить черновик", colors.muted).clicked()
                        {
                            app.confirm = Some(Confirm::Clear);
                        }
                    });
                });
            });
        if app.page != Page::Compose || app.importing() {
            return;
        }
    }
    app.live.area = Some(ctx.available_rect());
    let auto = !editing || app.live.from_new;
    let scroll_key = if auto {
        0
    } else {
        app.edit.as_ref().unwrap().original.id
    };

    TopBottomPanel::bottom("compose_actions")
        .frame(toolbar(colors))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                #[cfg(windows)]
                {
                    if button(ui, format!("{}  Файлы", icon::PAPERCLIP)).clicked() {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            app.receive_files(ctx, files.into_iter().map(Incoming::File).collect());
                        }
                    }
                    if tool(
                        ui,
                        icon::CLIPBOARD,
                        "Вставить из буфера обмена",
                        colors.muted,
                    )
                    .clicked()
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
                }
                #[cfg(not(windows))]
                ui.label(small("Перетащите файлы сюда"));
                if snippet.is_none()
                    && tool(ui, icon::CHECK_SQUARE, "Добавить задачу", colors.muted).clicked()
                {
                    insert_task(ctx, body_id, &mut app.active_draft().body);
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        small(app.live.status()).color(if app.lock_editor_navigation() {
                            colors.red
                        } else {
                            colors.muted
                        }),
                    );
                });
            });
        });
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(colors.panel)
                .inner_margin(Margin::symmetric(12, 8)),
        )
        .show(ctx, |ui| {
            ui.scope_builder(note_column(ui, false), |ui| {
                ui.add_space(5.);
                let height = ui.available_height();
                let (draft, tags, original_files, previous) = match &mut app.edit {
                    Some(edit) => (
                        &mut edit.draft,
                        &mut edit.tags,
                        edit.original.files.as_slice(),
                        Some(edit.original.body.as_str()),
                    ),
                    None => (&mut app.draft, &mut app.draft_tags, &[][..], None),
                };
                let files_height = if draft.files.is_empty() || (snippet.is_none() && !attachment::has_footer(ctx, draft)) {
                    0.
                } else {
                    (height * 0.32).min(134.)
                };
                let now = chrono::Local::now().naive_local();
                let suggestion = if !auto || snippet.is_some() {
                    None
                } else {
                    task_input::suggest(&draft.body, now)
                };
                let reserve = if snippet.is_some() {
                    let top = ui.cursor().top();
                    let title = note_syntax::title_field(
                        ui,
                        Id::new(if editing { "edit-title" } else { "draft_title" }),
                        &mut draft.snippet_title,
                        ui.available_width(),
                        false,
                    );
                    changed |= title.changed();
                    app.focus |= app.article.is_none() && title.lost_focus()
                        && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.separator();
                    ui.cursor().top() - top
                } else if suggestion.is_some() {
                    36.
                } else {
                    0.
                };
                let text_height = (height - files_height - reserve - 92.).max(60.);
                ScrollArea::vertical()
                    .id_salt(("text", scroll_key))
                    .max_height(text_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let response = if let Some(snippet) = snippet {
                            note_syntax::editor(
                                ui,
                                body_id,
                                &mut draft.body,
                                snippet,
                                text_height,
                                &app.catalog.tags,
                            )
                        } else {
                            attachment::editor(
                                ui,
                                body_id,
                                draft,
                                original_files,
                                &mut app.previews,
                                &app.catalog.tags,
                                suggest::Body {
                                    height: text_height,
                                    font: fonts::note(ui.ctx(), 16., false),
                                    hint: "Введите текст или вставьте файлы. Нажмите / для вставки блока…",
                                    previous,
                                    auto: auto && !app.disable_schedule,
                                },
                            )
                        };
                        changed |= response.changed();
                        if response.changed() && draft.body.is_empty() && !editing {
                            app.disable_schedule = false;
                        }
                        if app.article.is_none() && app.focus && app.page == Page::Compose {
                            response.request_focus();
                            app.focus = false;
                        }
                    });
                if let Some(parsed) = suggestion {
                    let disabled = app.disable_schedule;
                    task_input::badge(ui, &parsed, &mut app.disable_schedule, now.date());
                    changed |= disabled != app.disable_schedule;
                }
                if files_height > 0. {
                    changed |= attachment::footer(
                        ui, body_id, draft, original_files, &mut app.previews, files_height, snippet.is_some()
                    );
                }
                ui.separator();
                if snippet.is_none() { live_tags(ui, &draft.body, tags); }
                ui.horizontal(|ui| {
                    if note_syntax::tag_menu(ui, tags) {
                        changed = true;
                        app.focus = true;
                    }
                    changed |= tag_field(
                        ui,
                        Id::new(if editing { "edit-tags" } else { "draft_tags" }),
                        tags,
                        ui.available_width() - 38.,
                        colors,
                        &app.catalog.tags,
                        false,
                    ).changed();
                });
            });
        });
    if changed {
        app.draft_changed();
    }
    if save && app.article.is_none() && app.page == Page::Compose {
        app.save(ctx);
        ctx.request_repaint();
    }
}

pub(super) fn incoming(
    ui: &mut Ui,
    files: &mut Vec<Incoming>,
    original_files: &[Attachment],
    previews: &mut Previews,
    files_height: f32,
    colors: Palette,
) {
    if let Some(index) = incoming_rows(
        ui,
        files,
        original_files,
        previews,
        files_height,
        colors,
        None,
    ) {
        files.remove(index);
        previews.remove(index);
    }
}

pub(super) fn incoming_rows(
    ui: &mut Ui,
    files: &[Incoming],
    original_files: &[Attachment],
    previews: &mut Previews,
    files_height: f32,
    colors: Palette,
    visible: Option<&[usize]>,
) -> Option<usize> {
    let count = visible.map_or(files.len(), <[usize]>::len);
    // Keep every row the same height while thumbnails load, including the
    // shorter rows in the quick popup. Avoid touching offscreen files.
    let row_height = files_height.clamp(44., 54.);
    let side = row_height - 12.;
    ScrollArea::vertical()
        .id_salt("incoming")
        .min_scrolled_height(row_height)
        .max_height(files_height)
        .show_rows(ui, row_height, count, |ui, range| {
            let mut remove = None;
            for i in range {
                let i = visible.map_or(i, |indices| indices[i]);
                let file = &files[i];
                let name = attachment::name(file, original_files, i);
                Frame::new()
                    .fill(colors.pale)
                    .corner_radius(8)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (area, _) =
                                ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                            if ui.is_rect_visible(area) {
                                let img = is_image(&name)
                                    .then(|| previews.texture(ui.ctx(), i, file))
                                    .flatten();
                                if let Some(texture) = img {
                                    let size = texture.size_vec2()
                                        * (side / texture.size_vec2().max_elem());
                                    ui.painter().image(
                                        texture.id(),
                                        Rect::from_center_size(area.center(), size),
                                        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    ui.painter().text(
                                        area.center(),
                                        Align2::CENTER_CENTER,
                                        icon::FILE,
                                        FontId::proportional(20.),
                                        colors.accent,
                                    );
                                }
                            }
                            file_label(ui, &name, 62.);
                            if tool(ui, icon::X, "Убрать вложение", colors.muted).clicked()
                            {
                                remove = Some(i);
                            }
                        });
                    });
            }
            remove
        })
        .inner
}

fn file_label(ui: &mut Ui, name: &str, space_for_actions: f32) {
    let size = vec2(ui.available_width() - space_for_actions, 32.);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(size.x);
        ui.add(Label::new(name).truncate());
    });
}

fn empty(app: &mut App, ctx: &Context) {
    let colors = palette(ctx);
    CentralPanel::default()
        .frame(Frame::new().fill(colors.panel).inner_margin(22))
        .show(ctx, |ui| {
            ui.add_space((ui.available_height() * 0.5 - 94.).max(0.));
            ui.vertical_centered(|ui| {
                if app.filter.hidden() {
                    let trash = app.filter == Filter::Trash;
                    let glyph = if trash { icon::TRASH } else { icon::ARCHIVE };
                    ui.label(RichText::new(glyph).size(45.).color(colors.accent));
                    if !app.query.trim().is_empty() {
                        ui.label(bold("Нет подходящих записей", 23.));
                        if button(ui, "Сбросить поиск").clicked() {
                            app.select_filter(app.filter);
                        }
                    } else if trash {
                        ui.label(bold("Корзина пуста", 23.));
                        ui.label(small("Удалённые записи хранятся здесь 30 дней."));
                    } else {
                        ui.label(bold("Архив пуст", 23.));
                        ui.label(small("Здесь можно хранить записи без ограничения срока."));
                    }
                    return;
                }
                if let Some(path) = app.snippet_scope() {
                    ui.label(
                        RichText::new(icon::BRACKETS_CURLY)
                            .size(45.)
                            .color(colors.accent),
                    );
                    ui.label(bold(format!("#{path}"), 21.));
                    ui.label(small("Нажмите Ctrl+N или перетащите запись на этот тег."));
                    ui.add_space(6.);
                    if primary(
                        ui,
                        if app.has_draft() {
                            "Продолжить черновик"
                        } else {
                            "Новый сниппет"
                        },
                    )
                    .clicked()
                    {
                        app.navigate(Page::Compose);
                    }
                    return;
                }
                let searching = app.catalog.count != 0;
                let sorted =
                    searching && app.filter == Filter::Untagged && app.query.trim().is_empty();
                ui.label(
                    RichText::new(if sorted {
                        icon::CHECK_CIRCLE
                    } else if searching {
                        icon::MAGNIFYING_GLASS
                    } else {
                        icon::NOTE_PENCIL
                    })
                    .size(45.)
                    .color(colors.accent),
                );
                ui.label(bold(
                    if sorted {
                        "У всех записей есть теги"
                    } else if searching {
                        "Нет подходящих записей"
                    } else {
                        if app.catalog.archived != 0 || app.catalog.trashed != 0 {
                            "Нет активных записей"
                        } else {
                            "Первая запись"
                        }
                    },
                    23.,
                ));
                if searching {
                    if button(ui, "Показать все записи").clicked() {
                        app.select_filter(Filter::All);
                    }
                } else {
                    let hint = app.active_keys.get(Command::Compose).map_or_else(
                        || "Перетащите файл сюда.".to_owned(),
                        |key| format!("Перетащите файл сюда или нажмите {key}."),
                    );
                    ui.label(small(hint));
                    ui.add_space(6.);
                    if primary(ui, "Создать запись").clicked() {
                        app.navigate(Page::Compose);
                    }
                }
            });
        });
}

fn header(app: &mut App, ctx: &Context) -> bool {
    let idx = app.selected;
    let Some(entry) = app.rows.get(idx) else {
        return false;
    };
    use stash::store::links::Target;
    let target = if entry.syntax.is_some() {
        Target::Snippet(entry.id)
    } else {
        Target::Note(entry.id)
    };
    let colors = palette(ctx);
    let starred = entry.starred;
    let pinned = entry.pinned;
    let mut pin = false;
    let date = list::date(entry.created_at);
    let mut toggle = false;
    let mut history = false;
    let mut transition = None;
    let show_date = ctx.available_rect().width() > 532.;
    let batch = app.selection.as_ref().map(|ids| ids.len());
    // A save can remove the current row from the active filter. A release
    // over another entry must never trigger the original toolbar press.
    TopBottomPanel::top(Id::new(("reader_header", entry.id)))
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(colors.panel)
                .inner_margin(Margin::symmetric(16, 9)),
        )
        .show(ctx, |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 40.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    Frame::new()
                        .fill(colors.panel)
                        .stroke(Stroke::new(1_f32, colors.line))
                        .corner_radius(20)
                        .inner_margin(Margin::symmetric(5, 3))
                        .shadow(epaint::Shadow {
                            offset: [0, 2],
                            blur: 9,
                            spread: 0,
                            color: Color32::from_black_alpha(if colors.dark { 40 } else { 12 }),
                        })
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.;
                            if app.lock_editor_navigation() {
                                ui.disable();
                            }
                            let trash = app.filter == Filter::Trash;
                            let (glyph, hint, action) = match app.filter {
                                Filter::Trash => (
                                    icon::ARROW_BEND_UP_LEFT,
                                    "Восстановить на прежнем месте",
                                    ShelfAction::Restore,
                                ),
                                Filter::Archive => (
                                    icon::ARROW_BEND_UP_LEFT,
                                    "Вернуть из архива",
                                    ShelfAction::Unarchive,
                                ),
                                _ => (icon::ARCHIVE, "В архив", ShelfAction::Archive),
                            };
                            ui.add_enabled_ui(!app.edit_tags && batch != Some(0), |ui| {
                                let hint_delete = if trash {
                                    "Удалить навсегда"
                                } else {
                                    "В корзину"
                                };
                                if tool(ui, icon::TRASH, hint_delete, colors.muted).clicked() {
                                    transition = Some(if trash {
                                        ShelfAction::Purge
                                    } else {
                                        ShelfAction::Trash
                                    });
                                }
                                if tool(ui, glyph, hint, colors.muted).clicked() {
                                    transition = Some(action);
                                }
                            });
                            if let Some(count) = batch {
                                ui.label(small(format!("Выбрано {count}")));
                                return;
                            }
                            let (separator, _) =
                                ui.allocate_exact_size(vec2(5., 18.), Sense::hover());
                            ui.painter().vline(
                                separator.center().x,
                                separator.y_range(),
                                Stroke::new(1_f32, colors.line),
                            );
                            if tool(ui, icon::COPY, "Скопировать оригинал", colors.muted).clicked()
                            {
                                app.copy_selected(ctx);
                            }
                            if tool(
                                ui,
                                icon::CODE,
                                if app.raw_view {
                                    "Вернуть форматирование"
                                } else {
                                    "Показать исходный текст"
                                },
                                if app.raw_view {
                                    colors.accent
                                } else {
                                    colors.muted
                                },
                            )
                            .clicked()
                            {
                                app.raw_view = !app.raw_view;
                            }
                            if trash {
                                return;
                            }
                            if tool(
                                ui,
                                icon::TAG,
                                "Изменить теги",
                                if app.edit_tags {
                                    colors.accent
                                } else {
                                    colors.muted
                                },
                            )
                            .clicked()
                            {
                                app.edit_tags = !app.edit_tags;
                                app.detail_tags = app.rows[idx].manual_tags().join(" ");
                                if app.edit_tags {
                                    app.end_selection();
                                    ctx.memory_mut(|m| {
                                        m.request_focus(Id::new(("entry_tags", app.rows[idx].id)))
                                    });
                                }
                            }
                            if app.links.get(target).is_some()
                                && tool(
                                    ui,
                                    icon::LINK,
                                    "Связать · Ссылки и обратные ссылки",
                                    colors.muted,
                                )
                                .clicked()
                            {
                                links::show(ctx, target);
                            }
                            if !app.edit_tags {
                                history = tool(
                                    ui,
                                    icon::CLOCK_COUNTER_CLOCKWISE,
                                    "История изменений",
                                    colors.muted,
                                )
                                .clicked();
                            }
                            toggle = star(ui, starred).clicked();
                            if crate::store::can_pin(&app.query, app.filter) {
                                pin = tool(
                                    ui,
                                    if pinned {
                                        icon::PUSH_PIN_SLASH
                                    } else {
                                        icon::PUSH_PIN
                                    },
                                    &list::pin_label(pinned, &app.query),
                                    if pinned { colors.accent } else { colors.muted },
                                )
                                .clicked();
                            }
                        });
                    if show_date {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space(6.);
                            ui.label(small(date).color(colors.muted));
                        });
                    }
                },
            );
        });
    if pin {
        app.toggle_note_pin(idx);
    } else if let Some(action) = transition {
        app.shelf_action(action);
    } else if history {
        app.show_versions();
    } else if toggle {
        app.star(idx);
    } else {
        return false;
    }
    ctx.request_repaint();
    true
}

pub fn detail(app: &mut App, ctx: &Context) {
    let idx = app.selected;
    if app.rows.get(idx).is_none() {
        empty(app, ctx);
        return;
    }
    if header(app, ctx) {
        return;
    }
    let show_date = ctx.available_rect().width() > 532.;
    let colors = palette(ctx);
    if app.edit_tags {
        TopBottomPanel::bottom("detail_tags")
            .frame(toolbar(colors))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let id = Id::new(("entry_tags", app.rows[idx].id));
                    if note_syntax::tag_menu(ui, &mut app.detail_tags) {
                        ctx.memory_mut(|m| m.request_focus(id));
                    }
                    let response = tag_field(
                        ui,
                        id,
                        &mut app.detail_tags,
                        ui.available_width() - 148.,
                        colors,
                        &app.catalog.tags,
                        false,
                    );
                    if button(ui, "Применить").clicked()
                        || (!app.settings.open
                            && app.article.is_none()
                            && response.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        app.update_tags();
                    }
                });
            });
    }
    #[cfg(windows)]
    if let Some(id) = app
        .rows
        .get(app.selected)
        .filter(|entry| !app.moving() && entry.files.iter().any(|file| ocr_supported(&file.name)))
        .map(|entry| entry.id)
    {
        app.load_ocr(id);
    }
    #[cfg(windows)]
    let mut retry = None;
    let Some(entry) = app.rows.get(app.selected) else {
        return;
    };
    let mut error = None;
    let mut query = None;
    let mut toggle_task = None;
    let mut end_click = false;
    let show_source = !app.moving();
    if show_source
        && !app.raw_view
        && entry.syntax.is_none()
        && app.article_images.as_ref().map(|(id, _)| *id) != Some(entry.id)
    {
        let bindings = if !entry.files.is_empty()
            && (entry.body.contains("stash-image:") || entry.body.contains("stash-file:"))
        {
            app.db
                .lock()
                .unwrap()
                .article_images(entry.id)
                .unwrap_or_else(|err| {
                    error = Some(format!("Не удалось прочитать список иллюстраций. {err}"));
                    Vec::new()
                })
        } else {
            Vec::new()
        };
        app.article_images = Some((entry.id, bindings));
    }
    let bindings = app
        .article_images
        .as_ref()
        .filter(|(id, _)| *id == entry.id)
        .map_or(&[][..], |(_, images)| images.as_slice());
    let mut template_enabled = entry.template;
    let mut apply_template = false;
    let mut file_action = None;
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(colors.panel)
                .inner_margin(Margin::symmetric(12, 8)),
        )
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt(("reader", entry.id, app.raw_view))
                .show(ui, |ui| {
                    ui.scope_builder(note_column(ui,app.raw_view), |ui| {
                        ui.add_space(5.);
                        if !show_date {
                            ui.label(small(list::date(entry.created_at)).color(colors.muted));
                        }
                        if show_source {
                            app.sources.entry_button(ui,&app.db,entry);
                        }
                        if let Some(deleted) = entry.trashed_at {
                            if let Some(date) = chrono::DateTime::from_timestamp(
                                deleted.saturating_add(TRASH_LIFETIME),
                                0,
                            ) {
                                let due = date
                                    .with_timezone(&chrono::Local)
                                    .format("%d.%m.%Y в %H:%M")
                                    .to_string();
                                ui.label(
                                    small(format!("Автоматическое удаление {due}"))
                                        .color(colors.red),
                                );
                                ui.add_space(6.);
                            }
                        }
                        if !app.raw_view {
                            note_syntax::heading(ui, &entry.snippet_title);
                        }
                        let mut illustrated = std::collections::HashSet::new();
                        let mut images = thumbnails::ReaderImages::new(
                            &mut app.reader_images,
                            &mut app.thumbnails,
                        );
                        let mut show_file = |ui: &mut Ui, i: usize, inline: bool| {
                            let file = &entry.files[i];
                            let editable = entry.trashed_at.is_none();
                            #[cfg(windows)]
                            let mut ocr = |ui: &mut Ui| {
                                if ocr_supported(&file.name) {
                                    if let Some(mode) = ocr_controls(
                                        ui, app.recognition.result(entry.id, i), editable, inline,
                                    ) {
                                        retry = Some((entry.id, i, mode));
                                    }
                                }
                            };
                            #[cfg(not(windows))]
                            let ocr = |_: &mut Ui| {};
                            let result = if inline && is_image(&file.name) {
                                attachment::illustration(ui, file, &mut images, editable, colors, ocr)
                            } else {
                                let result = attachment::show(ui, file, &mut images, editable, colors);
                                ocr(ui);
                                result
                            };
                            match result {
                                Ok(Some(action)) => file_action = Some((i, action)),
                                Ok(None) => {}
                                Err(err) => error = Some(err.to_string()),
                            }
                        };
                        if !entry.body.is_empty() {
                            if app.raw_view {
                                fragments::label(
                                    ui,
                                    Label::new(
                                        RichText::new(&entry.body).font(fonts::code(ui.ctx(), 14.)),
                                    )
                                    .wrap(),
                                    None,
                                );
                            } else if let Some(language) = entry.syntax.as_deref() {
                                if entry.trashed_at.is_none() {
                                    ui.horizontal(|ui| {
                                        files::tools::buttons(
                                            ui,
                                            crate::store::links::Target::Snippet(entry.id),
                                        )
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.checkbox(&mut template_enabled, "Шаблон")
                                            .on_hover_text("Поля вида {{hostname}} заполняются при копировании и вставке. {{date}}, {{time}} и {{uuid}} подставляются автоматически.");
                                        if template_enabled {
                                            apply_template = compact_button(ui, "Заполнить и скопировать").clicked();
                                        }
                                    });
                                }
                                note_syntax::read(ui, &entry.body, language);
                            } else {
                                let hidden;
                                let tasks = if app.filter.hidden() {
                                    hidden = stash::store::tasks::parse(
                                        entry.id,
                                        &entry.body,
                                        entry.manual_tags(),
                                    );
                                    hidden.iter().collect()
                                } else {
                                    app.tasks.for_entry(entry.id)
                                };
                                let (marker, used) = markdown::render_entry(
                                    ui, entry, &tasks, app.filter.hidden(), bindings,
                                    |ui, i| show_file(ui, i, true),
                                );
                                illustrated = used;
                                if let Some(marker) = marker {
                                    toggle_task =
                                        tasks.into_iter().find(|t| t.marker == marker).cloned();
                                }
                            }
                        }
                        if illustrated.len() < entry.files.len() && !entry.body.is_empty() {
                            ui.add_space(12.);
                        }
                        for i in 0..entry.files.len() {
                            if !illustrated.contains(&i) {
                                show_file(ui, i, false);
                            }
                        }
                        ui.add_space(14.);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6., 6.);
                            for tag in &entry.tags {
                                let name = format!("#{tag}");
                                if tag_chip(ui, &name).clicked() {
                                    query = Some(name);
                                }
                            }
                        });
                        use stash::store::links::Target;
                        let target = if entry.syntax.is_some() {
                            Target::Snippet(entry.id)
                        } else {
                            Target::Note(entry.id)
                        };
                        if app.links.get(target).is_some() {
                            links::related(ui, &app.links, target, 5);
                        }
                        if entry.trashed_at.is_none() && !app.edit_tags && app.selection.is_none(){
                            let space=vec2(ui.available_width(),ui.available_height().max(36.));
                            end_click=ui.allocate_response(space,Sense::click()).on_hover_cursor(CursorIcon::Text).clicked();
                        }
                        ui.add_space(16.);
                    });
                });
        });
    if template_enabled != entry.template || apply_template {
        templates::reader(app, ctx, template_enabled, apply_template);
        return;
    }
    if !app.edit_tags && entry.trashed_at.is_none() && app.selection.is_none() && !app.modal_open()
    {
        let offset = if end_click {
            Some(entry.body.chars().count())
        } else {
            fragments::clicked_offset(ctx, &entry.body)
        };
        if let Some(offset) = offset {
            app.begin_at(ctx, offset);
            return;
        }
    }
    if let Some((i, action)) = file_action {
        match action {
            attachment::Action::View => app.viewer = Viewer::note(ctx, entry, i),
            attachment::Action::Width(width) => app.resize_image(i, width),
            attachment::Action::Rename => {
                let file = entry.files[i].clone();
                app.begin_rename_file(entry.id, i, &file);
            }
        }
    }
    if let Some(err) = error {
        app.error(err);
    }
    #[cfg(windows)]
    if let Some((id, i, mode)) = retry {
        app.retry_ocr(id, i, mode);
        ctx.request_repaint();
    }
    if let Some(task) = toggle_task {
        app.toggle_task(&task);
    }
    if let Some(query) = query {
        if app.filter.hidden() {
            if app.query == query {
                app.query.clear();
            } else {
                app.query = query;
            }
            app.filter_changed();
            return;
        }
        app.tag_clicked(ctx, query);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{CaptureSource, Draft, Store};
    use image::ImageEncoder;
    use stash::location::Location;
    use std::sync::{atomic::AtomicBool, Arc};

    #[test]
    fn article_reader_opens_inline_images_and_keeps_unplaced_attachments() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let token = "1234567890abcdef1234567890abcdef";
        let mut bytes = vec![];
        image::codecs::png::PngEncoder::new(&mut bytes).write_image(
            &vec![128; 180 * 100 * 3],
            180,
            100,
            image::ExtendedColorType::Rgb8,
        )?;
        let draft = Draft {
            body: format!("# Статья\n\n![Схема](stash-image:{token})\n\nТекст"),
            files: vec![Incoming::Png(bytes)],
            ..Draft::default()
        };
        let id = db
            .plan_article(
                Arc::new(draft),
                CaptureSource::default(),
                vec![token.into()],
            )?
            .stage(&AtomicBool::new(false))?
            .commit(&mut db, None)?;
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, db, Location::new(dir.path())?);
        let frame = |app: &mut App, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(820., 720.))),
                    events,
                    ..Default::default()
                },
                |ctx| detail(app, ctx),
            )
        };
        let footer = Id::new(("reader-image", &app.rows[0].files[0].path));
        let painted = frame(&mut app, vec![]);
        assert_eq!(app.article_images, Some((id, vec![(0, token.into())])));
        assert!(ctx.read_response(footer).is_none());
        let heading = painted
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "Статья" => Some(t.pos),
                _ => None,
            })
            .expect("heading above the local illustration");
        // Stay near the common top edge of the lazy placeholder and actual PNG.
        let pos = heading + vec2(24., 76.);
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.viewer.take().is_some());
        app.rows[0].body = "Без иллюстрации".into();
        frame(&mut app, vec![]);
        assert!(ctx.read_response(footer).is_some());
        Ok(())
    }
}
