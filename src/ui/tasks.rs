//! Task view and editor. Each item refers to a checkbox in a saved note.
use super::*;
use crate::{
    app::parse_tags,
    store::tasks::{Task, TaskDraft},
};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use stash::{recurrence::Repeat, store::links::Target};
use std::{cell::RefCell, cmp::Reverse};
use theme::mix;

pub(super) mod properties;

pub(super) fn priority_color(priority: u8, c: &Palette) -> Color32 {
    match (priority, c.dark) {
        (1, false) => Color32::from_rgb(210, 58, 60),
        (1, true) => Color32::from_rgb(255, 120, 122),
        (2, false) => Color32::from_rgb(198, 108, 16),
        (2, true) => Color32::from_rgb(255, 174, 85),
        (3, false) => Color32::from_rgb(52, 112, 203),
        (3, true) => Color32::from_rgb(116, 173, 255),
        _ => c.muted,
    }
}

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Scope {
    #[default]
    Active,
    Today,
    Backlog,
    Upcoming,
    Done,
}

impl Scope {
    fn bucket(task: &Task, today: NaiveDate) -> Self {
        match task.due {
            _ if task.done => Self::Done,
            None => Self::Backlog,
            Some(due) if due <= today => Self::Today,
            Some(_) => Self::Upcoming,
        }
    }

    fn includes(self, task: &Task, today: NaiveDate) -> bool {
        if self == Self::Active {
            !task.done
        } else {
            self == Self::bucket(task, today)
        }
    }
}

fn matches_tag(task: &Task, key: &str, exact: bool) -> bool {
    task.tags.iter().chain(&task.inherited_tags).any(|name| {
        let name = name.to_lowercase();
        name == key || !exact && name.strip_prefix(key).is_some_and(|r| r.starts_with('/'))
    })
}

#[derive(Default)]
struct SidebarCounts {
    date: Option<NaiveDate>,
    tag: String,
    exact: bool,
    by_scope: [usize; 5],
}

// Rebuild at most once per local date and task snapshot. Only today's
// timed tasks can cross their deadline before the next midnight.
#[derive(Default)]
struct Deadlines {
    date: Option<NaiveDate>,
    earlier: usize,
    times: Vec<NaiveTime>,
}

impl Deadlines {
    fn overdue(&mut self, items: &[Task], now: NaiveDateTime) -> (usize, Option<NaiveDateTime>) {
        let today = now.date();
        if self.date != Some(today) {
            self.date = Some(today);
            self.earlier = 0;
            self.times.clear();
            for task in items.iter().filter(|task| !task.done) {
                let Some(due) = visible_due(task, today) else {
                    continue;
                };
                if due < today {
                    self.earlier += 1;
                } else if due == today {
                    self.times.extend(task.time);
                }
            }
            self.times.sort_unstable();
        }
        // Match the global search's `overdue` filter. A task with no time
        // stays current until the day ends, and repeats use the visible date.
        let passed = self.times.partition_point(|time| *time < now.time());
        let next = self
            .times
            .get(passed)
            .map(|time| today.and_time(*time))
            .or_else(|| today.succ_opt().map(|day| day.and_time(NaiveTime::MIN)));
        (self.earlier + passed, next)
    }
}

const ROW_HEIGHT: f32 = 81.;

// Only the master task snapshot, a filter change, or midnight invalidates
// the order. Hover and scrolling should do no parsing or sorting.
struct Results {
    date: NaiveDate,
    scope: Scope,
    priority: u8,
    tag: String,
    exact_tag: bool,
    query: String,
    indices: Vec<usize>,
    groups: Vec<(&'static str, std::ops::Range<usize>)>,
}

#[derive(Default)]
pub struct TaskView {
    results: Option<Results>,
    items: Vec<Task>,
    open: usize,
    sidebar: RefCell<SidebarCounts>,
    deadlines: Deadlines,
    scope: Scope,
    query: String,
    pub(crate) tag: String,
    pub(crate) exact_tag: bool,
    priority: u8,
    form: Option<Form>,
    reset_scroll: bool,
    reveal: Option<i64>,
    target: Option<(i64, usize)>,
}

impl TaskView {
    pub(crate) fn replace(&mut self, mut items: Vec<Task>) {
        // The store already supplies this order. Keep it even for a merged
        // snapshot so entry lookups and Markdown marker searches can bisect.
        items.sort_unstable_by_key(|task| (Reverse(task.entry_id), task.marker));
        self.open = items.iter().filter(|task| !task.done).count();
        *self.sidebar.get_mut() = SidebarCounts::default();
        self.deadlines.date = None;
        self.items = items;
        self.results = None;
    }

    pub(crate) fn next_time(
        &self,
        after: Option<chrono::NaiveDateTime>,
    ) -> Option<chrono::NaiveDateTime> {
        self.items
            .iter()
            .filter(|t| !t.done)
            .filter_map(|task| {
                let time = task.time?;
                let anchor = task.due?.and_time(time);
                // On startup, wake immediately for any overdue task. After
                // delivery, arm the next occurrence even if it wasn't checked.
                let Some(now) = after.filter(|now| *now >= anchor) else {
                    return Some(anchor);
                };
                let rule = task.repeat?;
                let day = if now.time() < time {
                    rule.on_or_after(now.date())?
                } else {
                    rule.after(now.date())?
                };
                Some(day.and_time(time))
            })
            .min()
    }

    fn entry_tasks(&self, id: i64) -> &[Task] {
        let start = self.items.partition_point(|t| t.entry_id > id);
        let rest = &self.items[start..];
        &rest[..rest.partition_point(|t| t.entry_id == id)]
    }

    pub(crate) fn first_for_entry(&self, id: i64) -> Option<&Task> {
        self.entry_tasks(id).first()
    }

