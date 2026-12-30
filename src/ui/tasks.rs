//! Planner index and task editing helpers.
pub(super) use super::theme::planner as palette;
use super::*;
use crate::{
    app::parse_tags,
    store::tasks::{Slot, Task, TaskDraft},
};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use stash::{
    recurrence::Repeat,
    store::{
        links::Target,
        planner::{Location, Planner},
    },
};
use std::{cell::RefCell, cmp::Reverse};
use theme::mix;

mod board;
pub(super) use board::board;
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
    Inbox,
    Today,
    Upcoming,
    Backlog,
    Someday,
    Done,
    Place(i64),
}

impl Scope {
    fn index(self) -> usize {
        match self {
            Self::Active | Self::Place(_) => 0,
            Self::Inbox => 1,
            Self::Today => 2,
            Self::Upcoming => 3,
            Self::Backlog => 4,
            Self::Someday => 5,
            Self::Done => 6,
        }
    }

    fn bucket(task: &Task, today: NaiveDate) -> Self {
        match plan_date(task, today) {
            _ if task.done => Self::Done,
            Some(due) if due <= today => Self::Today,
            Some(_) => Self::Upcoming,
            None => match task.slot {
                Slot::Anytime => Self::Backlog,
                Slot::Someday => Self::Someday,
                _ => Self::Inbox,
            },
        }
    }

    fn includes(self, task: &Task, today: NaiveDate) -> bool {
        if matches!(self, Self::Active | Self::Place(_)) {
            !task.done
        } else {
            self == Self::bucket(task, today)
        }
    }
}

