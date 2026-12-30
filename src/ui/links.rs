//! Local links never leave Stash. Each viewport shares the same immutable
//! library snapshot. Apply a click after painting to avoid invalidating rows.
use super::*;
use stash::store::links::{Anchor, Item, Links, Target};
use std::sync::Arc;

pub(crate) fn install(ctx: &Context, value: Arc<Links>) {
    ctx.data_mut(|d| d.insert_temp(Id::new("library-links"), value));
}

pub(super) fn catalog(ctx: &Context) -> Arc<Links> {
    ctx.data(|d| d.get_temp(Id::new("library-links")))
        .unwrap_or_default()
}

pub(super) fn kind(t: Target) -> (&'static str, &'static str) {
    match t {
        Target::Note(_) => (icon::NOTE, "Заметка"),
        Target::Snippet(_) => (icon::CODE_BLOCK, "Сниппет"),
        Target::Task(..) => (icon::CHECK_SQUARE, "Задача"),
        Target::File(..) => (icon::FILE, "Файл"),
    }
}

#[derive(Clone)]
enum Request {
    Tag(String),
    Follow(Option<Target>, Target, Anchor),
    Show(Target),
    Create(Option<Target>, String),
    Back,
    Forward,
}

fn request(ctx: &Context, value: Request) {
    ctx.data_mut(|d| d.insert_temp(Id::new("open-link"), Some(value)));
    ctx.request_repaint();
}

pub(super) fn show(ctx: &Context, target: Target) {
    request(ctx, Request::Show(target));
}

pub(super) fn tag(response: Response, name: &str) {
    if response.clicked() {
        request(&response.ctx, Request::Tag(name.into()));
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Показать всё с этим тегом");
}

pub(super) fn inline(response: Response, label: &str) {
    inline_from(response, label, None);
}

fn inline_from(response: Response, label: &str, source: Option<Target>) {
    let ctx = response.ctx.clone();
    let index = catalog(&ctx);
    if let Some((item, anchor)) = index.destination(label) {
        if response.clicked() {
            request(&ctx, Request::Follow(source, item.target, anchor));
        }
        preview(response, &index, item);
    } else if index.can_create(label) {
        if response.clicked() {
            request(&ctx, Request::Create(source, label.trim().to_owned()));
        }
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("Создать заметку «{label}»"));
    } else {
        response.on_hover_text("Объект не найден или название неоднозначно. Выберите ссылку из подсказок при редактировании.");
    }
}

fn preview(response: Response, index: &Links, item: &Item) {
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.set_max_width(340.);
            let c = palette(ui.ctx());
            let (glyph, ty) = kind(item.target);
            ui.label(small(format!("{glyph}  {ty}")).color(c.accent));
            ui.label(bold(&item.label, 15.));
            if let Some(text) = index
                .preview(item.target)
                .filter(|v| v.trim() != item.title)
            {
                let text = if let Target::Snippet(_) = item.target {
                    RichText::new(text).font(fonts::code(ui.ctx(), 13.))
                } else {
                    RichText::new(text).size(14.)
                };
                ui.label(text);
            }
            if !matches!(item.target, Target::File(..)) {
                ui.label(small(&item.context).color(c.muted));
            }
        });
}

fn tooltip(item: &Item) -> String {
    format!("{} · {}\n{}", kind(item.target).1, item.label, item.context)
        .trim_end()
        .to_owned()
}

