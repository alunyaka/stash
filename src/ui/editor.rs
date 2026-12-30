mod chrome;
pub(crate) mod task_view;
pub use super::thumbnails::Previews;
use super::*;
use crate::store::{Attachment, Filter, Incoming, ShelfAction, TRASH_LIFETIME};
pub(super) use chrome::begin_tags;
use chrome::header;
use stash::store::{links::Target, tasks as task_model, Entry};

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
pub(super) fn ocr_controls(
    ui: &mut Ui,
    result: Option<&Result<String, String>>,
    editable: bool,
) -> Option<crate::ocr::Mode> {
    use crate::ocr::Mode;
    if !editable && result.is_none() {
        return None;
    }
    ui.separator();
    match result {
        Some(Ok(text)) if !text.trim().is_empty() => {
            if ui.button("Скопировать текст с картинки").clicked() {
                ui.ctx().copy_text(text.clone());
                ui.close_menu();
            }
        }
        Some(Ok(_)) => {
            ui.label(small("Текст на картинке не найден"));
        }
        Some(Err(err)) => {
            ui.label(small("Не удалось распознать текст"))
                .on_hover_text(err);
        }
        None => {
            ui.label(small("Распознавание текста…"));
            return None;
        }
    }
    let mut retry = None;
    if editable {
        ui.menu_button("Распознать заново", |ui| {
            for (label, mode) in [
                ("Автоматически", Mode::Auto),
                ("Русский", Mode::Russian),
                ("Английский", Mode::English),
            ] {
                if ui.button(label).clicked() {
                    retry = Some(mode);
                    ui.close_menu();
                }
            }
        });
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

fn note_column(ui: &Ui, raw: bool) -> UiBuilder {
    let available = ui.available_width();
    let margin = ((available - 360.) * 0.14).max(4.);
    let width = (available - 2. * margin).clamp(1., if raw { 960. } else { 710. });
    let mut column = ui.max_rect();
    column.min.x += (available - width) / 2.;
    column.max.x = column.min.x + width;
    UiBuilder::new().max_rect(column)
}

pub fn compose(app: &mut App, ctx: &Context) {
    let mut changed = false;
    let mut image_action = Ok(None);
    #[cfg(windows)]
    let mut retry = None;
    #[cfg(windows)]
    let image_entry = app
        .edit
        .as_ref()
        .filter(|edit| {
            edit.original
                .files
                .iter()
                .any(|file| ocr_supported(&file.name))
        })
        .map(|edit| edit.original.id);
    #[cfg(windows)]
    if let Some(id) = image_entry {
        app.load_ocr(id);
    }
    let colors = palette(ctx);
    let editing = app.editing();
    let snippet = match &app.edit {
        Some(edit) => note_syntax::snippet(&edit.draft.body, &edit.tags),
        None => note_syntax::snippet(&app.draft.body, &app.draft_tags),
    };
    let body_id = Id::new(if editing { "edit-body" } else { "draft" });
    // Dispatch after the editor so a paste and save in one frame never lose text.
    let save = app.confirm.is_none()
        && app.viewer.is_none()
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
            .frame(toolbar(colors))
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

    changed |= chrome::compose_footer(app, ctx, snippet.is_some(), body_id);
    let unlocked = !app.lock_editor_navigation();
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(colors.panel)
                .inner_margin(Margin::symmetric(12, 8)),
        )
        .show(ctx, |ui| {
            ui.scope_builder(note_column(ui, false), |ui| {
                ui.add_space(18.);
                let height = ui.available_height();
                // Ctrl+E opens the whole Markdown source. A click or paste in
                // the description must never edit the title or its schedule.
                let main = app.edit.as_ref().filter(|edit| {
                    app.live.direct && snippet.is_none()
                        && edit.original.syntax.is_none()
                        && edit.draft.body.lines().next() == edit.original.body.lines().next()
                        && task_model::primary(&edit.original.body, &edit.original.tags)
                        && crate::app::parse_tags(&edit.tags).iter().any(|t| task_model::builtin(t))
                }).and_then(|edit| app.tasks.first_for_entry(edit.original.id));
                // A description-only undo item must never replace a whole
                // note if a tag edit switches the type mid-session.
                let session = body_id.with("description-editor");
                let description = main.is_some();
                let was_description = ctx.data_mut(|d| {
                    let previous = d.get_temp::<bool>(session);
                    d.insert_temp(session, description);
                    previous
                });
                if was_description.is_some_and(|was| was != description) {
                    task_view::reset_after_conversion(ctx, 0);
                }
                let (draft, tags, original_files, previous) = match &mut app.edit {
                    Some(edit) => (
                        &mut edit.draft,
                        &mut edit.tags,
                        edit.original.files.as_slice(),
                        Some(edit.original.body.as_str()),
                    ),
                    None => (&mut app.draft, &mut app.draft_tags, &[][..], None),
                };
                let (photos, has_files) = attachment::unplaced(ctx, draft, original_files, snippet.is_some());
                let files_height = if !has_files {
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
                let mut start = 0;
                let reserve = if let Some(main) = main {
                    start = task_view::description(&draft.body, main);
                    let top = ui.cursor().top();
                    task_view::heading(ui, main, unlocked);
                    if draft.body[start..].starts_with(['\r','\n']) {
                        ui.add_space(-20.);
                    }
                    // Flush on press before the title/metadata handles its click.
                    if let Some(area) = &mut app.live.area {
                        area.min.y = ui.cursor().top();
                    }
                    ui.cursor().top() - top
                } else if snippet.is_some() {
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
                    ui.add_space(18.);
                    ui.cursor().top() - top
                } else if suggestion.is_some() {
                    36.
                } else {
                    0.
                };
                let text_height = (height - files_height - reserve - 12.).max(60.);
                ScrollArea::vertical()
                    .id_salt(("text", scroll_key))
                    .max_height(text_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let response = if let Some(snippet) = snippet {
                            note_syntax::card(ui).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                if let Some(language) = note_syntax::tools(ui, &draft.body, snippet.language, true) {
                                    *tags = with_language(tags, language);
                                    changed = true;
                                }
                                note_syntax::editor(
                                    ui,
                                    body_id,
                                    &mut draft.body,
                                    snippet,
                                    (text_height - 102.).max(48.),
                                    &app.catalog.tags,
                                )
                            }).inner
                        } else {
                            task_view::edit(ui, draft, start, |ui, draft| attachment::editor(
                                ui,
                                body_id,
                                draft,
                                Some(attachment::EditorImages {
                                    originals: original_files,
                                    tail: &photos,
                                    cache: thumbnails::ReaderImages::new(&mut app.reader_images, &mut app.thumbnails),
                                    action: &mut image_action,
                                    #[cfg(windows)]
                                    ocr: &mut |ui, i| {
                                        if let Some(id) = image_entry.filter(|_| ocr_supported(&original_files[i].name)) {
                                            if let Some(mode) = ocr_controls(ui, app.recognition.result(id, i), true) {
                                                retry = Some((id, i, mode));
                                            }
                                        }
                                    },
                                }),
                                &mut app.previews,
                                &app.catalog.tags,
                                suggest::Body {
                                    height: text_height,
                                    font: fonts::note(ui.ctx(), 16., false),
                                    hint: if start > 0 { "Описание задачи…" } else { "Введите текст или вставьте файлы. Нажмите / для вставки блока…" },
                                    previous: previous.map(|body| if let Some(main) = main {
                                        &body[task_view::description(body,main)..]
                                    } else { body }),
                                    auto: auto && !app.disable_schedule,
                                },
                            ))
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
            });
        });
    match image_action {
        Ok(Some((i, attachment::Action::View))) => {
            if let Some(edit) = &app.edit {
                app.viewer = Viewer::note(ctx, &edit.original, i);
            }
        }
        Ok(Some((i, attachment::Action::Width(width)))) => app.resize_image(i, width),
        Err(err) => app.error(err),
        _ => {}
    }
    #[cfg(windows)]
    if let Some((id, i, mode)) = retry {
        app.retry_ocr(id, i, mode);
        ctx.request_repaint();
    }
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

fn with_language(manual: &str, language: &str) -> String {
    let mut tags = crate::app::parse_tags(manual);
    stash::snippets::assign(&mut tags, &stash::snippets::path(language));
    tags.join(" ")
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
    let colors = palette(ctx);
    let query = chrome::detail_footer(app, ctx);
    if app.page == Page::Compose || app.selected != idx {
        return;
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
    let mut language_change = None;
    let mut edit_title = false;
    let mut edit_task = None;
    let mut task_update = None;
    let mut description = 0;
    let target = chrome::target(app, entry);
    let can_edit =
        entry.trashed_at.is_none() && !app.edit_tags && app.selection.is_none() && !app.moving();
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
                    ui.scope_builder(note_column(ui, app.raw_view), |ui| {
                        ui.add_space(18.);
                        if show_source {
                            app.sources.entry_button(ui, &app.db, entry);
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

                        let mut illustrated = std::collections::HashSet::new();
                        let mut images = thumbnails::ReaderImages::new(
                            &mut app.reader_images,
                            &mut app.thumbnails,
                        );
                        let mut show_file = |ui: &mut Ui, i: usize, inline: bool| {
                            let file = &entry.files[i];
                            let editable = entry.trashed_at.is_none();
                            #[cfg(windows)]
                            let ocr = |ui: &mut Ui| {
                                if ocr_supported(&file.name) {
                                    if let Some(mode) = ocr_controls(
                                        ui,
                                        app.recognition.result(entry.id, i),
                                        editable,
                                    ) {
                                        retry = Some((entry.id, i, mode));
                                    }
                                }
                            };
                            #[cfg(not(windows))]
                            let ocr = |_: &mut Ui| {};
                            let result = if inline && is_image(&file.name) {
                                attachment::illustration(
                                    ui,
                                    file,
                                    &mut images,
                                    editable,
                                    colors,
                                    ocr,
                                )
                            } else {
                                attachment::show(ui, file, &mut images, editable, colors, ocr)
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
                                edit_title = note_syntax::title(ui, &entry.snippet_title, can_edit);
                                note_syntax::card(ui).show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    language_change =
                                        note_syntax::tools(ui, &entry.body, language, can_edit);
                                    note_syntax::code(ui, &entry.body, language, true);
                                });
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
                                    app.index.checkboxes(entry.id).iter().collect::<Vec<_>>()
                                };
                                if let Some(&main) = tasks
                                    .first()
                                    .filter(|_| task_model::primary(&entry.body, &entry.tags))
                                {
                                    description = task_view::description(&entry.body, main);
                                    match task_view::heading(
                                        ui,
                                        main,
                                        can_edit && !app.filter.hidden(),
                                    ) {
                                        Some(task_view::Action::Toggle) => {
                                            toggle_task = Some(main.clone())
                                        }
                                        Some(task_view::Action::Update(draft)) => {
                                            task_update = Some((main.clone(), draft));
                                        }
                                        Some(task_view::Action::Edit) => {
                                            edit_task = Some(main.clone())
                                        }
                                        None => {}
                                    }
                                }
                                let (marker, used) = markdown::render_entry(
                                    ui,
                                    entry,
                                    description,
                                    &tasks,
                                    app.filter.hidden(),
                                    bindings,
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
                            ui.add_space(28.);
                        }
                        for i in 0..entry.files.len() {
                            if !illustrated.contains(&i) {
                                show_file(ui, i, false);
                            }
                        }
                        if app.links.has_links(target) || app.links.unresolved(target) {
                            ui.add_space((ui.available_height() - 108.).clamp(20., 90.));
                            links::related(ui, &app.links, target, 5);
                        }
                        if entry.trashed_at.is_none() && !app.edit_tags && app.selection.is_none() {
                            let space = vec2(
                                ui.available_width(),
                                (ui.available_height() - ui.spacing().item_spacing.y).max(36.),
                            );
                            end_click = ui
                                .allocate_response(space, Sense::click())
                                .on_hover_cursor(CursorIcon::Text)
                                .clicked();
                        }
                    });
                });
        });
    if let Some((task, draft)) = task_update {
        tasks::properties::save(app, ctx, &task, &draft);
        return;
    }
    if let Some(task) = edit_task {
        tasks::edit_task(app, ctx, task);
        return;
    }
    if let Some(language) = language_change {
        app.detail_tags = with_language(&App::editor_tags(entry), language);
        app.update_tags();
        return;
    }
    if can_edit && !app.modal_open() {
        if edit_title {
            app.begin_at(ctx, 0);
            app.focus = false;
            ctx.memory_mut(|m| m.request_focus(Id::new("edit-title")));
            return;
        }
        if end_click {
            let raw = app.raw_view;
            app.begin_at(ctx, entry.body.chars().count());
            app.live.direct &= !raw;
            return;
        }
        if let Some(offset) = fragments::clicked_offset(ctx, &entry.body[description..])
            .map(|n| entry.body[..description].chars().count() + n)
        {
            let raw = app.raw_view;
            app.begin_at(ctx, offset);
            app.live.direct &= !raw;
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

#[cfg(test)]
mod unified {
    use super::*;
    use crate::store::{Draft, Store};
    use stash::location::Location;

    fn reader(draft: Draft) -> anyhow::Result<(tempfile::TempDir, Context, App)> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        db.insert(&draft)?;
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, db, Location::new(dir.path())?);
        reader_entry(&mut app);
        Ok((dir, ctx, app))
    }

    // Exercise the standalone Markdown renderer directly. The notebook
    // normally excludes these entries, except when the shelf is hidden.
    fn reader_entry(app: &mut App) {
        app.navigate(Page::Detail);
        app.rows = app.db.lock().unwrap().search("", false, 10).unwrap();
    }

    fn frame(ctx: &Context, app: &mut App, events: Vec<Event>) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(820., 900.))),
                events,
                ..Default::default()
            },
            |ctx| {
                fragments::begin(app, ctx);
                if app.editing() {
                    compose(app, ctx);
                } else {
                    detail(app, ctx);
                }
                fragments::show(app, ctx);
            },
        )
    }

    fn click(ctx: &Context, app: &mut App, pos: Pos2) -> FullOutput {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(ctx, app, vec![Event::PointerMoved(pos), button(true)]);
        frame(ctx, app, vec![button(false)])
    }

    fn label(out: &FullOutput, text: &str) -> Pos2 {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t)
                    if t.galley.text() == text
                        || (text.len() > 2 && t.galley.text().ends_with(text)) =>
                {
                    Some(t.pos + t.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing label {text}"))
    }

    #[test]
    fn primary_task_and_children_keep_their_independent_markers() -> anyhow::Result<()> {
        let body = "- [ ] Сверить отчёт @due(2028-01-03T16:30) @repeat(mo,tu,we,th,fr) @p2\r\n\r\nОписание\r\n\r\n## Что проверить\r\n- [x] Настройки\r\n- [ ] Выгрузка @p3";
        let (_dir, ctx, mut app) = reader(Draft {
            body: body.into(),
            tags: vec!["tasks".into(), "работа".into()],
            ..Default::default()
        })?;
        frame(&ctx, &mut app, vec![]);
        let out = frame(&ctx, &mut app, vec![]);
        assert!(label(&out, "Сверить отчёт").y < label(&out, "По будням").y);
        assert!(label(&out, "Высокий приоритет").y < label(&out, "Описание").y);
        assert!(label(&out, "1 из 2").y < label(&out, "Выгрузка").y);
        assert!(label(&out, "#tasks").y > 795.);
        let child = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.stroke.color == tasks::priority_color(3, &palette(&ctx))
                        && r.rect.size() == Vec2::splat(16.) =>
                {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .expect("child checkbox");
        click(&ctx, &mut app, child);
        reader_entry(&mut app);
        assert_eq!(
            app.rows[0].body,
            body.replace("[ ] Выгрузка", "[x] Выгрузка")
        );
        let out = frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, label(&out, "По будням"));
        assert!(TaskView::properties_open(&ctx) && !app.tasks.editing());
        let menu = frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, label(&menu, "Без повтора"));
        assert!(!TaskView::properties_open(&ctx));
        reader_entry(&mut app);
        assert!(app.primary_task(&app.rows[0]).unwrap().repeat.is_none());
        assert!(app.rows[0]
            .body
            .ends_with("- [x] Настройки\r\n- [x] Выгрузка @p3"));
        Ok(())
    }

    #[test]
    fn snippet_card_copies_exact_source_and_opens_its_title_separately() -> anyhow::Result<()> {
        let body = "  # hello\nprint(123)\n\n";
        let (_dir, ctx, mut app) = reader(Draft {
            body: body.into(),
            snippet_title: "Результат".into(),
            tags: vec!["snippets/python".into()],
            ..Default::default()
        })?;
        frame(&ctx, &mut app, vec![]);
        let out = frame(&ctx, &mut app, vec![]);
        assert!(label(&out, "Результат").y < label(&out, "Python").y);
        assert!(label(&out, "1").y < label(&out, "2").y);
        assert!(!out.shapes.iter().any(|s| matches!(
            &s.shape,
            Shape::Text(t) if t.galley.text().contains("Копировать код")
        )));
        let copied = click(&ctx, &mut app, label(&out, icon::COPY));
        assert!(copied
            .platform_output
            .commands
            .contains(&OutputCommand::CopyText(body.into())));
        click(&ctx, &mut app, label(&out, "Результат"));
        assert!(app.editing());
        assert!(ctx.memory(|m| m.has_focus(Id::new("edit-title"))));
        Ok(())
    }

    #[test]
    fn click_inside_task_description_maps_cyrillic_to_the_full_source() -> anyhow::Result<()> {
        let head = "- [ ] Провести созвон @due(2028-01-03T16:30) @p2";
        let body = format!("{head}\r\n\r\nОписание встречи\r\n\r\n- [ ] Подготовка @p3");
        let (_dir, ctx, mut app) = reader(Draft {
            body: body.clone(),
            tags: vec!["tasks".into()],
            ..Default::default()
        })?;
        frame(&ctx, &mut app, vec![]);
        let out = frame(&ctx, &mut app, vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "Описание встречи" => {
                    let x = t.galley.rows[0].glyphs[8].pos.x;
                    Some(t.pos + vec2(x + 0.1, 10.))
                }
                _ => None,
            })
            .unwrap();
        click(&ctx, &mut app, pos);
        assert!(app.editing());
        let edit = frame(&ctx, &mut app, vec![Event::Text("!".into())]);
        assert_eq!(
            label(&out, "Провести созвон"),
            label(&edit, "Провести созвон")
        );
        let expected = body.replace("Описание", "Описание!");
        assert_eq!(app.active_draft().body, expected);
        app.leave_editor(&ctx);
        assert!(!app.editing());
        reader_entry(&mut app);
        assert_eq!(app.rows[0].body, expected);
        Ok(())
    }

    #[test]
    fn pasting_into_a_legacy_task_keeps_title_until_the_tag_is_removed() -> anyhow::Result<()> {
        let head = "- [ ] Проверка @due(2028-01-03T16:30) @p3";
        let (_dir, ctx, mut app) = reader(Draft {
            body: head.into(),
            ..Default::default()
        })?;
        app.append_at_end(&ctx);
        frame(&ctx, &mut app, vec![Event::Paste("Готово".into())]);
        assert_eq!(app.active_draft().body, format!("{head}\n\nГотово"));
        app.leave_editor(&ctx);
        reader_entry(&mut app);
        assert_eq!(app.rows[0].body, format!("{head}\n\nГотово"));
        assert!(app.primary_task(&app.rows[0]).is_some());
        app.append_at_end(&ctx);
        app.edit.as_mut().unwrap().tags.clear();
        app.draft_changed();
        app.leave_editor(&ctx);
        assert_eq!(app.rows[0].body, "Проверка\n\nГотово");
        assert!(app.primary_task(&app.rows[0]).is_none());
        Ok(())
    }

    #[test]
    fn related_record_title_is_next_to_its_icon() -> anyhow::Result<()> {
        let (_dir, ctx, mut app) = reader(Draft {
            body: "Родительская заметка".into(),
            ..Default::default()
        })?;
        let source = app.rows[0].id;
        let target = app.db.lock().unwrap().insert(&Draft {
            body: "print(42)".into(),
            snippet_title: "Пример".into(),
            tags: vec!["snippets/python".into()],
            ..Default::default()
        })?;
        app.db
            .lock()
            .unwrap()
            .set_link(Target::Note(source), Target::Snippet(target), true)?;
        app.changed();
        app.selected = app.rows.iter().position(|e| e.id == source).unwrap();
        frame(&ctx, &mut app, vec![]);
        let out = frame(&ctx, &mut app, vec![]);
        assert!((label(&out, "Пример").x - label(&out, icon::CODE).x).abs() < 110.);
        Ok(())
    }

    #[test]
    fn language_selector_retags_in_place_without_changing_text() -> anyhow::Result<()> {
        let (_dir, ctx, mut app) = reader(Draft {
            body: "print(123)".into(),
            snippet_title: "Вывод".into(),
            tags: vec!["snippets/python".into(), "работа".into()],
            ..Default::default()
        })?;
        let before = app.rows[0].clone();
        frame(&ctx, &mut app, vec![]);
        let out = frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, label(&out, "Python"));
        let out = frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, label(&out, "JavaScript"));
        let after = &app.rows[0];
        assert_eq!(after.id, before.id);
        assert_eq!(after.syntax.as_deref(), Some("js"));
        assert_eq!(after.snippet_title, before.snippet_title);
        assert_eq!(after.body, before.body);
        assert!(after.tags.iter().any(|tag| tag == "работа"));
        Ok(())
    }
}