    pub(crate) fn current_target(&self) -> Option<Target> {
        self.target.map(|(id, marker)| Target::Task(id, marker))
    }

    fn selected(&self) -> Option<&Task> {
        let (id, marker) = self.target?;
        self.entry_tasks(id).iter().find(|t| t.marker == marker)
    }

    pub(crate) fn for_entry(&self, id: i64) -> Vec<&Task> {
        self.entry_tasks(id).iter().collect()
    }

    pub(crate) fn open_count(&self) -> usize {
        self.open
    }

    pub(super) fn overdue_count(&mut self, ctx: &Context) -> usize {
        if self.open == 0 {
            return 0;
        }
        let now = Local::now().naive_local();
        let (count, next) = self.deadlines.overdue(&self.items, now);
        if let Some(next) = next {
            let delay = (next - now).num_milliseconds() as u64 + 1;
            ctx.request_repaint_after(std::time::Duration::from_millis(delay));
        }
        count
    }

    pub(super) fn scope(&self) -> Scope {
        self.scope
    }

    // Sidebar navigation resets local filters while keeping the shared tag.
    // Tabs inside the task list refine the existing search.
    pub(super) fn set_scope(&mut self, scope: Scope) {
        self.target = None;
        self.results = None;
        self.reveal = None;
        self.exact_tag = false;
        self.scope = scope;
        self.priority = 0;
        self.query.clear();
        self.reset_scroll = true;
    }

    pub(super) fn scope_count(&self, scope: Scope, tag: &str) -> usize {
        self.scope_count_on(scope, tag, Local::now().date_naive())
    }

    fn scope_count_on(&self, scope: Scope, tag: &str, today: NaiveDate) -> usize {
        // Both sidebar rows share a single pass. Keep just the current tag,
        // which may come from the note list rather than the task board.
        let mut counts = self.sidebar.borrow_mut();
        if counts.date != Some(today) || counts.tag != tag || counts.exact != self.exact_tag {
            counts.date = Some(today);
            counts.tag = tag.to_owned();
            counts.exact = self.exact_tag;
            counts.by_scope.fill(0);
            let key = tag.to_lowercase();
            for task in &self.items {
                if !key.is_empty() && !matches_tag(task, &key, self.exact_tag) {
                    continue;
                }
                let bucket = Scope::bucket(task, today);
                counts.by_scope[bucket as usize] += 1;
                counts.by_scope[Scope::Active as usize] += usize::from(!task.done);
            }
        }
        counts.by_scope[scope as usize]
    }

    pub(crate) fn show_target(&mut self, id: i64, marker: usize) {
        self.reset_filters();
        if self
            .entry_tasks(id)
            .iter()
            .any(|t| t.marker == marker && t.done)
        {
            self.scope = Scope::Done;
        }
        self.reveal = Some(id);
        self.target = Some((id, marker));
    }

    pub(crate) fn reset_filters(&mut self) {
        self.tag.clear();
        self.set_scope(Scope::Active);
    }

    pub(crate) fn toggle_tag(&mut self, tag: &str) {
        self.exact_tag = false;
        if self.tag.to_lowercase() == tag.to_lowercase() {
            self.tag.clear();
        } else {
            self.tag = tag.to_owned();
        }
        self.reset_scroll = true;
    }

    pub(crate) fn editing(&self) -> bool {
        self.form.is_some()
    }

    pub(crate) fn new_task(&mut self, ctx: &Context) {
        let mut draft = TaskDraft::default();
        let today = Local::now().date_naive();
        if self.scope == Scope::Today {
            draft.due = Some(today);
        } else if self.scope == Scope::Upcoming {
            draft.due = today.succ_opt();
        }
        if self.priority != 0 {
            draft.priority = self.priority;
        }
        if !self.tag.is_empty() {
            draft.tags.push(self.tag.clone());
        }
        self.form = Some(Form::new(ctx, None, draft));
    }

    fn prepare_results(&mut self, today: NaiveDate) -> bool {
        if self.results.as_ref().is_some_and(|r| {
            r.date == today
                && r.scope == self.scope
                && r.tag == self.tag
                && r.priority == self.priority
                && r.exact_tag == self.exact_tag
                && r.query == self.query
        }) {
            return false;
        }
        let indices = self.filtered(today);
        let mut groups = Vec::new();
        let mut start = 0;
        for items in indices
            .chunk_by(|a, b| section(&self.items[*a], today) == section(&self.items[*b], today))
        {
            let end = start + items.len();
            groups.push((section(&self.items[items[0]], today), start..end));
            start = end;
        }
        self.results = Some(Results {
            date: today,
            scope: self.scope,
            priority: self.priority,
            tag: self.tag.clone(),
            exact_tag: self.exact_tag,
            query: self.query.clone(),
            indices,
            groups,
        });
        true
    }

    fn select_result(&mut self, today: NaiveDate) -> Option<usize> {
        let refresh = self.prepare_results(today);
        let results = self.results.as_ref().unwrap();
        let reveal = self.reveal.take();
        let key = |i: &usize| (self.items[*i].entry_id, self.items[*i].marker);
        if !refresh && reveal.is_none() && self.target.is_some() && !self.reset_scroll {
            return None;
        }
        let index = results
            .indices
            .iter()
            .map(key)
            .position(|pair| {
                if let Some(id) = reveal {
                    pair.0 == id && self.target.is_none_or(|v| v.0 != id || v == pair)
                } else {
                    Some(pair) == self.target
                }
            })
            .unwrap_or(0);
        self.target = results.indices.get(index).map(key);
        reveal.map(|_| index)
    }