pub(super) fn matches_tag(task: &Task, key: &str, exact: bool) -> bool {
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
    by_scope: [usize; SCOPES.len()],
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
                let Some(due) = task.deadline.or_else(|| visible_due(task, today)) else {
                    continue;
                };
                if due < today {
                    self.earlier += 1;
                } else if due == today && task.deadline.is_none() {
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

// Only the master task snapshot, a filter change, or midnight invalidates
// the order. Hover and scrolling should do no parsing or sorting.
struct Results {
    date: NaiveDate,
    scope: Scope,
    show_completed: bool,
    priority: u8,
    tag: String,
    exact_tag: bool,
    query: String,
    indices: Vec<usize>,
    groups: Vec<(Section, std::ops::Range<usize>)>,
    // Positions in the filtered list, ordered by reminder time.
    schedule: Vec<usize>,
}

#[derive(Default)]
pub struct TaskView {
    results: Option<std::sync::Arc<Results>>,
    selected_index: Option<usize>,
    collapsed: bool,
    items: Vec<Task>,
    open: usize,
    sidebar: RefCell<SidebarCounts>,
    deadlines: Deadlines,
    scope: Scope,
    show_completed: bool,
    query: String,
    pub(crate) tag: String,
    pub(crate) exact_tag: bool,
    priority: u8,
    form: Option<Form>,
    detail: Option<board::Detail>,
    input: Option<board::Inline>,
    composer: Option<board::Composer>,
    heading: Option<board::Heading>,
    reset_scroll: bool,
    reveal: Option<i64>,
    target: Option<(i64, usize)>,
}

impl TaskView {
    pub(crate) fn replace_in(&mut self, mut items: Vec<Task>, planner: &Planner) {
        // Filing an undated inbox item in a project takes it out of the
        // Inbox. Removing the placement restores the original slot.
        for item in &mut items {
            if item.slot == Slot::Inbox
                && item.due.is_none()
                && planner.location(item.entry_id).is_some()
            {
                item.slot = Slot::Anytime;
            }
        }
        self.replace(items);
    }

    pub(crate) fn replace(&mut self, mut items: Vec<Task>) {
        // The store already supplies this order. Keep it even for a merged
        // snapshot so entry lookups and Markdown marker searches can bisect.
        items.sort_unstable_by_key(|task| (Reverse(task.entry_id), task.marker));
        self.open = items.iter().filter(|task| !task.done).count();
        *self.sidebar.get_mut() = SidebarCounts::default();
        self.deadlines.date = None;
        self.items = items;
        self.detail = None;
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

    pub(super) fn items(&self) -> &[Task] {
        &self.items
    }

    pub(crate) fn first_for_entry(&self, id: i64) -> Option<&Task> {
        self.entry_tasks(id).first()
    }

    pub(crate) fn current_target(&self) -> Option<Target> {
        self.target.map(|(id, marker)| Target::Task(id, marker))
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
    pub(crate) fn today(&mut self) {
        self.tag.clear();
        self.set_scope(Scope::Today);
    }

    pub(crate) fn show_place(&mut self, id: i64) {
        self.tag.clear();
        self.set_scope(Scope::Place(id));
    }

    pub(crate) fn restore_place(&mut self, place: i64, id: i64, marker: usize) {
        if let Some(done) = self
            .entry_tasks(id)
            .iter()
            .find(|task| task.marker == marker)
            .map(|t| t.done)
        {
            self.show_place(place);
            self.show_completed = done;
            self.reveal = Some(id);
            self.target = Some((id, marker));
        }
    }

    pub(crate) fn place(&self) -> Option<i64> {
        if let Scope::Place(id) = self.scope {
            Some(id)
        } else {
            None
        }
    }

    pub(super) fn set_scope(&mut self, scope: Scope) {
        self.detail = None;
        self.composer = None;
        self.heading = None;
        self.target = None;
        self.selected_index = None;
        self.collapsed = false;
        self.results = None;
        self.reveal = None;
        self.exact_tag = false;
        self.scope = scope;
        self.show_completed = false;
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
                counts.by_scope[bucket.index()] += 1;
                counts.by_scope[Scope::Active.index()] += usize::from(!task.done);
            }
        }
        counts.by_scope[scope.index()]
    }

    pub(crate) fn show_target(&mut self, id: i64, marker: usize) {
        self.reset_filters();
        if let Some(task) = self.entry_tasks(id).iter().find(|t| t.marker == marker) {
            self.scope = Scope::bucket(task, Local::now().date_naive());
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

    pub(crate) fn new_draft(&self) -> TaskDraft {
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
        draft.slot = match self.scope {
            Scope::Backlog | Scope::Place(_) => Slot::Anytime,
            Scope::Someday => Slot::Someday,
            _ => Slot::Inbox,
        };
        draft
    }

    #[cfg(test)]
    pub(crate) fn new_task(&mut self, ctx: &Context) {
        self.form = Some(Form::new(ctx, None, self.new_draft()));
    }

    fn prepare_results(&mut self, today: NaiveDate, planner: &Planner) -> bool {
        if self.results.as_ref().is_some_and(|r| {
            r.date == today
                && r.scope == self.scope
                && r.show_completed == self.show_completed
                && r.tag == self.tag
                && r.priority == self.priority
                && r.exact_tag == self.exact_tag
                && r.query == self.query
        }) {
            return false;
        }
        let mut indices = self.filtered(today);
        let mut groups = Vec::new();
        if let Some(place) = self.place() {
            // Empty headings remain visible. Preserve the user-defined order.
            let mut by_section = std::collections::HashMap::<_, Vec<_>>::new();
            for index in indices.drain(..) {
                if let Some(loc) = planner
                    .location(self.items[index].entry_id)
                    .filter(|p| p.place == place)
                {
                    by_section.entry(loc.section).or_default().push(index);
                }
            }
            for id in std::iter::once(None).chain(
                planner
                    .sections
                    .iter()
                    .filter(|s| s.project == place)
                    .map(|s| Some(s.id)),
            ) {
                let start = indices.len();
                if let Some(members) = by_section.remove(&id) {
                    indices.extend(members);
                }
                groups.push((Section::Heading(id), start..indices.len()));
            }
        } else {
            let mut start = 0;
            for items in indices
                .chunk_by(|a, b| section(&self.items[*a], today) == section(&self.items[*b], today))
            {
                let end = start + items.len();
                groups.push((section(&self.items[items[0]], today), start..end));
                start = end;
            }
        }
        let mut schedule = Vec::new();
        if self.scope == Scope::Today {
            for (position, &index) in indices.iter().enumerate() {
                let task = &self.items[index];
                if task.time.is_some() && visible_due(task, today) == Some(today) {
                    schedule.push(position);
                }
            }
            schedule.sort_by_key(|&position| self.items[indices[position]].time);
        }
        self.results = Some(std::sync::Arc::new(Results {
            schedule,
            date: today,
            scope: self.scope,
            show_completed: self.show_completed,
            priority: self.priority,
            tag: self.tag.clone(),
            exact_tag: self.exact_tag,
            query: self.query.clone(),
            indices,
            groups,
        }));
        true
    }

    pub(crate) fn focus_search(&mut self, ctx: &Context) {
        self.reset_scroll = true;
        ctx.memory_mut(|m| m.request_focus(Id::new("task-search")));
    }

    fn navigate_rows(&mut self, ctx: &Context) -> bool {
        let Some(results) = &self.results else {
            return false;
        };
        if results.indices.is_empty() || self.heading.is_some() || self.composer.is_some() {
            return false;
        }
        let key = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if let Some((id, _)) = self.target.filter(|_| self.collapsed) {
            if key(Key::Enter) {
                self.collapsed = false;
                self.reveal = Some(id);
                return true;
            }
        }
        let current = self.target.and(self.selected_index);
        let last = results.indices.len() - 1;
        let index = if key(Key::ArrowDown) {
            current.map_or(0, |i| i.saturating_add(1).min(last))
        } else if key(Key::ArrowUp) {
            current.map_or(last, |i| i.saturating_sub(1).min(last))
        } else {
            return false;
        };
        let task = &self.items[results.indices[index]];
        self.collapsed = true;
        self.target = Some((task.entry_id, task.marker));
        self.selected_index = Some(index);
        self.detail = None;
        self.reveal = Some(task.entry_id);
        true
    }

    fn select_result(&mut self, today: NaiveDate, planner: &Planner) -> Option<usize> {
        let refresh = self.prepare_results(today, planner);
        let results = self.results.as_ref().unwrap();
        let reveal = self.reveal.take();
        let key = |i: &usize| (self.items[*i].entry_id, self.items[*i].marker);
        if self.reset_scroll
            && !self.query.is_empty()
            && reveal.is_none()
            && results.indices.len() == 1
        {
            self.target = Some(key(&results.indices[0]));
            self.selected_index = Some(0);
            self.collapsed = false;
            return None;
        }
        if reveal.is_none() && (self.target.is_none() || !refresh && !self.reset_scroll) {
            return None;
        }
        // Keyboard navigation already knows the row. Avoid rescanning a
        // long list when only the selection and scroll position changed.
        if !refresh && reveal.is_some() {
            if let Some(index) = self.selected_index {
                let current = results.indices.get(index).map(key);
                if current == self.target && current.map(|pair| pair.0) == reveal {
                    return Some(index);
                }
            }
        }
        let index = results.indices.iter().map(key).position(|pair| {
            if let Some(id) = reveal {
                pair.0 == id && self.target.is_none_or(|v| v.0 != id || v == pair)
            } else {
                Some(pair) == self.target
            }
        });
        self.selected_index = index;
        self.target = index.map(|i| key(&results.indices[i]));
        reveal.and(index)
    }

    fn filtered(&self, today: NaiveDate) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let tag = self.tag.to_lowercase();
        let mut indices: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                let completed_here = self.place().is_some() && self.show_completed && t.done;
                if (!completed_here && !self.scope.includes(t, today))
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
        indices.sort_by_cached_key(|i| {
            let t = &self.items[*i];
            (
                section(t, today),
                plan_date(t, today),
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

// A deadline can bring a task forward, but never pushes a planned day back.
fn plan_date(task: &Task, today: NaiveDate) -> Option<NaiveDate> {
    visible_due(task, today)
        .into_iter()
        .chain(task.deadline)
        .min()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Heading(Option<i64>),
    Late,
    Today,
    Evening,
    Future(NaiveDate),
    Inbox,
    Anytime,
    Someday,
    Journal(Reverse<Option<NaiveDate>>),
}

fn section(t: &Task, today: NaiveDate) -> Section {
    match Scope::bucket(t, today) {
        Scope::Done => Section::Journal(Reverse(t.completed)),
        Scope::Today
            if t.deadline
                .or_else(|| visible_due(t, today))
                .is_some_and(|d| d < today) =>
        {
            Section::Late
        }
        Scope::Today if t.slot == Slot::Evening => Section::Evening,
        Scope::Today => Section::Today,
        Scope::Upcoming => Section::Future(plan_date(t, today).unwrap()),
        Scope::Backlog => Section::Anytime,
        Scope::Someday => Section::Someday,
        _ => Section::Inbox,
    }
}

fn when(due: Option<NaiveDate>, time: Option<NaiveTime>, today: NaiveDate) -> String {
    let mut label = task_date::label(due, today);
    if let Some(time) = time {
        label.push_str(&format!(", {}", time.format("%H:%M")));
    }
    label
}

pub(super) const SCOPES: [(Scope, &str); 7] = [
    (Scope::Active, "Задачи"),
    (Scope::Inbox, "Входящие"),
    (Scope::Today, "Сегодня"),
    (Scope::Upcoming, "Предстоящие"),
    (Scope::Backlog, "В любое время"),
    (Scope::Someday, "Когда-нибудь"),
    (Scope::Done, "Журнал"),
];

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
    fn reminder_schedule_uses_today_and_the_filtered_tasks_in_clock_order() {
        let mut view = TaskView::default();
        let day = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        view.replace(parse(
            1,
            concat!(
                "- [ ] Вечер #дом @due(2026-12-30T20:00) @p1\n",
                "- [ ] Сдано @due(2026-12-30)\n",
                "- [x] Готово @due(2026-12-30T07:00)\n",
                "- [ ] Вчера @due(2026-12-29T07:00)\n",
                "- [ ] Завтра @due(2026-12-31T07:00)\n",
                "- [ ] Утро #офис @due(2026-12-30T08:00)\n"
            ),
            &[],
        ));
        let planner = Planner::default();
        let schedule = |view: &TaskView| {
            let results = view.results.as_ref().unwrap();
            results
                .schedule
                .iter()
                .map(|i| view.items[results.indices[*i]].title.clone())
                .collect::<Vec<_>>()
        };
        view.today();
        view.prepare_results(day, &planner);
        assert_eq!(schedule(&view), ["Утро", "Вечер"]);
        view.toggle_tag("дом");
        view.prepare_results(day, &planner);
        assert_eq!(schedule(&view), ["Вечер"]);
        view.prepare_results(day.succ_opt().unwrap(), &planner);
        assert!(schedule(&view).is_empty());
    }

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
    fn deadlines_do_not_replace_reminders_or_cause_early_overdue_counts() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 14).unwrap();
        let mut view = TaskView::default();
        view.replace(parse(
            2,
            concat!(
                "- [ ] Запланировано @due(2026-01-14T10:00) @deadline(2026-01-16)\n",
                "- [ ] Крайний срок @deadline(2026-01-13)\n",
                "- [ ] Вечер @due(2026-01-14T19:00) @slot(evening)\n",
                "- [ ] Разобрать\n",
                "- [ ] Почитать @slot(someday)\n",
                "- [ ] Согласовать @slot(anytime)\n"
            ),
            &[],
        ));
        assert_eq!(view.scope_count_on(Scope::Today, "", today), 3);
        for scope in [Scope::Inbox, Scope::Backlog, Scope::Someday] {
            assert_eq!(view.scope_count_on(scope, "", today), 1);
        }
        let noon = today.and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(view.deadlines.overdue(&view.items, noon).0, 1);
        assert_eq!(view.next_time(None), today.and_hms_opt(10, 0, 0));
        assert_eq!(view.next_time(Some(noon)), today.and_hms_opt(19, 0, 0));
        view.set_scope(Scope::Today);
        assert_eq!(view.filtered(today), [1, 0, 2]);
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
        assert_eq!(view.scope_count_on(Scope::Inbox, "проект", tomorrow), 1);
        view.replace(parse(7, "- [x] План #Проект", &[]));
        assert_eq!(view.scope_count_on(Scope::Inbox, "проект", tomorrow), 0);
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
                 - [ ] Разобрать #Работа/Планы @slot(anytime)\n\
                 - [ ] Покупки #Дом @slot(anytime)\n",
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
        view.query = "Утренняя".into();
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 180.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    board::header(&mut view, ui, palette(ctx), &Planner::default(), &[]);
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
