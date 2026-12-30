//! Shared tag snapshot. The task planner, not note Markdown, determines
//! which checkboxes are scheduled and which tags a linked task inherits.
use super::*;
use crate::store::{
    is_image,
    links::Target,
    tasks::{self as checklist, Task},
    Attachment, Filter, Store,
};
use chrono::{Local, NaiveDate};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct Overview {
    path: String,
    search: String,
    tab: Option<Section>,
    groups: Option<[Group; 3]>,
    previews: HashMap<Target, files::Preview>,
    day: Option<NaiveDate>,
}

impl Overview {
    pub(crate) fn reset(&mut self) {
        self.groups = None;
        self.previews.clear();
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    Notes,
    Tasks,
    Files,
}

use Section::*;

impl Section {
    fn label(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Notes => (icon::NOTE, "Заметки", "Нет заметок"),
            Tasks => (icon::CHECK_CIRCLE, "Задачи", "Нет задач"),
            Files => (icon::PAPERCLIP, "Файлы", "Нет файлов"),
        }
    }

    fn open(self, app: &mut App) {
        let filter = match self {
            Notes => Some(Filter::All),
            Tasks | Files => None,
        };
        app.open_tag_section(filter, self == Tasks);
    }
}

#[derive(Default)]
struct Group {
    rows: Vec<Row>,
    visible: Vec<usize>,
}

enum Mark {
    File(Attachment),
    Task {
        done: bool,
        priority: u8,
        due: Option<NaiveDate>,
    },
    Code,
    Article,
    Pinned,
    Starred,
    Plain,
}

struct Row {
    target: Target,
    title: String,
    caption: String,
    detail: String,
    mark: Mark,
}

impl Group {
    fn filter(&mut self, words: &[&str]) {
        self.visible.clear();
        self.visible
            .extend(self.rows.iter().enumerate().filter_map(|(i, row)| {
                if words.is_empty() {
                    return Some(i);
                }
                let title = row.title.to_lowercase();
                let detail = format!("{} {}", row.caption, row.detail).to_lowercase();
                words
                    .iter()
                    .all(|w| title.contains(w) || detail.contains(w))
                    .then_some(i)
            }));
    }
}

fn load(
    db: &Store,
    path: &str,
    nested: bool,
    planner: &[Task],
    articles: &HashSet<i64>,
) -> anyhow::Result<[Group; 3]> {
    let key = path.trim_start_matches('#').to_lowercase();
    let mut groups = <[Group; 3]>::default();
    let today = Local::now().date_naive();
    db.visit_filtered(path, Filter::All, i64::MAX as usize, nested, |entry| {
        if entry.syntax.is_none()
            && (entry.body.trim().is_empty() || checklist::primary(&entry.body, &entry.tags))
        {
            return;
        }
        let (title, preview) = markdown::entry_summary(&entry);
        let (target, mark, info) = if let Some(lang) = &entry.syntax {
            (
                Target::Snippet(entry.id),
                Mark::Code,
                list::syntax_label(lang),
            )
        } else {
            let mark = if articles.contains(&entry.id) {
                Mark::Article
            } else if entry.pinned {
                Mark::Pinned
            } else if entry.starred {
                Mark::Starred
            } else {
                Mark::Plain
            };
            let info = if matches!(mark, Mark::Article) {
                "Статья"
            } else {
                ""
            };
            (Target::Note(entry.id), mark, info)
        };
        let date = list::short_date(entry.created_at, today);
        let caption = if info.is_empty() {
            date
        } else {
            format!("{info}      {date}")
        };
        groups[Notes as usize].rows.push(Row {
            target,
            title: if title.is_empty() {
                "Без названия".to_owned()
            } else {
                title
            },
            caption,
            detail: preview,
            mark,
        });
    })?;
    for task in planner
        .iter()
        .filter(|task| tasks::matches_tag(task, &key, !nested))
    {
        let due = tasks::visible_due(task, today).or(task.deadline);
        let mut caption = if task.done {
            "Выполнено".into()
        } else if due.is_some() {
            task_date::label(due, today)
        } else {
            String::new()
        };
        if let Some(time) = task.time.filter(|_| !task.done && due.is_some()) {
            caption.push_str(&format!(", {}", time.format("%H:%M")));
        }
        groups[Tasks as usize].rows.push(Row {
            target: Target::Task(task.entry_id, task.marker),
            title: if task.title.is_empty() {
                "Без названия".into()
            } else {
                links::task_summary(&task.title).chars().take(240).collect()
            },
            caption,
            detail: task.note.chars().take(128).collect(),
            mark: Mark::Task {
                done: task.done,
                priority: task.priority,
                due,
            },
        });
    }
    groups[Tasks as usize]
        .rows
        .sort_by_key(|row| matches!(row.mark, Mark::Task { done: true, .. }));
    // File-only labels need no parent note match. The scoped library also
    // de-duplicates an explicit label repeated on the attachment's parent.
    for item in db.file_library_scoped(path, false, None, usize::MAX, nested)? {
        groups[Files as usize].rows.push(Row {
            target: Target::File(item.entry_id, item.position),
            title: item.file.name.clone(),
            caption: attachment::size(item.file.size),
            detail: item.title,
            mark: Mark::File(item.file),
        });
    }
    Ok(groups)
}

