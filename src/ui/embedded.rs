//! An embedded row follows a task by ID, including across renames. The
//! private Markdown token occupies one undoable line in the text editor.
use super::*;
use crate::store::{embedded as model, links::Target, Draft};
use eframe::egui::text::{CCursor, CCursorRange};
use std::ops::Range;

#[derive(Clone, Copy)]
enum Request {
    Convert,
    Insert(Option<i64>),
    Toggle(i64),
    Open(i64),
}

#[derive(Default)]
pub(crate) struct Insert {
    parent: Option<i64>,
    query: String,
    focus: bool,
}

fn request(ctx: &Context, r: Request) {
    ctx.data_mut(|d| d.insert_temp(Id::new("task-block-action"), Some(r)));
    ctx.request_repaint();
}

pub(crate) fn convert(ctx: &Context) {
    request(ctx, Request::Convert);
}

pub(super) fn button(ui: &mut Ui, parent: Option<i64>) {
    if tool(
        ui,
        icon::CHECK_CIRCLE,
        "Вставить задачу · Ctrl+Shift+T для текущей строки",
        palette(ui.ctx()).muted,
    )
    .clicked()
    {
        request(ui.ctx(), Request::Insert(parent));
    }
}

pub(super) fn begin(app: &mut App, ctx: &Context) {
    let jump = app
        .jump_task
        .take()
        .filter(|(parent, _)| {
            matches!(app.page, Page::List | Page::Detail)
                && app
                    .rows
                    .get(app.selected)
                    .is_some_and(|entry| entry.id == *parent)
        })
        .map(|(_, task)| task);
    ctx.data_mut(|d| d.insert_temp(Id::new("task-anchor"), jump));
}