    fn filtered(&self, today: NaiveDate) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let tag = self.tag.to_lowercase();
        let mut indices: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                if !self.scope.includes(t, today)
                    || (self.priority != 0 && t.priority != self.priority)
                    || (!tag.is_empty() && !matches_tag(t, &tag, self.exact_tag))
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let haystack = format!(
                    "{} {} {} {}",
                    t.title,
                    t.note,
                    t.tags.join(" "),
                    t.inherited_tags.join(" ")
                )
                .to_lowercase();
                query.split_whitespace().all(|word| {
                    word.strip_prefix('#')
                        .map_or_else(|| haystack.contains(word), |tag| matches_tag(t, tag, false))
                })
            })
            .map(|(i, _)| i)
            .collect();
        indices.sort_by_key(|i| {
            let t = &self.items[*i];
            (
                visible_due(t, today).unwrap_or(NaiveDate::MAX),
                t.priority,
                t.time.is_none(),
                t.time,
            )
        });
        indices
    }
}

// Keep the anchor in the note, but show only the most recent occurrence
// when earlier days were missed. The same date appears in the Markdown view.
pub(super) fn visible_due(task: &Task, today: NaiveDate) -> Option<NaiveDate> {
    let due = task.due?;
    Some(
        task.repeat
            .filter(|_| !task.done)
            .and_then(|r| r.latest(due, today))
            .unwrap_or(due),
    )
}

fn section(t: &Task, today: NaiveDate) -> &'static str {
    if t.done {
        return "Завершённые";
    }
    match visible_due(t, today).map(|d| (d - today).num_days()) {
        Some(n) if n < 0 => "Просрочено",
        Some(0) => "Сегодня",
        Some(1) => "Завтра",
        Some(_) => "Позже",
        None => "Без срока",
    }
}

fn when(due: Option<NaiveDate>, time: Option<NaiveTime>, today: NaiveDate) -> String {
    let mut label = task_date::label(due, today);
    if let Some(time) = time {
        label.push_str(&format!(", {}", time.format("%H:%M")));
    }
    label
}

enum Action {
    Select(usize),
    Toggle(usize),
    Edit(usize),
    Open(i64),
}

fn row(
    ui: &mut Ui,
    index: usize,
    t: &Task,
    today: NaiveDate,
    c: Palette,
    selected: bool,
) -> Option<Action> {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(area) {
        return None;
    }
    let area = area.shrink2(vec2(10., 0.));
    let id = Id::new(("task", t.entry_id, t.marker));
    let body = ui
        .interact(area, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let center = area.left_top() + vec2(20., 24.);
    let circle = ui
        .interact(
            Rect::from_center_size(center, Vec2::splat(33.)),
            id.with("done"),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if t.done {
            "Вернуть в работу"
        } else if t.repeat.is_some() {
            "Выполнить и перенести на следующую дату"
        } else {
            "Выполнить"
        });
    circle.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), t.done, &t.title)
    });
    let p = ui.painter();
    let hot = ui.rect_contains_pointer(area);
    if hot || body.has_focus() || selected {
        p.rect_filled(
            area.shrink2(vec2(0., 2.)),
            9,
            if selected { c.selected } else { c.hover },
        );
    }
    let ink = if t.done {
        c.muted
    } else {
        priority_color(t.priority, &c)
    };
    let fill = if t.done {
        c.muted
    } else {
        mix(
            c.panel,
            ink,
            if circle.hovered() {
                20
            } else if t.priority < 4 {
                7
            } else {
                0
            },
        )
    };
    p.circle(center, 9.5, fill, Stroke::new(1.6_f32, ink));
    if t.done || circle.hovered() {
        p.text(
            center,
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(14.),
            if t.done { c.panel } else { ink },
        );
    }
    let left = area.left() + 41.;
    let right = area.right() - 10.;
    if selected {
        p.rect_filled(
            Rect::from_min_size(
                area.left_top() + vec2(0., 10.),
                vec2(3., area.height() - 20.),
            ),
            2,
            c.accent,
        );
    }
    let heading = Rect::from_min_max(pos2(left, center.y - 11.), pos2(right, center.y + 11.));
    let title = if t.title.is_empty() {
        "Без названия"
    } else {
        &t.title
    };
    links::task_title(
        ui,
        heading,
        title,
        Target::Task(t.entry_id, t.marker),
        t.done,
        c,
    );
    let y = area.top() + 53.;
    let day = visible_due(t, today);
    let mut x = left;
    if day.is_some() {
        let color = if !t.done && day < Some(today) {
            c.red
        } else if !t.done && day == Some(today) {
            c.accent
        } else {
            c.muted
        };
        let repeat = if t.repeat.is_some() { icon::REPEAT } else { "" };
        let label = format!(
            "{} {} {repeat}",
            icon::CALENDAR_BLANK,
            when(day, t.time, today)
        );
        let date = Rect::from_min_max(pos2(left, y - 11.), pos2(right, y + 11.));
        let font = FontId::proportional(13.);
        x += p
            .layout_no_wrap(label.clone(), font.clone(), color)
            .size()
            .x
            + 8.;
        list::line(p, date, &label, font, color);
    }
    let source_area = Rect::from_min_max(pos2(x.min(right), y - 12.), pos2(right, y + 12.));
    let source = ui
        .interact(source_area, id.with("note"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("Показать в общей ленте · {}", t.note));
    if source_area.width() > 20. {
        list::line(
            p,
            source_area,
            &format!("{}  {}", icon::NOTE, t.note),
            FontId::proportional(12.5),
            if source.hovered() { c.accent } else { c.muted },
        );
    }
    if !selected {
        p.hline(left..=right, area.bottom(), Stroke::new(1_f32, c.line));
    }
    if circle.clicked() {
        Some(Action::Toggle(index))
    } else if source.clicked() {
        Some(Action::Open(t.entry_id))
    } else if body.double_clicked() {
        Some(Action::Edit(index))
    } else if body.clicked() {
        Some(Action::Select(index))
    } else {
        None
    }
}