fn header(app: &mut App, ui: &mut Ui, c: Palette) -> bool {
    let parent = app.filtering_parent();
    let mut changed = false;
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let search = (width * 0.30).clamp(134., 242.);
        let nested = if !parent {
            0.
        } else if width < 650. {
            144.
        } else {
            205.
        };
        let room = (width - search - nested - 10.).max(40.);
        let (area, r) = ui.allocate_exact_size(vec2(room, 38.), Sense::hover());
        let mark =
            tag_icons::get(ui.ctx(), &app.query).unwrap_or(tag_icons::Mark::Glyph(icon::HASH));
        mark.paint(ui, area.left_center() + vec2(15., 0.), 30., c.accent);
        let mut title = area;
        title.min.x += 42.;
        list::line(
            ui.painter(),
            title,
            app.query
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .trim_start_matches('#'),
            bold_font(28.),
            c.ink,
        );
        r.on_hover_text(&app.query);
        if parent {
            let label = if width < 650. {
                "С вложенными"
            } else {
                "Включать вложенные теги"
            };
            if ui
                .checkbox(&mut app.include_nested, RichText::new(label).size(13.5))
                .on_hover_cursor(CursorIcon::PointingHand)
                .changed()
            {
                app.overview.reset();
            }
        }
        let remaining = ui.available_width();
        Frame::new()
            .fill(c.pale)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width((remaining - 20.).max(60.));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .size(18.)
                            .color(c.muted),
                    );
                    let field = ui.add_sized(
                        [ui.available_width() - 30., 22.],
                        TextEdit::singleline(&mut app.overview.search)
                            .id(Id::new("tag-overview-search"))
                            .hint_text(if width < 650. {
                                "Поиск"
                            } else {
                                "Найти в этом теге"
                            })
                            .frame(false),
                    );
                    changed = field.changed();
                    if !app.overview.search.is_empty()
                        && small_tool(ui, icon::X, "Очистить поиск", c.muted).clicked()
                    {
                        app.overview.search.clear();
                        app.focus = true;
                        changed = true;
                    }
                    if std::mem::take(&mut app.focus) {
                        field.request_focus();
                    }
                });
            });
    });
    ui.add_space(10.);
    changed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open(Section),
    New(Section),
    Tab(Section),
    Select(Target),
    Toggle(i64, usize),
}