pub(super) fn trail(app: &App, ctx: &Context) {
    use crate::app::Origin;
    let Some(last) = app
        .trail
        .last()
        .or_else(|| app.future.last())
        .filter(|_| app.page != Page::Compose || app.editing())
    else {
        return;
    };
    let label = match last {
        Origin::Tag(q, _) | Origin::Search(q) | Origin::Item(_, q) | Origin::Place(_, q, _) => q,
    };
    let c = palette(ctx);
    TopBottomPanel::top("link-trail")
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(12, 3)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let can_back = !app.trail.is_empty();
                let back = can_back
                    && compact_button(ui, format!("{}  Назад", icon::ARROW_LEFT))
                        .on_hover_text("Alt+←")
                        .clicked();
                if !app.future.is_empty()
                    && compact_button(ui, "Вперёд  →")
                        .on_hover_text("Alt+→")
                        .clicked()
                {
                    request(ctx, Request::Forward);
                }
                let title = ui
                    .add(
                        Label::new(small(label).color(c.muted))
                            .truncate()
                            .sense(Sense::click()),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(label);
                if back || title.clicked() {
                    request(
                        ctx,
                        if can_back {
                            Request::Back
                        } else {
                            Request::Forward
                        },
                    );
                }
            });
        });
}

// Use the same small related-object rows below a note, on a task or in a
// file preview. Never inject titles, links or metadata into a code selection.
pub(super) fn related(ui: &mut Ui, index: &Links, source: Target, limit: usize) {
    let missing = index.missing(source);
    if !missing.is_empty() {
        ui.add_space(5.);
        let c = palette(ui.ctx());
        ui.label(bold(format!("Неразрешённые ссылки  ·  {}", missing.len()), 13.).color(c.muted));
        for label in missing.iter().take(limit) {
            let row = ui.add(
                Label::new(RichText::new(format!("[[{label}]]")).color(c.accent))
                    .truncate()
                    .sense(Sense::click()),
            );
            inline_from(row, label, Some(source));
        }
        if missing.len() > limit && compact_button(ui, "Все ссылки").clicked() {
            show(ui.ctx(), source);
        }
    }
    let mut incoming = index.backlinks(source);
    if let Target::Task(id, _) = source {
        incoming.retain(
            |i| !matches!(i.target,Target::Note(note) if index.task_parents(id).contains(&note)),
        );
    }
    let mut outgoing = index.outgoing(source);
    // The title and description already render wiki links in place.
    if matches!(source, Target::Note(_) | Target::Task(..)) {
        outgoing.retain(|i| index.manual(source, i.target));
    }
    let c = palette(ui.ctx());
    for (heading, items) in [
        ("Обратные ссылки", incoming),
        ("Связанные записи", outgoing),
    ] {
        if items.is_empty() {
            continue;
        }
        ui.add_space(6.);
        ui.horizontal(|ui| {
            ui.label(bold(heading, 15.).color(c.muted));
            if items.len() > 1 {
                ui.label(small(items.len().to_string()).color(c.muted));
            }
            if items.len() > limit && compact_button(ui, "Все").clicked() {
                show(ui.ctx(), source);
            }
        });
        for item in items.into_iter().take(limit) {
            let row = ui.horizontal(|ui| {
                let (glyph, color) = match item.target {
                    Target::Task(..) => (icon::CIRCLE, c.accent),
                    Target::Snippet(_) => (icon::CODE, tasks::priority_color(3, &c)),
                    other => (kind(other).0, c.muted),
                };
                ui.set_height(30.);
                ui.label(RichText::new(glyph).size(19.).color(color));
                let title = Label::new(RichText::new(&item.label).size(16.).color(c.ink))
                    .selectable(false)
                    .truncate();
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - 26.).max(1.));
                    ui.add(title);
                });
                ui.label(RichText::new(icon::ARROW_UP_RIGHT).size(16.).color(c.muted));
            });
            if row
                .response
                .interact(Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(tooltip(item))
                .clicked()
            {
                request(
                    ui.ctx(),
                    Request::Follow(
                        Some(source),
                        item.target,
                        index
                            .source_line(source, item.target)
                            .map_or(Anchor::Top, Anchor::Line),
                    ),
                );
            }
            if let Some(sentence) = index
                .excerpt(item.target, source)
                .filter(|_| heading == "Обратные ссылки")
            {
                ui.add(Label::new(small(sentence).color(c.muted)).truncate())
                    .on_hover_text(sentence);
            }
        }
        ui.add_space(4.);
    }
}