pub(super) const SCOPES: [(Scope, &str); 5] = [
    (Scope::Active, "Задачи"),
    (Scope::Today, "Сегодня"),
    (Scope::Upcoming, "Предстоящие"),
    (Scope::Backlog, "Без срока"),
    (Scope::Done, "Выполненные"),
];

fn filters(view: &mut TaskView, ui: &mut Ui, c: Palette) {
    let title = SCOPES.iter().find(|(s, _)| *s == view.scope).unwrap().1;
    if list::results_header(ui, title, "Новая задача · Ctrl+N", |ui| {
        for (scope, title) in SCOPES {
            if ui.selectable_label(scope == view.scope, title).clicked() {
                view.scope = scope;
                view.reset_scroll = true;
            }
        }
        ui.separator();
        for (n, title) in [
            "Все приоритеты",
            "P1 · Срочный",
            "P2 · Высокий",
            "P3 · Средний",
            "P4 · Обычный",
        ]
        .iter()
        .enumerate()
        {
            if ui
                .selectable_value(&mut view.priority, n as u8, *title)
                .changed()
            {
                view.reset_scroll = true;
            }
        }
    }) {
        view.new_task(ui.ctx());
    }
    ui.add_space(7.);
    search(view, ui, ui.available_width(), c);
    if !view.tag.is_empty() || view.priority != 0 {
        ui.horizontal_wrapped(|ui| {
            if view.priority != 0
                && compact_button(ui, format!("P{}  {}", view.priority, icon::X)).clicked()
            {
                view.priority = 0;
                view.reset_scroll = true;
            }
            if !view.tag.is_empty()
                && compact_button(ui, format!("#{}  {}", view.tag, icon::X)).clicked()
            {
                view.tag.clear();
                view.reset_scroll = true;
            }
        });
    }
}

fn search(view: &mut TaskView, ui: &mut Ui, width: f32, c: Palette) {
    Frame::new()
        .fill(c.pale)
        .corner_radius(10)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(width - 20.);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icon::MAGNIFYING_GLASS)
                        .color(c.muted)
                        .size(17.),
                );
                if ui
                    .add(
                        TextEdit::singleline(&mut view.query)
                            .id(Id::new("task-search"))
                            .frame(false)
                            .font(FontId::proportional(14.))
                            .desired_width(width - 83.)
                            .min_size(vec2(0., 26.))
                            .vertical_align(Align::Center)
                            .hint_text("Поиск по задачам"),
                    )
                    .changed()
                {
                    view.reset_scroll = true;
                }
                if !view.query.is_empty()
                    && small_tool(ui, icon::X, "Очистить поиск", c.muted).clicked()
                {
                    view.query.clear();
                    view.reset_scroll = true;
                }
            });
        });
}

pub(super) fn edit_task(app: &mut App, ctx: &Context, task: Task) {
    if app.editing() || app.moving() || app.edit_tags {
        return;
    }
    let target = Target::Task(task.entry_id, task.marker);
    let draft = TaskDraft::from(&task);
    app.tasks.form = Some(Form::new(ctx, Some(task), draft));
    app.visit(target);
}

// The task index addresses individual checkboxes. Only the selected source
// needs a full entry body, even for a project with thousands of tasks.
pub(super) fn results(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let today = Local::now().date_naive();
    let width = list::results_width(app, ctx);
    let mut action = None;
    let editing = app.editing();
    let locked = app.lock_editor_navigation() || app.edit_tags;
    let view = &mut app.tasks;
    SidePanel::left("results")
        .exact_width(width)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(c.list))
        .show(ctx, |ui| {
            if locked {
                ui.disable();
            }
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 15,
                    bottom: 6,
                })
                .show(ui, |ui| filters(view, ui, c));
            let reveal = if editing {
                view.prepare_results(today);
                None
            } else {
                view.select_result(today)
            };
            if view.results.as_ref().unwrap().indices.is_empty() {
                ui.add_space(20.);
                ui.vertical_centered(|ui| {
                    ui.label(small(if view.items.is_empty() {
                        "Пока нет задач"
                    } else if view.scope == Scope::Active && view.open_count() == 0 {
                        "Все задачи выполнены"
                    } else {
                        "Нет подходящих задач"
                    }));
                    if view.open_count() > 0 && compact_button(ui, "Показать активные").clicked()
                    {
                        view.reset_filters();
                    }
                });
            }
            let mut list = ScrollArea::vertical()
                .id_salt("task-list")
                .auto_shrink([false, false]);
            if std::mem::take(&mut view.reset_scroll) {
                list = list.vertical_scroll_offset(0.);
            }
            list.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let results = view.results.as_ref().unwrap();
                for (label, range) in &results.groups {
                    let label = *label;
                    let group = &results.indices[range.clone()];
                    if view.scope == Scope::Active
                        || view.scope == Scope::Today
                        || view.scope == Scope::Upcoming
                    {
                        ui.add_space(13.);
                        ui.horizontal(|ui| {
                            ui.add_space(18.);
                            ui.label(bold(label, 14.).color(if label == "Просрочено" {
                                c.red
                            } else {
                                c.muted
                            }));
                            ui.label(small(group.len().to_string()).color(c.muted));
                        });
                        ui.add_space(4.);
                    }
                    let start = ui.cursor().min;
                    if let Some(index) = reveal.filter(|n| range.contains(n)) {
                        let at = start + vec2(0., (index - range.start) as f32 * ROW_HEIGHT);
                        ui.scroll_to_rect_animation(
                            Rect::from_min_size(at, vec2(1., ROW_HEIGHT)),
                            Some(Align::Center),
                            style::ScrollAnimation::none(),
                        );
                    }
                    let top = ui.clip_rect().top() - start.y;
                    let bottom = ui.clip_rect().bottom() - start.y;
                    let first = ((top / ROW_HEIGHT).floor() as usize).min(group.len());
                    let last = ((bottom / ROW_HEIGHT).ceil() as usize)
                        .min(group.len())
                        .max(first);
                    ui.add_space(first as f32 * ROW_HEIGHT);
                    for &i in &group[first..last] {
                        let t = &view.items[i];
                        let selected = view.target == Some((t.entry_id, t.marker));
                        if let Some(a) = row(ui, i, t, today, c, selected) {
                            action = Some(a);
                        }
                    }
                    ui.add_space((group.len() - last) as f32 * ROW_HEIGHT);
                }
            });
            list::divider(ui, 1, c);
        });
    if editing {
        return;
    }
    match action {
        Some(Action::Toggle(i)) => {
            let task = view.items[i].clone();
            app.toggle_task(&task);
            ctx.request_repaint();
        }
        Some(Action::Select(i)) => {
            let task = &view.items[i];
            view.target = Some((task.entry_id, task.marker));
            let target = Target::Task(task.entry_id, task.marker);
            app.visit(target);
        }
        Some(Action::Edit(i)) => {
            let task = view.items[i].clone();
            edit_task(app, ctx, task);
        }
        Some(Action::Open(id)) => app.open_task_note(id),
        None => {}
    }
    if app.page == Page::Tasks {
        if let Some((id, _)) = app.tasks.target {
            if app.rows.get(app.selected).is_none_or(|row| row.id != id)
                && !app.select_feed_entry(id)
            {
                app.tasks.target = None;
            }
        }
    }
}