fn clickable(ui: &Ui, area: Rect, id: Id, hint: &str, c: Palette) -> Response {
    let r = ui
        .interact(area, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
    let hover = hover_amount(ui, id, r.hovered() || r.has_focus());
    if hover > 0. {
        ui.painter()
            .rect_filled(area, 8, c.hover.gamma_multiply(hover));
    }
    r.on_hover_text(hint)
}

fn tabs(ui: &mut Ui, groups: &[Group; 3], tab: &mut Option<Section>, c: Palette) -> bool {
    let (_, bar) = ui.allocate_space(vec2(ui.available_width(), 38.));
    let p = ui.painter();
    p.hline(bar.x_range(), bar.bottom(), Stroke::new(1_f32, c.line));
    let mut x = bar.left();
    let mut changed = false;
    for (i, section) in [None, Some(Notes), Some(Tasks), Some(Files)]
        .into_iter()
        .enumerate()
    {
        let selected = *tab == section;
        let text = section.map_or("Обзор", |s| s.label().1);
        let font = if selected {
            bold_font(13.5)
        } else {
            FontId::proportional(13.5)
        };
        let count = section
            .filter(|_| bar.width() > 345.)
            .map(|s| groups[s as usize].visible.len());
        let title = count.map_or_else(|| text.to_owned(), |n| format!("{text}  {n}"));
        let width = p
            .layout_no_wrap(title.clone(), font.clone(), c.ink)
            .size()
            .x;
        let rect = Rect::from_min_size(pos2(x, bar.top()), vec2(width + 2., bar.height()));
        let r = ui
            .interact(rect, Id::new(("tag-tab", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        r.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, text)
        });
        list::line(
            p,
            rect,
            &title,
            font,
            if selected {
                c.accent
            } else if r.hovered() || r.has_focus() {
                c.ink
            } else {
                c.muted
            },
        );
        if selected {
            p.hline(rect.x_range(), bar.bottom(), Stroke::new(2_f32, c.accent));
        }
        if r.clicked() && !selected {
            *tab = section;
            changed = true;
        }
        x = rect.right() + (bar.width() / 20.).clamp(5., 31.);
    }
    changed
}

fn section_head(ui: &mut Ui, section: Section, c: Palette) -> Option<Action> {
    let (glyph, title, _) = section.label();
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), 38.));
    let mut link = area;
    link.max.x -= 36.;
    let r = clickable(
        ui,
        link,
        Id::new(("tag-section", section as usize)),
        &format!("Открыть раздел «{title}»"),
        c,
    );
    let ink = match section {
        Tasks => tasks::priority_color(3, &c),
        Notes => c.accent,
        Files => {
            if c.dark {
                Color32::from_rgb(139, 212, 196)
            } else {
                Color32::from_rgb(31, 131, 114)
            }
        }
    };
    controls::glyph(
        ui.painter(),
        area.left_center() + vec2(10., 0.),
        glyph,
        18.,
        ink,
    );
    let label = ui.painter().text(
        area.left_center() + vec2(27., 0.),
        Align2::LEFT_CENTER,
        title,
        bold_font(16.),
        c.ink,
    );
    if r.hovered() || r.has_focus() {
        controls::glyph(
            ui.painter(),
            label.right_center() + vec2(15., 0.),
            icon::ARROW_UP_RIGHT,
            15.,
            c.muted,
        );
    }
    if section != Files {
        let pos = area.right_center() - vec2(14., 0.);
        let add = clickable(
            ui,
            Rect::from_center_size(pos, Vec2::splat(28.)),
            Id::new(("tag-create", section as usize)),
            if section == Tasks {
                "Новая задача с тегом"
            } else {
                "Новая заметка с тегом"
            },
            c,
        );
        controls::glyph(
            ui.painter(),
            pos,
            icon::PLUS,
            17.,
            if add.hovered() { c.accent } else { c.muted },
        );
        if add.clicked() {
            return Some(Action::New(section));
        }
    }
    r.clicked().then_some(Action::Open(section))
}