fn link_row(ui: &mut Ui, item: &Item) -> bool {
    let c = palette(ui.ctx());
    let (glyph, name) = kind(item.target);
    let (area, r) = ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::click());
    if ui.is_rect_visible(area) {
        let p = ui.painter();
        if r.hovered() || r.has_focus() {
            p.rect_filled(area, 6, c.hover);
        }
        p.text(
            area.left_center() + vec2(12., 0.),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(16.),
            c.accent,
        );
        let mut line = area;
        line.min.x += 28.;
        if area.width() > 265. {
            p.text(
                area.right_center() - vec2(5., 0.),
                Align2::RIGHT_CENTER,
                name,
                FontId::proportional(12.),
                c.muted,
            );
            line.max.x -= 80.;
        }
        list::line(p, line, &item.label, FontId::proportional(14.), c.accent);
    }
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tooltip(item))
        .clicked()
}

pub(crate) struct Dialog {
    source: Target,
    adding: bool,
    query: String,
    focus: bool,
}

impl Dialog {
    fn new(index: &Links, source: Target) -> Self {
        let adding = !index.has_links(source) && !index.unresolved(source);
        Self {
            source,
            adding,
            query: String::new(),
            focus: true,
        }
    }
}

enum Action {
    Open(Target),
    Set(Target, bool),
    Copy,
}

fn dialog(ui: &mut Ui, d: &mut Dialog, index: &Links, source: &Item) -> (Option<Action>, bool) {
    let mut action = None;
    let c = palette(ui.ctx());
    ui.set_width((ui.ctx().screen_rect().width() - 72.).clamp(290., 500.));
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(bold("Связи", 21.).color(c.ink));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = tool(ui, icon::X, "Закрыть", c.muted).clicked();
            if tool(
                ui,
                icon::COPY,
                "Скопировать ссылку в формате [[…]]",
                c.muted,
            )
            .clicked()
            {
                action = Some(Action::Copy);
            }
        });
    });
    let (glyph, name) = kind(source.target);
    ui.add(
        Label::new(small(format!("{glyph}  {name}  ·  {}", source.label)).color(c.muted))
            .truncate(),
    )
    .on_hover_text(&source.label);
    ui.add_space(4.);
    ui.horizontal(|ui| {
        if tab_button(ui, "Все связи", !d.adding).clicked() {
            d.adding = false;
        }
        if tab_button(ui, &format!("{}  Связать", icon::PLUS), d.adding).clicked() {
            d.adding = true;
            d.focus = true;
        }
    });
    ui.separator();
    let mut enter = false;
    let mut changed = false;
    if d.adding {
        let input = ui.add(
            TextEdit::singleline(&mut d.query)
                .desired_width(f32::INFINITY)
                .hint_text("Найти заметку, задачу, сниппет или файл"),
        );
        changed = input.changed();
        if std::mem::take(&mut d.focus) {
            input.request_focus();
        }
        enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    }
    let height = (ui.ctx().screen_rect().height() - 248.).clamp(105., 300.);
    let incoming = index.backlinks(d.source);
    let outgoing = index.outgoing(d.source);
    let area = ScrollArea::vertical()
        .id_salt(("links", d.source, d.adding))
        .max_height(height)
        .auto_shrink([false, false]);
    if d.adding {
        let q = d.query.trim().to_lowercase();
        let omitted: std::collections::HashSet<_> = outgoing.iter().map(|i| i.target).collect();
        let hits: Vec<_> = index
            .items()
            .iter()
            .filter(|i| {
                i.target != d.source
                    && !omitted.contains(&i.target)
                    && (q.is_empty()
                        || i.label.to_lowercase().contains(&q)
                        || i.context.to_lowercase().contains(&q))
            })
            .collect();
        if let Some(first) = hits.first().filter(|_| enter) {
            action = Some(Action::Set(first.target, true));
        }
        if hits.is_empty() {
            ui.label(small("Нет подходящих объектов").color(c.muted));
        }
        let area = if changed {
            area.vertical_scroll_offset(0.)
        } else {
            area
        };
        area.show_rows(ui, 25., hits.len(), |ui, range| {
            for i in range {
                if link_row(ui, hits[i]) {
                    action = Some(Action::Set(hits[i].target, true));
                }
            }
        });
    } else {
        area.show(ui, |ui| {
            if index.unresolved(d.source) {
                ui.label(bold("Неразрешённые ссылки", 14.));
                for label in index.missing(d.source) {
                    let r = ui.add(
                        Label::new(RichText::new(format!("[[{label}]]")).color(c.accent))
                            .truncate()
                            .sense(Sense::click()),
                    );
                    inline_from(r, label, Some(d.source));
                }
            } else if incoming.is_empty() && outgoing.is_empty() {
                ui.label(small("Связей пока нет").color(c.muted));
            }
            for (heading, items, from) in [
                ("Обратные ссылки", incoming, false),
                ("Ссылки", outgoing, true),
            ] {
                if items.is_empty() {
                    continue;
                }
                ui.add_space(6.);
                ui.label(bold(format!("{heading}  ·  {}", items.len()), 14.));
                for item in items {
                    ui.horizontal(|ui| {
                        if from
                            && index.manual(d.source, item.target)
                            && small_tool(ui, icon::X, "Убрать добавленную вручную связь", c.muted)
                                .clicked()
                        {
                            action = Some(Action::Set(item.target, false));
                        }
                        if link_row(ui, item) {
                            action = Some(Action::Open(item.target));
                        }
                    });
                }
            }
        });
    }
    (action, close)
}