pub(super) fn board(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let Some(task) = app.tasks.selected().cloned() else {
        CentralPanel::default()
            .frame(Frame::new().fill(c.panel))
            .show(ctx, |ui| {
                ui.add_space(ui.available_height() * 0.34);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icon::LIST_CHECKS).size(42.).color(c.muted));
                    ui.label(bold("Задачи", 21.));
                    ui.label(small("Начните строку с «- [ ] » или добавьте задачу."));
                    if compact_button(ui, "Добавить задачу").clicked() {
                        app.tasks.new_task(ctx);
                    }
                });
            });
        return;
    };
    if app
        .rows
        .get(app.selected)
        .and_then(|e| app.primary_task(e))
        .is_some_and(|t| (t.entry_id, t.marker) == (task.entry_id, task.marker))
    {
        editor::detail(app, ctx);
        return;
    }
    // Inline tasks retain the identity of their source note. They can be
    // completed and scheduled here without creating a second library entry.
    let target = Target::Task(task.entry_id, task.marker);
    let margin = (ctx.available_rect().width() * 0.085).clamp(22., 76.) as i8;
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(margin, 20)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(small("Пункт списка").color(c.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if tool(ui, icon::LINK, "Связать", c.muted).clicked() {
                        links::show(ctx, target);
                    }
                    if tool(ui, icon::PENCIL_SIMPLE, "Изменить задачу", c.muted).clicked()
                    {
                        edit_task(app, ctx, task.clone());
                    }
                });
            });
            ScrollArea::vertical().id_salt(target).show(ui, |ui| {
                ui.add_space(36.);
                use editor::task_view::{heading, Action};
                match heading(ui, &task, true) {
                    Some(Action::Toggle) => app.toggle_task(&task),
                    Some(Action::Edit) => edit_task(app, ctx, task.clone()),
                    Some(Action::Update(draft)) => properties::save(app, ctx, &task, &draft),
                    None => {}
                }
                if ui
                    .add(
                        Label::new(
                            RichText::new(format!(
                                "{}   {}   {}",
                                icon::NOTE,
                                task.note,
                                icon::ARROW_UP_RIGHT
                            ))
                            .color(c.accent),
                        )
                        .wrap()
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Открыть исходную запись")
                    .clicked()
                {
                    app.open_task_note(task.entry_id);
                }
                ui.add_space(14.);
                ui.horizontal_wrapped(|ui| {
                    for tag in task.tags.iter().chain(&task.inherited_tags) {
                        if tag_chip(ui, &format!("#{tag}")).clicked() {
                            app.tag_clicked(ctx, format!("#{tag}"));
                        }
                    }
                });
                links::related(ui, &app.links, target, 8);
            });
        });
}

struct Form {
    original: Option<Task>,
    draft: TaskDraft,
    tags: String,
    time: String,
    detected: Option<stash::natural::Parsed>,
    ignore_schedule: bool,
    // Preserve a chosen start date while switching individual weekdays.
    repeat_start: Option<NaiveDate>,
    month: NaiveDate,
    focus: bool,
    error: Option<String>,
}

fn clock(time: Option<NaiveTime>) -> String {
    time.map_or_else(String::new, |v| v.format("%H:%M").to_string())
}

impl Form {
    fn new(ctx: &Context, original: Option<Task>, draft: TaskDraft) -> Self {
        for name in ["task-title", "task-tags", "task-time"] {
            text_edit::TextEditState::default().store(ctx, Id::new(name));
        }
        Self {
            time: clock(draft.time),
            tags: draft
                .tags
                .iter()
                .map(|s| format!("#{s}"))
                .collect::<Vec<_>>()
                .join(" "),
            month: draft.due.unwrap_or_else(|| Local::now().date_naive()),
            ignore_schedule: original.is_some(),
            repeat_start: draft.due,
            original,
            draft,
            detected: None,
            focus: true,
            error: None,
        }
    }

    // Only remove the phrase when accepting its date, either explicitly or on save.
    fn apply_detection(&mut self) {
        if let Some(date) = self.detected.take() {
            self.draft.title = date.title;
            self.draft.due = Some(date.due);
            self.draft.repeat = date.repeat;
            self.time = clock(date.time);
            self.ignore_schedule = false;
        }
    }

