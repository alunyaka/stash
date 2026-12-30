//! A tag spans four kinds of object. Keep a compact snapshot so filtering and
//! scrolling do not reparse notes, reopen attachments or block other windows.
use super::*;
use crate::store::{is_image, links::Target, tasks as checklist, Entry, Filter, Store};
use chrono::{Local, NaiveDate};
use std::path::PathBuf;

#[derive(Default)]
pub(crate) struct Overview {
    path: String,
    search: String,
    groups: Option<[Group; 4]>,
}

impl Overview {
    pub(crate) fn reset(&mut self) {
        self.groups = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    Notes,
    Tasks,
    Snippets,
    Files,
}

use Section::*;

impl Section {
    fn label(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Notes => (icon::NOTE, "Заметки", "Нет заметок"),
            Tasks => (icon::CHECK_SQUARE, "Задачи", "Нет задач"),
            Snippets => (icon::CODE_BLOCK, "Сниппеты", "Нет сниппетов"),
            Files => (icon::FILES, "Файлы", "Нет файлов"),
        }
    }

    fn open(self, app: &mut App) {
        let filter = match self {
            Notes => Some(Filter::Notes),
            Snippets => Some(Filter::Snippets),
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
    Image(PathBuf),
    Task { done: bool, priority: u8 },
    Pinned,
    Starred,
    Plain,
}

struct Row {
    target: Target,
    title: String,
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
                let detail = row.detail.to_lowercase();
                words
                    .iter()
                    .all(|w| title.contains(w) || detail.contains(w))
                    .then_some(i)
            }));
    }
}

fn collect(groups: &mut [Group; 4], entry: Entry, key: &str, nested: bool, today: NaiveDate) {
    let id = entry.id;
    let (title, preview) = markdown::entry_summary(&entry);
    let note = entry.syntax.is_none() && checklist::is_note(&entry.body);
    let fallback = if title.is_empty() {
        "Без названия"
    } else {
        &title
    };
    if note || entry.syntax.is_some() {
        let (section, target, info) = if let Some(lang) = &entry.syntax {
            let name = stash::snippets::SYNTAXES
                .iter()
                .find(|(k, _)| k == lang)
                .map_or(lang.as_str(), |(_, label)| *label);
            (Snippets, Target::Snippet(id), name.to_string())
        } else {
            (Notes, Target::Note(id), list::date(entry.created_at))
        };
        let mark = if entry.pinned {
            Mark::Pinned
        } else if entry.starred {
            Mark::Starred
        } else {
            Mark::Plain
        };
        groups[section as usize].rows.push(Row {
            target,
            title: fallback.to_owned(),
            detail: if preview.is_empty() {
                info
            } else {
                format!("{info}  ·  {preview}")
            },
            mark,
        });
    }

    // The parent note can match through a sibling checkbox. Test each task's
    // own and inherited tags to avoid leaking that match to unrelated tasks.
    if entry.syntax.is_none() {
        for task in checklist::parse(id, &entry.body, entry.manual_tags()) {
            if !task.tags.iter().chain(&task.inherited_tags).any(|tag| {
                let tag = tag.to_lowercase();
                tag == key || nested && tag.strip_prefix(key).is_some_and(|s| s.starts_with('/'))
            }) {
                continue;
            }
            let mut detail = if task.done {
                "Выполнено".into()
            } else {
                let mut date = task_date::label(tasks::visible_due(&task, today), today);
                if let Some(time) = task.time {
                    date.push_str(&format!(" в {}", time.format("%H:%M")));
                }
                date
            };
            if note {
                detail.push_str(&format!("  ·  {fallback}"));
            }
            groups[Tasks as usize].rows.push(Row {
                target: Target::Task(id, task.marker),
                title: if task.title.is_empty() {
                    "Без названия".into()
                } else {
                    links::task_summary(&task.title).chars().take(240).collect()
                },
                detail,
                mark: Mark::Task {
                    done: task.done,
                    priority: task.priority,
                },
            });
        }
    }
}

fn load(db: &Store, path: &str, nested: bool) -> anyhow::Result<[Group; 4]> {
    let key = path.trim_start_matches('#').to_lowercase();
    let mut groups = <[Group; 4]>::default();
    let today = Local::now().date_naive();
    db.visit_filtered(path, Filter::All, i64::MAX as usize, nested, |entry| {
        collect(&mut groups, entry, &key, nested, today);
    })?;
    // Do not infer files from matching entries. A file label may have no
    // matching note at all, or overlap an inherited tag on the same note.
    for item in db.file_library_scoped(path, false, None, usize::MAX, nested)? {
        let file = item.file;
        let context = if item.title.is_empty() {
            list::date(item.created_at)
        } else {
            item.title
        };
        groups[Files as usize].rows.push(Row {
            target: Target::File(item.entry_id, item.position),
            title: file.name.clone(),
            detail: format!("{}  ·  {context}", attachment::size(file.size)),
            mark: if is_image(&file.name) {
                Mark::Image(file.path)
            } else {
                Mark::Plain
            },
        });
    }
    groups[Tasks as usize]
        .rows
        .sort_by_key(|r| matches!(r.mark, Mark::Task { done: true, .. }));
    Ok(groups)
}