pub(super) fn process(app: &mut App, ctx: &Context) {
    let next = ctx.data_mut(|d| {
        d.remove_temp::<Option<Request>>(Id::new("open-link"))
            .flatten()
    });
    if app.editing()
        || app.edit_tags
        || app.tasks.editing()
        || app.confirm.is_some()
        || app.moving()
    {
        return;
    }
    match next {
        Some(Request::Create(source, label)) => {
            app.link_dialog = None;
            app.create_linked_note(source, &label);
        }
        Some(Request::Back) => app.previous_link(),
        Some(Request::Forward) => app.next_link(),
        Some(Request::Tag(query)) => app.tag_clicked(ctx, query),
        Some(Request::Follow(source, t, anchor)) => {
            app.link_dialog = None;
            if source.is_some() {
                app.follow_link(source, t);
            } else {
                app.open_target(t);
            }
            match anchor {
                Anchor::Top => {}
                Anchor::Line(n) => app.file_browser.jump_to_line(n),
                Anchor::Heading(h) => {
                    app.raw_view = false;
                    ctx.data_mut(|d| d.insert_temp(Id::new("jump-heading"), h));
                }
            }
        }
        Some(Request::Show(source)) => {
            app.viewer = None;
            app.link_dialog = Some(Dialog::new(&app.links, source));
        }
        None => {}
    }
    let Some(mut d) = app.link_dialog.take() else {
        return;
    };
    let Some(item) = app.links.get(d.source) else {
        return;
    };
    let response = Modal::new(Id::new("link-dialog"))
        .frame(border(palette(ctx)).corner_radius(16).inner_margin(18))
        .show(ctx, |ui| dialog(ui, &mut d, &app.links, item));
    if response.should_close() || response.inner.1 {
        return;
    }
    match response.inner.0 {
        Some(Action::Open(t)) => {
            let line = app.links.source_line(d.source, t);
            app.follow_link(Some(d.source), t);
            if let Some(line) = line {
                app.file_browser.jump_to_line(line);
            }
        }
        Some(Action::Copy) => {
            ctx.copy_text(format!("[[{}]]", item.label));
            app.say("Ссылка скопирована");
        }
        Some(Action::Set(t, active)) => {
            let result = app.db.lock().unwrap().set_link(d.source, t, active);
            match result {
                Ok(()) => {
                    app.reload_catalog();
                    d.adding = false;
                    d.query.clear();
                }
                Err(err) => app.error(err),
            }
            app.link_dialog = Some(d);
        }
        None => app.link_dialog = Some(d),
    }
}