    fn result(&self) -> anyhow::Result<TaskDraft> {
        let mut d = self.draft.clone();
        d.tags = parse_tags(&self.tags);
        if let Some(p) = &self.detected {
            anyhow::ensure!(
                !stash::tags::rewrite(&p.title, |_| Some(String::new()))
                    .trim()
                    .is_empty(),
                "Введите название задачи"
            );
            d.title = p.title.clone();
            d.due = Some(p.due);
            d.repeat = p.repeat;
            d.time = p.time;
        } else {
            d.time = if self.time.trim().is_empty() {
                None
            } else {
                Some(
                    NaiveTime::parse_from_str(self.time.trim(), "%H:%M").map_err(|_| {
                        anyhow::anyhow!("Укажите время в формате ЧЧ:ММ, например 10:30")
                    })?,
                )
            };
        }
        Ok(d)
    }

    fn visible_due(&self, today: NaiveDate) -> Option<NaiveDate> {
        if let Some(p) = &self.detected {
            return Some(p.due);
        }
        let day = self.draft.due?;
        Some(
            self.draft
                .repeat
                .and_then(|r| r.latest(day, today))
                .unwrap_or(day),
        )
    }

    fn set_day(&mut self, due: Option<NaiveDate>) {
        self.apply_detection();
        self.repeat_start = due;
        properties::set_day(&mut self.draft, due);
        if due.is_none() {
            self.time.clear();
        }
        self.error = None;
    }

    fn set_repeat(&mut self, repeat: Option<Repeat>, now: NaiveDateTime) {
        let visible = self.visible_due(now.date());
        self.apply_detection();
        self.draft.time = NaiveTime::parse_from_str(self.time.trim(), "%H:%M").ok();
        properties::set_repeat(&mut self.draft, self.repeat_start, visible, repeat, now);
        self.error = None;
    }

    fn fields(&mut self, ui: &mut Ui, tags: &[(String, usize)], c: Palette) {
        let now = Local::now().naive_local();
        let today = now.date();
        let width = ui.available_width();
        let title = if self.original.is_some() {
            "Изменить задачу"
        } else {
            "Новая задача"
        };
        ui.label(bold(title, 21.));
        ui.add_space(3.);
        let id = Id::new("task-title");
        let ignore = self.ignore_schedule;
        let input = suggest::field(
            ui,
            id,
            &mut self.draft.title,
            suggest::Source::TaskTitle,
            tags,
            |ui, title| {
                let mut layouter = |ui: &Ui, text: &str, _: f32| {
                    let spans = if ignore {
                        Vec::new()
                    } else {
                        stash::natural::preview(text, now)
                            .map(|p| p.spans)
                            .unwrap_or_default()
                    };
                    task_input::highlight(
                        ui,
                        text,
                        f32::INFINITY,
                        FontId::proportional(16.5),
                        &spans,
                    )
                };
                TextEdit::singleline(title)
                    .id(id)
                    .hint_text("Завтра в 10:00 созвон с коллегой")
                    .font(FontId::proportional(16.5))
                    .layouter(&mut layouter)
                    .desired_width(width)
                    .margin(Margin::symmetric(8, 9))
                    .show(ui)
            },
        );
        if std::mem::take(&mut self.focus) {
            input.request_focus();
        }
        if input.changed() {
            self.error = None;
            self.ignore_schedule = false;
            self.detected = stash::natural::preview(&self.draft.title, now);
            if let Some(p) = &mut self.detected {
                // A manual repetition survives typing a clock time into the title.
                if let Some(rule) = self.draft.repeat.filter(|_| p.repeat.is_none()) {
                    p.repeat = Some(rule);
                    p.due = rule.on_or_after(p.due).unwrap_or(p.due);
                }
            }
        }
        if let Some(parsed) = &self.detected {
            let label = when(Some(parsed.due), parsed.time, today);
            let name = if let Some(rule) = parsed.repeat {
                rule.label()
            } else if parsed.time.is_some() {
                "Напоминание".into()
            } else {
                "Срок".into()
            };
            if tag_chip(
                ui,
                &format!("{}  {name} · {label}   {}", icon::CALENDAR_CHECK, icon::X),
            )
            .on_hover_text("Оставить дату в тексте")
            .clicked()
            {
                self.detected = None;
                self.ignore_schedule = true;
            }
        }
        ui.horizontal(|ui| {
            editor::tag_field(
                ui,
                Id::new("task-tags"),
                &mut self.tags,
                width - 38.,
                c,
                tags,
                true,
            );
        });
        if let Some(original) = &self.original {
            if !original.inherited_tags.is_empty() {
                ui.add(
                    Label::new(small(format!(
                        "Из заметки   #{}",
                        original.inherited_tags.join("  #")
                    )))
                    .truncate(),
                );
            }
        }
        ui.horizontal(|ui| {
            let mut due = self.visible_due(today);
            let date = button(
                ui,
                format!("{}  {}", icon::CALENDAR_BLANK, task_date::label(due, today)),
            );
            let id = date.id.with("task-calendar");
            if date.clicked() {
                self.month = due.unwrap_or(today);
                ui.memory_mut(|m| m.toggle_popup(id));
            }
            properties::attached(ui, id, &date, |ui| {
                ui.set_width(290.);
                if task_date::picker(ui, &mut due, &mut self.month, today) {
                    self.set_day(due);
                    ui.memory_mut(|m| m.close_popup());
                }
            });
            ui.add_space(5.);
            ui.label(RichText::new(icon::BELL).size(18.).color(c.muted))
                .on_hover_text("Время напоминания");
            let mut time = self
                .detected
                .as_ref()
                .map(|p| clock(p.time))
                .unwrap_or_else(|| self.time.clone());
            let response = ui.add(
                TextEdit::singleline(&mut time)
                    .id(Id::new("task-time"))
                    .desired_width(64.)
                    .hint_text("ЧЧ:ММ")
                    .char_limit(5)
                    .margin(Margin::symmetric(8, 6)),
            );
            if response.changed() {
                self.apply_detection();
                self.time = time;
                if self.draft.repeat.is_some()
                    && NaiveTime::parse_from_str(self.time.trim(), "%H:%M").is_ok()
                {
                    self.set_repeat(self.draft.repeat, now);
                } else if !self.time.is_empty() {
                    self.draft.due.get_or_insert(today);
                }
                self.error = None;
            }
            if (!self.time.is_empty() || self.detected.as_ref().is_some_and(|p| p.time.is_some()))
                && small_tool(ui, icon::X, "Убрать напоминание", c.muted).clicked()
            {
                self.apply_detection();
                self.time.clear();
            }
        });
        let mut repeat = self
            .detected
            .as_ref()
            .map_or(self.draft.repeat, |p| p.repeat);
        if task_repeat::picker(ui, &mut repeat, self.visible_due(today).unwrap_or(today)) {
            self.set_repeat(repeat, now);
        }
        ui.horizontal(|ui| {
            ui.label(small("Приоритет"));
            for (p, name) in [
                (1, "Срочный"),
                (2, "Высокий"),
                (3, "Средний"),
                (4, "Обычный"),
            ] {
                let active = self.draft.priority == p;
                let ink = priority_color(p, &c);
                let mut control =
                    Button::new(RichText::new(format!("{} P{p}", icon::FLAG)).color(ink))
                        .min_size(vec2(62., 30.))
                        .corner_radius(8);
                if active {
                    control = control
                        .fill(mix(c.panel, ink, 13))
                        .stroke(Stroke::new(1_f32, ink));
                }
                if ui
                    .add(control)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(name)
                    .clicked()
                {
                    self.draft.priority = p;
                }
            }
        });
    }
}