fn row(ui: &Ui, area: Rect, row: &Row, c: Palette) -> Option<Action> {
    let id = Id::new(("tag-object", row.target));
    let r = clickable(ui, area, id, &row.title, c);
    let p = ui.painter();
    let center = area.left_center() + vec2(10., 0.);
    let mut ink = c.ink;
    let mut muted = c.muted;
    let mut date_icon = None;
    let mut font = bold_font(14.);
    if let Mark::Task {
        done,
        priority,
        due,
    } = row.mark
    {
        font = FontId::proportional(14.5);
        let color = if done {
            c.muted
        } else {
            tasks::priority_color(priority, &c)
        };
        let circle = ui
            .interact(
                Rect::from_center_size(center, Vec2::splat(28.)),
                id.with("done"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(if done {
                "Вернуть в работу"
            } else {
                "Выполнить"
            });
        circle.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), done, &row.title)
        });
        p.circle_stroke(center, 8.4, Stroke::new(1.5_f32, color));
        if done || circle.hovered() {
            controls::glyph(p, center, icon::CHECK, 13., color);
        }
        if done {
            ink = c.muted;
        } else if let Some(due) = due {
            let today = Local::now().date_naive();
            date_icon = Some(if due == today {
                muted = c.gold;
                icon::SUN
            } else {
                if due < today {
                    muted = c.red;
                }
                icon::CALENDAR_BLANK
            });
        }
        if circle.clicked() {
            if let Target::Task(entry, marker) = row.target {
                return Some(Action::Toggle(entry, marker));
            }
        }
    } else {
        let (glyph, color) = match row.mark {
            Mark::Code => (
                icon::TERMINAL_WINDOW,
                if c.dark {
                    Color32::from_rgb(139, 212, 196)
                } else {
                    c.accent
                },
            ),
            Mark::Article => (icon::GLOBE, tasks::priority_color(3, &c)),
            Mark::Starred => ("★", c.gold),
            Mark::Pinned => (icon::PUSH_PIN, c.accent),
            _ => (icon::NOTE, c.muted),
        };
        controls::glyph(p, center, glyph, 16., color);
    }
    let mut text = area;
    text.min.x += 28.;
    if !row.caption.is_empty() {
        let small = FontId::proportional(12.);
        let width = p
            .layout_no_wrap(row.caption.clone(), small.clone(), muted)
            .size()
            .x;
        let mut caption = text;
        caption.min.x = (caption.right() - width - 2.).max(text.center().x);
        list::line(p, caption, &row.caption, small, muted);
        text.max.x = caption.left() - 10.;
        if let Some(glyph) = date_icon {
            controls::glyph(p, caption.left_center() - vec2(12., 0.), glyph, 14., muted);
            text.max.x -= 20.;
        }
    }
    list::line(p, text, &row.title, font, ink);
    r.clicked().then_some(Action::Select(row.target))
}

fn tile(
    ui: &Ui,
    area: Rect,
    row: &Row,
    thumbs: &mut Thumbnails,
    previews: &mut HashMap<Target, files::Preview>,
    c: Palette,
) -> Option<Action> {
    let p = ui.painter();
    p.rect_filled(area, 10, c.pale);
    let r = clickable(ui, area, Id::new(("tag-object", row.target)), &row.title, c);
    let mut preview = area;
    preview.max.y -= 35.;
    let mut caption = area.shrink2(vec2(10., 0.));
    caption.min.y = preview.bottom();
    let size = p.text(
        caption.right_center(),
        Align2::RIGHT_CENTER,
        &row.caption,
        FontId::proportional(11.5),
        c.muted,
    );
    caption.max.x = size.left() - 6.;
    list::line(p, caption, &row.title, bold_font(13.), c.ink);
    let radius = CornerRadius {
        nw: 10,
        ne: 10,
        sw: 0,
        se: 0,
    };
    p.rect_filled(
        preview,
        radius,
        theme::mix(c.panel, if c.dark { Color32::BLACK } else { c.ink }, 7),
    );
    if let Mark::File(file) = &row.mark {
        if is_image(&file.name) {
            if let Some(image) = thumbs.texture(ui.ctx(), &file.path) {
                let dim = image.size_vec2();
                let scale = (preview.width() / dim.x).max(preview.height() / dim.y);
                let uv = Rect::from_center_size(pos2(0.5, 0.5), preview.size() / (dim * scale));
                Image::new(&image)
                    .uv(uv)
                    .corner_radius(radius)
                    .paint_at(ui, preview);
            } else {
                controls::glyph(p, preview.center(), icon::IMAGE, 26., c.muted);
            }
        } else {
            // Reuse the file reader's asynchronous, size-bounded validation.
            let file_preview = previews
                .entry(row.target)
                .or_insert_with(|| files::Preview::open(ui.ctx(), 0, file));
            if let Some(text) = file_preview.page_text().filter(|t| !t.trim().is_empty()) {
                let bounds = preview.shrink2(vec2(10., 4.));
                let painter = p.with_clip_rect(bounds.intersect(p.clip_rect()));
                for (i, line) in text.lines().take(5).enumerate() {
                    let ink = if line.contains("WARN") {
                        c.gold
                    } else if line.contains("ERROR") {
                        c.red
                    } else if line.contains(':') {
                        tasks::priority_color(3, &c)
                    } else {
                        c.ink
                    };
                    painter.text(
                        bounds.min + vec2(0., 12. * i as f32),
                        Align2::LEFT_TOP,
                        line.chars().take(72).collect::<String>(),
                        FontId::monospace(10.),
                        ink,
                    );
                }
            } else {
                controls::glyph(p, preview.center(), icon::FILE, 26., c.muted);
            }
        }
    }
    p.rect_stroke(
        area,
        10,
        Stroke::new(1_f32, if r.hovered() { c.accent } else { c.line }),
        StrokeKind::Inside,
    );
    r.clicked().then_some(Action::Select(row.target))
}