pub(super) fn parts(title: &str, mut emit: impl FnMut(&str, Option<&str>)) {
    let mut from = 0;
    for (span, label) in stash::store::links::spans(title) {
        if span.start > from {
            emit(&title[from..span.start], None);
        }
        from = span.end;
        let display = title[span.start + 2..span.end - 2]
            .split_once('|')
            .map_or(label, |(_, alias)| alias);
        emit(display, Some(label));
    }
    if from < title.len() {
        emit(&title[from..], None);
    }
}

pub(super) fn task_summary(title: &str) -> String {
    let mut text = String::new();
    parts(title, |s, _| text.push_str(s));
    text
}

fn task_text(
    title: &str,
    font: FontId,
    done: bool,
    c: Palette,
) -> (text::LayoutJob, Vec<Option<String>>) {
    let mut job = text::LayoutJob::default();
    let mut names = Vec::new();
    parts(title, |s, name| {
        let color = if name.is_some() {
            c.accent
        } else if done {
            c.muted
        } else {
            c.ink
        };
        names.push(name.map(str::to_owned));
        job.append(
            s,
            0.,
            TextFormat {
                font_id: font.clone(),
                color,
                underline: if name.is_some() {
                    Stroke::new(1_f32, c.accent)
                } else {
                    Stroke::NONE
                },
                strikethrough: if done {
                    Stroke::new(1_f32, c.muted)
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
    });
    (job, names)
}

pub(super) fn task_heading(ui: &mut Ui, task: &crate::store::tasks::Task, c: Palette) -> bool {
    let title = if task.title.is_empty() {
        "Без названия"
    } else {
        &task.title
    };
    let (mut job, names) = task_text(title, fonts::note(ui.ctx(), 33., true), task.done, c);
    job.wrap.max_width = ui.available_width().max(1.);
    let galley = ui.painter().layout_job(job);
    let (area, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    let target = Target::Task(task.entry_id, task.marker);
    paint_task(ui, area, galley, &names, target, c);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Изменить задачу")
        .clicked()
}

pub(super) fn task_title(
    ui: &Ui,
    area: Rect,
    title: &str,
    source: Target,
    done: bool,
    c: Palette,
) -> f32 {
    let (mut job, names) = task_text(title, FontId::proportional(14.5), done, c);
    job.wrap.max_width = area.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let width = galley.size().x;
    paint_task(ui, area, galley, &names, source, c);
    width
}

fn paint_task(
    ui: &Ui,
    area: Rect,
    galley: Arc<Galley>,
    names: &[Option<String>],
    source: Target,
    c: Palette,
) {
    let pos = pos2(area.left(), area.center().y - galley.size().y / 2.);
    for (line, row) in galley.rows.iter().enumerate() {
        for run in row
            .glyphs
            .chunk_by(|a, b| a.section_index == b.section_index)
        {
            let i = run[0].section_index as usize;
            if let Some(Some(label)) = names.get(i) {
                let rect = Rect::from_x_y_ranges(
                    (pos.x + run[0].pos.x)..=(pos.x + run.last().unwrap().max_x()),
                    if galley.rows.len() == 1 {
                        area.y_range()
                    } else {
                        row.rect.translate(pos.to_vec2()).y_range()
                    },
                );
                let response = ui.interact(
                    rect,
                    ui.id().with(("task-link", source, i, line)),
                    Sense::click(),
                );
                inline_from(response, label, Some(source));
            }
        }
    }
    ui.painter().galley(pos, galley, c.ink);
}