fn header(app: &mut App, ui: &mut Ui, c: Palette) -> bool {
    let parent = app.filtering_parent();
    let mut changed = false;
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let search = (width * 0.36).clamp(195., 340.);
        let nested = if !parent {
            0.
        } else if width < 720. {
            144.
        } else {
            205.
        };
        let room = (width - search - nested - 10.).max(40.);
        let (area, r) = ui.allocate_exact_size(vec2(room, 38.), Sense::hover());
        let mark =
            tag_icons::get(ui.ctx(), &app.query).unwrap_or(tag_icons::Mark::Glyph(icon::HASH));
        mark.paint(ui, area.left_center() + vec2(12., 0.), 25., c.accent);
        let mut title = area;
        title.min.x += 31.;
        list::line(
            ui.painter(),
            title,
            app.query.trim_start_matches('#'),
            bold_font(23.),
            c.ink,
        );
        r.on_hover_text(&app.query);
        if parent {
            let label = if width < 720. {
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
                            .hint_text(if width < 720. {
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

const ROW: f32 = 55.;

fn row(ui: &mut Ui, row: &Row, thumbs: &mut Thumbnails, c: Palette) -> Option<Action> {
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), ROW));
    let area = area.shrink2(vec2(0., 1.));
    let r = clickable(ui, area, Id::new(("tag-object", row.target)), &row.title, c);
    let p = ui.painter();
    let mut text = area.shrink2(vec2(10., 5.));
    let mut ink = c.ink;
    let center = text.left_center();
    match &row.mark {
        Mark::Image(path) => {
            list::thumbnail(
                ui,
                Rect::from_center_size(center + vec2(18., 0.), Vec2::splat(36.)),
                thumbs.texture(ui.ctx(), path),
                c,
            );
            text.min.x += 47.;
        }
        Mark::Task { done, priority } => {
            let color = if *done {
                c.muted
            } else {
                tasks::priority_color(*priority, &c)
            };
            let pos = center + vec2(9., -10.);
            let circle = ui
                .interact(
                    Rect::from_center_size(pos, Vec2::splat(28.)),
                    r.id.with("done"),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(if *done {
                    "Вернуть в работу"
                } else {
                    "Выполнить"
                });
            circle.widget_info(|| {
                WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *done, &row.title)
            });
            p.circle_stroke(pos, 8., Stroke::new(1.5_f32, color));
            if *done || circle.hovered() {
                p.text(
                    pos,
                    Align2::CENTER_CENTER,
                    icon::CHECK,
                    FontId::proportional(13.),
                    color,
                );
            }
            if *done {
                ink = c.muted;
            }
            if circle.clicked() {
                if let Target::Task(id, marker) = row.target {
                    return Some(Action::Toggle(id, marker));
                }
            }
            text.min.x += 28.;
        }
        Mark::Pinned | Mark::Starred => {
            let (glyph, color) = if matches!(row.mark, Mark::Pinned) {
                (icon::PUSH_PIN, c.accent)
            } else {
                ("★", c.gold)
            };
            p.text(
                center + vec2(9., -10.),
                Align2::CENTER_CENTER,
                glyph,
                FontId::proportional(17.),
                color,
            );
            text.min.x += 23.;
        }
        Mark::Plain => {}
    }
    let top = Rect::from_min_size(text.min, vec2(text.width(), 22.));
    list::line(p, top, &row.title, bold_font(15.), ink);
    list::line(
        p,
        top.translate(vec2(0., 21.)),
        &row.detail,
        FontId::proportional(13.),
        c.muted,
    );
    r.clicked().then_some(Action::Select(row.target))
}

fn group(
    ui: &mut Ui,
    section: Section,
    group: &Group,
    thumbs: &mut Thumbnails,
    reset: bool,
) -> Option<Action> {
    let c = palette(ui.ctx());
    let (glyph, name, empty) = section.label();
    let bounds = ui.max_rect();
    let p = ui.painter();
    p.rect_stroke(
        bounds,
        12,
        Stroke::new(1_f32, theme::mix(c.panel, c.ink, 12)),
        StrokeKind::Inside,
    );
    let mut action = None;
    let mut head = bounds.shrink(5.);
    head.max.y = head.min.y + 36.;
    let open = clickable(
        ui,
        head,
        Id::new(("tag-section", section as usize)),
        &format!("Открыть раздел «{name}»"),
        c,
    );
    let left = head.left_center();
    p.text(
        left + vec2(19., 0.),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(21.),
        c.accent,
    );
    let label = p.text(
        left + vec2(37., 0.),
        Align2::LEFT_CENTER,
        name,
        bold_font(16.5),
        c.ink,
    );
    p.text(
        label.right_center() + vec2(9., 0.),
        Align2::LEFT_CENTER,
        group.visible.len(),
        FontId::proportional(14.),
        c.muted,
    );
    p.text(
        head.right_center() - vec2(16., 0.),
        Align2::CENTER_CENTER,
        icon::ARROW_UP_RIGHT,
        FontId::proportional(17.),
        if open.hovered() { c.accent } else { c.muted },
    );
    if open.clicked() {
        action = Some(Action::Open(section));
    }
    let mut body = bounds.shrink(6.);
    body.min.y = head.bottom() + 6.;
    p.hline(
        body.left() + 8. ..=body.right() - 8.,
        body.top() - 3.,
        Stroke::new(1_f32, c.pale),
    );
    if group.visible.is_empty() {
        p.text(
            body.center(),
            Align2::CENTER_CENTER,
            if group.rows.is_empty() {
                empty
            } else {
                "Нет совпадений"
            },
            FontId::proportional(14.),
            c.muted,
        );
        return action;
    }
    let mut list = ui.new_child(UiBuilder::new().max_rect(body));
    list.shrink_clip_rect(body);
    list.spacing_mut().item_spacing.y = 0.;
    let mut scroll = ScrollArea::vertical()
        .id_salt(("tag-items", section as usize))
        .auto_shrink([false, false]);
    if reset {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    scroll.show_rows(&mut list, ROW, group.visible.len(), |ui, range| {
        for &idx in &group.visible[range] {
            action = row(ui, &group.rows[idx], thumbs, c).or(action);
        }
    });
    action
}

fn board(ui: &mut Ui, groups: &[Group; 4], thumbs: &mut Thumbnails, reset: bool) -> Option<Action> {
    let area = ui.available_rect_before_wrap();
    let gap = if area.width() < 720. { 10. } else { 16. };
    let cell = (area.size() - Vec2::splat(gap)) * 0.5;
    let mut action = None;
    for section in [Notes, Tasks, Snippets, Files] {
        let i = section as usize;
        let pos = area.min
            + vec2(
                (i % 2) as f32 * (cell.x + gap),
                (i / 2) as f32 * (cell.y + gap),
            );
        let rect = Rect::from_min_size(pos, cell);
        let mut child = ui.new_child(UiBuilder::new().id_salt(("overview", i)).max_rect(rect));
        child.shrink_clip_rect(rect);
        action = group(&mut child, section, &groups[i], thumbs, reset).or(action);
    }
    action
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    if app.query != app.overview.path {
        app.overview.path.clone_from(&app.query);
        app.overview.search.clear();
        app.overview.reset();
    }
    let c = palette(ui.ctx());
    let mut reset = header(app, ui, c);
    if app.overview.groups.is_none() {
        let result = load(&app.db.lock().unwrap(), &app.query, app.include_nested);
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
    match board(ui, groups, &mut app.thumbnails, reset) {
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
        let mixed = "# План\n- [ ] Сдать #ПРОЕКТ\n- [ ] Другое #проектирование";
        let note = add(mixed, &[], 2);
        let nested = add("Идея\n- [x] Согласовать", &["проект/план"], 0);
        let snippet = add("- [ ] Пример кода", &["проект", "snippets/python"], 1);
        let file = add("", &["проект"], 1);
        let standalone = add("- [ ] Подготовить #проект", &[], 0);
        let old = add("Архив\n- [ ] Архив", &["проект"], 1);
        let deleted = add("Корзина", &["проект", "snippets"], 1);
        db.change_shelf(&[old], ShelfAction::Archive, 123).unwrap();
        db.change_shelf(&[deleted], ShelfAction::Trash, 123)
            .unwrap();

        let mut groups = load(&db, "#Проект", true).unwrap();
        let targets = |section: &Group| section.rows.iter().map(|r| r.target).collect::<Vec<_>>();
        assert_eq!(
            targets(&groups[Notes as usize]),
            [Target::Note(nested), Target::Note(note)]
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
            targets(&groups[Snippets as usize]),
            [Target::Snippet(snippet)]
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
        assert_eq!(targets(&groups[Notes as usize]), [Target::Note(note)]);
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
        let mut groups = <[Group; 4]>::default();
        let examples = [
            (Notes, Target::Note(1)),
            (Tasks, Target::Task(1, 17)),
            (Snippets, Target::Snippet(2)),
            (Files, Target::File(1, 1)),
        ];
        for (section, target) in examples {
            let group = &mut groups[section as usize];
            group.rows.push(Row {
                target,
                title: "Заголовок ".repeat(20),
                detail: "Описание ".repeat(40),
                mark: if section == Tasks {
                    Mark::Task {
                        done: false,
                        priority: 1,
                    }
                } else {
                    Mark::Plain
                },
            });
            group.filter(&[]);
        }
        let mut thumbs = Thumbnails::default();
        let mut frame = |events| {
            let mut action = None;
            let _output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(576., 310.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        action = board(ui, &groups, &mut thumbs, false);
                    });
                },
            );
            action
        };
        frame(vec![]);
        for (section, item) in examples {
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
                frame(vec![Event::PointerMoved(pos), click(true)]);
                assert_eq!(frame(vec![click(false)]), Some(expected));
            }
        }
    }
}