fn board(
    ui: &mut Ui,
    groups: &[Group; 3],
    thumbs: &mut Thumbnails,
    previews: &mut HashMap<Target, files::Preview>,
    tab: Option<Section>,
    reset: bool,
) -> Option<Action> {
    let c = palette(ui.ctx());
    let mut action = None;
    let mut visible_files = HashSet::new();
    let mut scroll = ScrollArea::vertical()
        .id_salt(("tag-results", tab.map(|s| s as usize)))
        .auto_shrink([false, false]);
    if reset {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    scroll.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        for section in [Tasks, Notes, Files] {
            if tab.is_some_and(|selected| selected != section) {
                continue;
            }
            let group = &groups[section as usize];
            let total = group.visible.len();
            let columns = if section == Files {
                (ui.available_width() / 175.).floor().clamp(1., 3.) as usize
            } else {
                1
            };
            let max = match section {
                Tasks => 3,
                Notes => 4,
                Files => columns,
            };
            let count = if tab.is_some() { total } else { total.min(max) };
            ui.add_space(14.);
            action = section_head(ui, section, c).or(action);
            if count == 0 {
                ui.add_space(5.);
                ui.horizontal(|ui| {
                    ui.add_space(27.);
                    ui.label(
                        small(if group.rows.is_empty() {
                            section.label().2
                        } else {
                            "Нет совпадений"
                        })
                        .color(c.muted),
                    );
                });
                continue;
            }
            let height = match section {
                Tasks => 40.,
                Notes => 45.,
                Files => 116.,
            };
            if section == Files {
                ui.add_space(6.);
            }
            // Compute the visible range before creating any egui widgets or
            // starting file reads, even on tabs with thousands of objects.
            let (_, body) = ui.allocate_space(vec2(
                ui.available_width(),
                height * count.div_ceil(columns) as f32,
            ));
            let first = ((ui.clip_rect().top() - body.top()) / height)
                .floor()
                .max(0.) as usize
                * columns;
            let end = ((ui.clip_rect().bottom() - body.top()) / height)
                .ceil()
                .max(0.) as usize
                * columns;
            let width = (body.width() + 10.) / columns as f32;
            for i in first..end.min(count) {
                let item = &group.rows[group.visible[i]];
                let pos =
                    body.min + vec2((i % columns) as f32 * width, (i / columns) as f32 * height);
                let rect = Rect::from_min_size(pos, vec2(width - 10., height));
                let response = if section == Files {
                    visible_files.insert(item.target);
                    let mut card = rect;
                    card.max.y -= 10.;
                    tile(ui, card, item, thumbs, previews, c)
                } else {
                    if i > 0 {
                        ui.painter()
                            .hline(rect.x_range(), rect.top(), Stroke::new(1_f32, c.line));
                    }
                    row(ui, rect, item, c)
                };
                action = response.or(action);
            }
            if count < total {
                let (_, more) = ui.allocate_space(vec2(ui.available_width(), 28.));
                let label = format!("Ещё {}", total - count);
                let r = clickable(ui, more, Id::new(("tag-more", section as usize)), &label, c);
                ui.painter().text(
                    more.left_center() + vec2(27., 0.),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(13.),
                    c.accent,
                );
                if r.clicked() {
                    action = Some(Action::Tab(section));
                }
            }
        }
    });
    previews.retain(|key, _| visible_files.contains(key));
    action
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    if app.query != app.overview.path {
        app.overview.path.clone_from(&app.query);
        app.overview.search.clear();
        app.overview.tab = None;
        app.overview.reset();
    }
    let c = palette(ui.ctx());
    let today = Local::now().date_naive();
    if app.overview.day != Some(today) {
        app.overview.day = Some(today);
        app.overview.reset();
    }
    let mut area = ui.available_rect_before_wrap();
    let margin = ((area.width() - 700.) * 0.5).clamp(0., 90.);
    area = area.shrink2(vec2(margin, 0.));
    area.min.y += if area.height() > 600. { 24. } else { 4. };
    let ui = &mut ui.new_child(UiBuilder::new().max_rect(area));
    let mut reset = header(app, ui, c);
    if app.overview.groups.is_none() {
        let result = load(
            &app.db.lock().unwrap(),
            &app.query,
            app.include_nested,
            app.tasks.items(),
            &app.articles,
        );
        app.overview.groups = Some(result.unwrap_or_else(|e| {
            app.error(e);
            Default::default()
        }));
        reset = true;
    }
    let groups = app.overview.groups.as_mut().unwrap();
    if reset {
        let search = app.overview.search.to_lowercase();
        let words: Vec<_> = search.split_whitespace().collect();
        for group in groups.iter_mut() {
            group.filter(&words);
        }
    }
    reset |= tabs(ui, groups, &mut app.overview.tab, c);
    match board(
        ui,
        groups,
        &mut app.thumbnails,
        &mut app.overview.previews,
        app.overview.tab,
        reset,
    ) {
        Some(Action::Tab(section)) => app.overview.tab = Some(section),
        Some(Action::New(Notes)) => {
            app.filter = Filter::All;
            app.filter_changed();
            app.navigate(Page::Compose);
        }
        Some(Action::New(Tasks)) => {
            app.quick.open_planned_task(checklist::TaskDraft {
                tags: vec![app.query.trim_start_matches('#').to_owned()],
                ..Default::default()
            });
        }
        Some(Action::New(Files)) => (),
        Some(Action::Open(section)) => section.open(app),
        Some(Action::Select(target)) => app.open_target(target),
        Some(Action::Toggle(id, marker)) => {
            if let Some(task) = app
                .tasks
                .for_entry(id)
                .into_iter()
                .find(|t| t.marker == marker)
                .cloned()
            {
                app.toggle_task(&task);
            }
        }
        None => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming, ShelfAction};

    fn load(db: &Store, path: &str, nested: bool) -> anyhow::Result<[Group; 3]> {
        let mut index = crate::store::LibraryIndex::default();
        let (links, mut tasks, mut catalog) = db.refresh_index(&mut index)?;
        index.agenda(&links, &mut tasks, &mut catalog);
        super::load(db, path, nested, &tasks, &db.articles()?)
    }

    #[test]
    fn file_tags_do_not_promote_the_parent_or_repeat_inherited_matches() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            body: "Обзор #личное".into(),
            files: vec![Incoming::Png(vec![2]); 2],
            ..Default::default()
        })?;
        let item = db.file_library("", false, None, 2)?.remove(1);
        db.set_file_tags(&item, "личное фото/поездка")?;
        let groups = load(&db, "#фото", true)?;
        assert!(groups[Notes as usize].rows.is_empty());
        assert_eq!(groups[Files as usize].rows.len(), 1);
        assert_eq!(groups[Files as usize].rows[0].target, Target::File(id, 1));
        assert!(load(&db, "#фото", false)?[Files as usize].rows.is_empty());
        assert_eq!(load(&db, "#личное", true)?[Files as usize].rows.len(), 2);
        Ok(())
    }

    #[test]
    fn one_tag_finds_the_exact_objects_and_only_matching_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let report = dir.path().join("отчёт.txt");
        std::fs::write(&report, "Файл").unwrap();
        let mut add = |body: &str, labels: &[&str], files: usize| {
            db.insert(&Draft {
                body: body.into(),
                tags: labels.iter().map(|s| s.to_string()).collect(),
                files: vec![Incoming::File(report.clone()); files],
                ..Default::default()
            })
            .unwrap()
        };
        let mixed = "# План\n- [ ] Сдать #ПРОЕКТ @due(2031-01-01)\n- [ ] Другое #проектирование @due(2031-01-01)";
        let note = add(mixed, &[], 2);
        let nested = add(
            "Идея\n- [x] Согласовать @due(2031-02-01)\n- [ ] Локальный флажок",
            &["проект/план"],
            0,
        );
        let snippet = add("- [ ] Пример кода", &["проект", "snippets/python"], 1);
        let file = add("", &["проект"], 1);
        let standalone = add("- [ ] Подготовить #проект", &["tasks"], 0);
        let old = add("Архив\n- [ ] Архив", &["проект"], 1);
        let deleted = add("Корзина", &["проект", "snippets"], 1);
        db.change_shelf(&[old], ShelfAction::Archive, 123).unwrap();
        db.change_shelf(&[deleted], ShelfAction::Trash, 123)
            .unwrap();

        let mut groups = load(&db, "#Проект", true).unwrap();
        let targets = |section: &Group| section.rows.iter().map(|r| r.target).collect::<Vec<_>>();
        assert_eq!(
            targets(&groups[Notes as usize]),
            [
                Target::Snippet(snippet),
                Target::Note(nested),
                Target::Note(note)
            ]
        );
        assert_eq!(
            targets(&groups[Tasks as usize]),
            [
                Target::Task(standalone, 2),
                Target::Task(note, mixed.find('[').unwrap()),
                Target::Task(nested, "Идея\n- ".len())
            ]
        );
        assert_eq!(
            targets(&groups[Files as usize]),
            [
                Target::File(file, 0),
                Target::File(snippet, 0),
                Target::File(note, 0),
                Target::File(note, 1)
            ]
        );
        let files = &mut groups[Files as usize];
        files.filter(&["отчёт", "план"]);
        assert_eq!(files.visible, [2, 3]);
        let groups = load(&db, "#Проект", false).unwrap();
        assert_eq!(
            targets(&groups[Notes as usize]),
            [Target::Snippet(snippet), Target::Note(note)]
        );
        assert_eq!(groups[Tasks as usize].rows.len(), 2);
    }

    #[test]
    fn overview_is_not_limited_to_the_first_page_of_a_section() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let mut oldest = 0;
        for i in 0..103 {
            let id = db
                .insert(&Draft {
                    body: format!("Текст {i} #проект"),
                    ..Default::default()
                })
                .unwrap();
            if i == 0 {
                oldest = id;
            }
        }
        db.set_note_pin(oldest, Some("проект"), true).unwrap();
        let mut groups = load(&db, "#проект", true).unwrap();
        let notes = &mut groups[Notes as usize];
        assert_eq!(notes.rows.len(), 103);
        assert!(matches!(notes.rows[0].mark, Mark::Pinned));
        assert_eq!(notes.rows[0].target, Target::Note(oldest));
        notes.filter(&["текст", "102"]);
        assert_eq!(notes.visible, [1]);
        notes.filter(&[]);
        assert_eq!(notes.visible.len(), 103);
    }

    #[test]
    fn every_section_and_item_is_reachable_at_minimum_size() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut groups = <[Group; 3]>::default();
        let examples = [
            (Notes, Target::Note(1)),
            (Tasks, Target::Task(1, 17)),
            (Files, Target::File(1, 1)),
        ];
        for (section, target) in examples {
            let group = &mut groups[section as usize];
            group.rows.push(Row {
                target,
                title: "Заголовок ".repeat(20),
                caption: "Сегодня".into(),
                detail: "Описание ".repeat(40),
                mark: if section == Tasks {
                    Mark::Task {
                        done: false,
                        priority: 1,
                        due: None,
                    }
                } else {
                    Mark::Plain
                },
            });
            group.filter(&[]);
        }
        let mut thumbs = Thumbnails::default();
        let mut frame = |events, tab| {
            let mut action = None;
            let _output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(576., 310.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        action = board(
                            ui,
                            &groups,
                            &mut thumbs,
                            &mut HashMap::new(),
                            Some(tab),
                            false,
                        );
                    });
                },
            );
            action
        };
        for (section, item) in examples {
            frame(vec![], section);
            for (id, expected) in [
                (
                    Id::new(("tag-section", section as usize)),
                    Action::Open(section),
                ),
                (Id::new(("tag-object", item)), Action::Select(item)),
            ] {
                let pos = ctx.read_response(id).unwrap().rect.center();
                let click = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                frame(vec![Event::PointerMoved(pos), click(true)], section);
                assert_eq!(frame(vec![click(false)], section), Some(expected));
            }
        }
    }
}