pub(super) fn dialog(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let mut form = app.tasks.form.take().unwrap();
    let popup_open = ctx.memory(|m| m.any_popup_open());
    let esc = !popup_open
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        && !dismiss_suggestions(ctx);
    let mut cancel = false;
    let mut save = false;
    Modal::new(Id::new("edit-task"))
        .frame(border(c).corner_radius(16).inner_margin(18))
        .show(ctx, |ui| {
            ui.set_width(558.);
            if ctx.screen_rect().height() < 500. {
                ui.spacing_mut().item_spacing.y = 4.;
            }
            form.fields(ui, &app.catalog.tags, c);
            if let Some(error) = &form.error {
                ui.colored_label(c.red, error);
            }
            ui.add_space(5.);
            ui.separator();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if form.original.is_some() {
                    "Сохранить"
                } else {
                    "Добавить задачу"
                };
                save = primary(ui, label).clicked()
                    || !popup_open
                        && ctx.input_mut(|i| {
                            i.consume_key(Modifiers::CTRL, Key::Enter)
                                || i.consume_key(Modifiers::NONE, Key::Enter)
                        });
                cancel = button(ui, "Отмена").clicked() || esc;
            });
        });
    if save && !cancel {
        match form
            .result()
            .and_then(|draft| app.save_task(form.original.as_ref(), &draft))
        {
            Ok(id) => {
                if form.original.is_none() {
                    let view = &mut app.tasks;
                    if !view
                        .filtered(Local::now().date_naive())
                        .iter()
                        .any(|i| view.items[*i].entry_id == id)
                    {
                        view.reset_filters();
                    }
                    view.target = None;
                    view.reveal = Some(id);
                }
                ctx.request_repaint();
                return;
            }
            Err(err) => form.error = Some(err.to_string()),
        }
    }
    if !cancel {
        app.tasks.form = Some(form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stash::store::tasks::parse;

    #[test]
    fn sidebar_overdue_follows_visible_occurrences_clock_and_midnight() {
        let mut view = TaskView::default();
        view.replace(parse(
            8,
            concat!(
                "- [ ] Старое @due(2025-12-31)\n",
                "- [ ] Весь день @due(2026-01-01)\n",
                "- [ ] Встреча @due(2026-01-01T10:00)\n",
                "- [ ] Повтор @due(2025-12-01T11:00) @repeat(mo,tu,we,th,fr,sa,su)\n",
                "- [ ] Завтра @due(2026-01-02)\n",
                "- [ ] Без срока\n",
                "- [x] Готово @due(2025-10-01)\n",
            ),
            &[],
        ));
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let at = |h, m| today.and_hms_opt(h, m, 0).unwrap();
        let midnight = today.succ_opt().unwrap().and_time(NaiveTime::MIN);
        let mut due = |now| view.deadlines.overdue(&view.items, now);
        assert_eq!(due(at(10, 0)), (1, Some(at(10, 0))));
        assert_eq!(due(at(10, 1)), (2, Some(at(11, 0))));
        assert_eq!(due(at(12, 0)), (3, Some(midnight)));
        assert_eq!(due(at(9, 0)), (1, Some(at(10, 0))));
        assert_eq!(due(midnight).0, 3);
        view.replace(parse(8, "- [ ] Новая задача", &[]));
        assert_eq!(view.deadlines.overdue(&view.items, midnight).0, 0);
    }

    #[test]
    fn sidebar_cache_tracks_date_tag_exact_mode_and_replacement() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let tomorrow = today.succ_opt().unwrap();
        let mut view = TaskView::default();
        view.replace(parse(
            7,
            concat!(
                "- [ ] Звонок #Проект/Код @due(2026-01-02)\n",
                "- [ ] План #Проект\n",
                "- [x] Сдано #Проект\n",
                "- [ ] Дом #Дом\n"
            ),
            &["Команда/Общий".into()],
        ));
        assert_eq!(view.open_count(), 3);
        assert_eq!(view.scope_count_on(Scope::Today, "проект", today), 0);
        assert_eq!(view.scope_count_on(Scope::Upcoming, "проект", today), 1);
        assert_eq!(view.scope_count_on(Scope::Today, "проект", tomorrow), 1);
        assert_eq!(view.scope_count_on(Scope::Done, "проект", tomorrow), 1);
        assert_eq!(view.scope_count_on(Scope::Active, "команда", tomorrow), 3);
        assert_eq!(view.scope_count_on(Scope::Active, "проект", tomorrow), 2);
        view.exact_tag = true;
        assert_eq!(view.scope_count_on(Scope::Active, "проект", tomorrow), 1);
        assert_eq!(view.scope_count_on(Scope::Backlog, "проект", tomorrow), 1);
        view.replace(parse(7, "- [x] План #Проект", &[]));
        assert_eq!(view.scope_count_on(Scope::Backlog, "проект", tomorrow), 0);
        assert_eq!(view.open_count(), 0);
    }

    #[test]
    fn entry_lookup_keeps_markers_ordered_and_handles_gaps() {
        let mut view = TaskView::default();
        let mut items = parse(3, "- [ ] Первый\n- [x] Второй", &[]);
        items.reverse();
        items.extend(parse(9, "- [ ] Другой", &[]));
        view.replace(items);
        let tasks = view.for_entry(3);
        assert_eq!(tasks.len(), 2);
        assert!(tasks[0].marker < tasks[1].marker);
        assert_eq!(view.for_entry(9).len(), 1);
        for id in [1, 4, 10] {
            assert!(view.for_entry(id).is_empty());
        }
        view.replace(Vec::new());
        assert!(view.for_entry(3).is_empty());
    }

    #[test]
    fn sidebar_counts_and_new_tasks_share_the_selected_scope_and_tag() {
        let today = Local::now().date_naive();
        let mut view = TaskView::default();
        view.replace(parse(
            1,
            &format!(
                "- [ ] Тест #Работа/Код @due({today})\n\
                 - [ ] Вчера #Работа @due({})\n\
                 - [ ] Позже #Работа @due({})\n\
                 - [x] Готово #Работа\n\
                 - [ ] Разобрать #Работа/Планы\n\
                 - [ ] Покупки #Дом\n",
                today.pred_opt().unwrap(),
                today.succ_opt().unwrap(),
            ),
            &["Общий/Проект".into()],
        ));
        view.toggle_tag("работа");
        view.query = "старый запрос".into();
        view.priority = 1;
        assert_eq!(view.scope_count(Scope::Active, &view.tag), 4);
        assert_eq!(view.scope_count(Scope::Today, &view.tag), 2);
        assert_eq!(view.scope_count(Scope::Backlog, &view.tag), 1);
        view.set_scope(Scope::Backlog);
        assert_eq!(view.scope(), Scope::Backlog);
        assert_eq!(view.filtered(today), [4]);
        let ctx = Context::default();
        view.new_task(&ctx);
        let draft = view.form.take().unwrap().draft;
        assert!(draft.due.is_none());
        assert_eq!(draft.tags, ["работа"]);
        view.set_scope(Scope::Today);
        assert_eq!(view.filtered(today), [1, 0]);
        view.new_task(&ctx);
        assert_eq!(view.form.take().unwrap().draft.due, Some(today));
        view.toggle_tag("Общий");
        view.set_scope(Scope::Backlog);
        assert_eq!(view.scope_count(Scope::Backlog, &view.tag), 2);
        assert_eq!(view.filtered(today), [4, 5]);
        view.reset_filters();
        assert_eq!(view.scope(), Scope::Active);
        assert!(view.tag.is_empty());
    }

    #[test]
    fn compact_task_filters_fit_the_smallest_panel() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut view = TaskView::default();
        let width = 222.;
        view.priority = 2;
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 180.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    filters(&mut view, ui, palette(ctx));
                });
            },
        );
        let labels = out
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                Shape::Text(t) => {
                    assert!(t.pos.x + t.galley.size().x <= width);
                    Some(t.galley.text())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(labels.iter().any(|s| s.contains("P2")));
        assert!(labels.contains(&"Задачи"));
        assert!(ctx.read_response(Id::new("task-search")).is_some());
    }

    #[test]
    fn scope_priority_search_and_nested_tags_combine_on_each_checkbox() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let mut view = TaskView::default();
        view.replace(parse(
            1,
            concat!(
                "# Релиз\n",
                "- [ ] Тест #Работа/Код @due(2026-01-02T10:00) @p1\n",
                "- [ ] Тест #Дом @due(2025-12-31) @p1\n",
                "- [ ] Тест #Работа @due(2026-01-01) @p2\n",
                "- [x] Сдано #Работа\n",
                "- [ ] Идеи\n"
            ),
            &["общий".into()],
        ));
        assert_eq!(view.filtered(today), [1, 2, 0, 4]);
        view.toggle_tag("работа");
        assert_eq!(view.filtered(today), [2, 0]);
        view.scope = Scope::Today;
        assert_eq!(view.filtered(today), [2]);
        view.toggle_tag("Работа");
        assert_eq!(view.filtered(today), [1, 2]);
        view.query = "тест #Общий".into();
        view.priority = 1;
        assert_eq!(view.filtered(today), [1]);
        view.scope = Scope::Upcoming;
        assert_eq!(view.filtered(today), [0]);
        view.reset_filters();
        view.scope = Scope::Done;
        assert_eq!(view.filtered(today), [3]);
    }
}