pub(super) fn paint(ui: &mut Ui, rect: Rect, id: i64, key: Id, read_only: bool) {
    if ui
        .ctx()
        .data(|d| d.get_temp::<Option<i64>>(Id::new("task-anchor")).flatten())
        == Some(id)
    {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    if !ui.is_rect_visible(rect) || rect.width() < 36. {
        return;
    }
    let c = palette(ui.ctx());
    let index = links::catalog(ui.ctx());
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let Some(block) = index.task_block(id) else {
        list::line(
            &p,
            rect,
            "Задача недоступна",
            FontId::proportional(14.),
            c.muted,
        );
        return;
    };
    let Some(item) = index.get(Target::Task(id, block.marker)) else {
        return;
    };
    let center = rect.left_center() + vec2(14., 0.);
    let sense = if read_only {
        Sense::hover()
    } else {
        Sense::click()
    };
    let check = ui.interact(
        Rect::from_center_size(center, Vec2::splat(25.)),
        key.with("done"),
        sense,
    );
    let mut label = rect;
    label.min.x += 30.;
    let open = ui.interact(label, key.with("open"), sense);
    if !read_only {
        if open.hovered() || check.hovered() {
            p.rect_filled(rect, 7, c.pale);
        }
        if check
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(if block.done {
                "Вернуть в работу"
            } else {
                "Выполнить задачу"
            })
            .clicked()
        {
            request(ui.ctx(), Request::Toggle(id));
        } else if open
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Открыть в планировщике")
            .clicked()
        {
            request(ui.ctx(), Request::Open(id));
        }
    }
    if block.done {
        p.circle_filled(center, 9., c.accent);
        controls::glyph(&p, center, icon::CHECK, 14., c.panel);
    } else {
        p.circle_stroke(center, 8., Stroke::new(1.6_f32, c.accent));
    }
    if let Some(date) = block.date.filter(|_| rect.width() > 260. && !block.done) {
        let today = chrono::Local::now().date_naive();
        let mut when = task_date::label(Some(date), today);
        if let Some(t) = block.time {
            when.push_str(&format!("  {}", t.format("%H:%M")));
        }
        let date_rect = p.text(
            rect.right_center() - vec2(5., 0.),
            Align2::RIGHT_CENTER,
            when,
            FontId::proportional(13.),
            if date < today { c.red } else { c.accent },
        );
        label.max.x = date_rect.left() - 10.;
    }
    if label.is_positive() {
        let title = links::task_summary(&item.title);
        list::line(
            &p,
            label,
            &title,
            FontId::proportional(16.),
            if block.done { c.muted } else { c.ink },
        );
        if block.done {
            let width = p
                .layout_no_wrap(title, FontId::proportional(16.), c.muted)
                .size()
                .x
                .min(label.width());
            p.line_segment(
                [label.left_center(), label.left_center() + vec2(width, 0.)],
                Stroke::new(1_f32, c.muted),
            );
        }
    }
}

fn line(ctx: &Context, app: &mut App) -> (Id, Range<usize>) {
    let id = Id::new(if app.editing() { "edit-body" } else { "draft" });
    let text = &app.active_draft().body;
    let offset = TextEdit::load_state(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .map_or(text.len(), |r| {
            text.byte_index_from_char_index(r.primary.index)
        });
    let start = text[..offset].rfind('\n').map_or(0, |n| n + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |n| n + offset);
    (id, start..end)
}

fn insert(
    app: &mut App,
    ctx: &Context,
    existing: Option<i64>,
    title: &str,
    replace: bool,
) -> anyhow::Result<()> {
    use anyhow::ensure;
    ensure!(
        app.page == Page::Compose && !app.importing(),
        "Откройте редактор заметки"
    );
    let (field, mut range) = line(ctx, app);
    let tags = crate::app::parse_tags(app.edit.as_ref().map_or(&app.draft_tags, |e| &e.tags));
    let body = &app.active_draft().body;
    ensure!(
        stash::snippets::language(body, &tags).is_none()
            && !crate::store::tasks::primary(body, &tags),
        "Вставить задачу можно в обычную заметку"
    );
    let blocks = model::blocks(body);
    if let Some(task) = existing {
        ensure!(
            !blocks.iter().any(|(_, id)| *id == task),
            "Задача уже есть в этой заметке"
        );
    }
    let before = if !replace && !body[range.clone()].trim().is_empty() {
        range.start = range.end;
        "\n\n"
    } else {
        ""
    };
    ensure!(
        !replace || !blocks.iter().any(|(r, _)| r.start == range.start),
        "На этой строке уже есть задача"
    );
    ensure!(
        !replace || !body[range.clone()].contains("stash-file:"),
        "Выберите строку с текстом"
    );
    let after = if range.end == body.len() { "\n" } else { "" };
    let marker = model::marker(existing.unwrap_or(1));
    let mut preview = body.clone();
    preview.replace_range(range.clone(), &format!("{before}{marker}{after}"));
    ensure!(
        model::blocks(&preview)
            .iter()
            .any(|(r, _)| r.start == range.start + before.len()),
        "Вставьте задачу отдельной строкой вне блока кода"
    );
    let task = if let Some(id) = existing {
        ensure!(app.links.task_block(id).is_some(), "Задача недоступна");
        id
    } else {
        let text = title.trim();
        ensure!(!text.is_empty(), "Введите название задачи");
        let body = task_input::prepare(
            &format!("- [ ] {text}"),
            None,
            false,
            chrono::Local::now().naive_local(),
        );
        ensure!(
            stash::snippets::language(&body, &[]).is_none(),
            "Задача не может быть сниппетом"
        );
        let id = app.db.lock().unwrap().insert(&Draft {
            body,
            tags: vec!["tasks".into()],
            ..Default::default()
        })?;
        app.reload_catalog();
        id
    };
    let body = &mut app.active_draft().body;
    let value = format!("{before}{}{after}", model::marker(task));
    let caret = body[..range.start].chars().count() + value.chars().count();
    body.replace_range(range, &value);
    let mut state = TextEdit::load_state(ctx, field).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
    state.store(ctx, field);
    ctx.memory_mut(|m| m.request_focus(field));
    app.draft_changed();
    ctx.request_repaint();
    Ok(())
}

fn convert_line(app: &mut App, ctx: &Context) -> anyhow::Result<()> {
    if app.page != Page::Compose {
        return Ok(());
    }
    let (_, range) = line(ctx, app);
    let text = app.active_draft().body[range].trim();
    let title = ["- [ ] ", "- ", "* ", "+ "]
        .into_iter()
        .find_map(|s| text.strip_prefix(s))
        .unwrap_or(text)
        .trim()
        .to_owned();
    if title.is_empty() {
        app.task_insert = Some(Insert {
            focus: true,
            ..Default::default()
        });
        Ok(())
    } else {
        insert(app, ctx, None, &title, true)
    }
}

pub(super) fn process(app: &mut App, ctx: &Context) {
    let action = ctx.data_mut(|d| {
        d.remove_temp::<Option<Request>>(Id::new("task-block-action"))
            .flatten()
    });
    if let Some(action) = action.filter(|_| !app.modal_open() && !app.moving()) {
        match action {
            Request::Insert(parent) => {
                app.task_insert = Some(Insert {
                    parent,
                    focus: true,
                    ..Default::default()
                })
            }
            Request::Convert => {
                if let Err(err) = convert_line(app, ctx) {
                    app.error(err);
                }
            }
            Request::Open(id) | Request::Toggle(id) => {
                if app.page == Page::Compose {
                    app.leave_editor(ctx);
                }
                if app.page == Page::Compose {
                    return;
                }
                if let Some(task) = app.tasks.first_for_entry(id).cloned() {
                    if matches!(action, Request::Open(_)) {
                        app.open_target(Target::Task(id, task.marker));
                    } else {
                        app.toggle_task(&task);
                    }
                }
            }
        }
    }
    let Some(mut dialog) = app.task_insert.take() else {
        return;
    };
    let mut existing = None;
    let mut create = false;
    let response = Modal::new(Id::new("insert-task")).show(ctx, |ui| {
        ui.set_width(410.);
        ui.heading("Задача в заметке");
        let search = ui.add(
            TextEdit::singleline(&mut dialog.query)
                .desired_width(f32::INFINITY)
                .hint_text("Новая задача или поиск существующей"),
        );
        if std::mem::take(&mut dialog.focus) {
            search.request_focus();
        }
        let q = dialog.query.trim().to_lowercase();
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let can_create = dialog.parent.is_some() || !q.is_empty();
        create = ui
            .add_enabled(
                can_create,
                Button::new(format!("{}  Создать задачу", icon::PLUS)),
            )
            .clicked()
            || (enter && can_create);
        ui.separator();
        ScrollArea::vertical().max_height(280.).show(ui, |ui| {
            let mut found = false;
            for task in app
                .tasks
                .items()
                .iter()
                .filter(|t| {
                    !t.done
                        && app
                            .links
                            .task_block(t.entry_id)
                            .is_some_and(|block| block.marker == t.marker)
                        && (q.is_empty() || t.title.to_lowercase().contains(&q))
                })
                .take(60)
            {
                found = true;
                if ui
                    .add(
                        Button::new(format!("{}   {}", icon::CIRCLE, task.title))
                            .frame(false)
                            .truncate(),
                    )
                    .clicked()
                {
                    existing = Some(task.entry_id);
                }
            }
            if !found {
                ui.label(small("Нет подходящих активных задач"));
            }
        });
    });
    if create || existing.is_some() {
        let result = if let Some(note) = dialog.parent {
            if let Some(task) = existing {
                let r = app.db.lock().unwrap().embed_task(note, task);
                if r.is_ok() {
                    app.changed();
                    app.jump_task = Some((note, task));
                }
                r
            } else {
                let title = app
                    .links
                    .get(Target::Note(note))
                    .map_or("Заметка", |n| n.title.as_str());
                app.quick.open_linked_task(note, title, dialog.query.trim());
                Ok(())
            }
        } else {
            insert(app, ctx, existing, &dialog.query, false)
        };
        if let Err(e) = result {
            app.error(e);
        }
        ctx.request_repaint();
    } else if !response.should_close() {
        app.task_insert = Some(dialog);
    }
}
