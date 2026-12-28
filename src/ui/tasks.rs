//! Task view and editor. Each item refers to a checkbox in a saved note.
use super::*;
use crate::{
    app::parse_tags,
    store::tasks::{Task, TaskDraft},
};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use stash::recurrence::Repeat;
use std::{cell::RefCell, cmp::Reverse};
use theme::mix;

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

#[derive(Default)]
pub struct TaskView {
    items: Vec<Task>,
    open: usize,
    sidebar: RefCell<SidebarCounts>,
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
        self.items = items;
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

    pub(crate) fn for_entry(&self, id: i64) -> Vec<&Task> {
        self.entry_tasks(id).iter().collect()
    }

    pub(crate) fn open_count(&self) -> usize {
        self.open
    }

    pub(super) fn scope(&self) -> Scope {
        self.scope
    }

    // Sidebar navigation resets local filters while keeping the shared tag.
    // Tabs inside the task list refine the existing search.
    pub(super) fn set_scope(&mut self, scope: Scope) {
        self.target = None;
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

    pub(crate) fn show_saved(&mut self, id: i64) {
        self.reset_filters();
        if self.entry_tasks(id).iter().all(|t| t.done) {
            self.scope = Scope::Done;
        }
        self.reveal = Some(id);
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
    Tag(String),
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
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.), Sense::hover());
    if !ui.is_rect_visible(area) {
        return None;
    }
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
    let day = visible_due(t, today);
    let due = when(day, t.time, today);
    let late = day.is_some_and(|d| {
        d < today || (d == today && t.time.is_some_and(|v| v < Local::now().time()))
    });
    let date_color = if t.done {
        c.muted
    } else if late {
        c.red
    } else if day == Some(today) {
        c.accent
    } else {
        c.muted
    };
    let date_rect = if day.is_some() {
        p.text(
            pos2(right, center.y),
            Align2::RIGHT_CENTER,
            format!("{}  {due}", icon::CALENDAR_BLANK),
            FontId::proportional(13.),
            date_color,
        )
    } else {
        Rect::from_min_size(pos2(right, center.y), Vec2::ZERO)
    };
    let heading = Rect::from_min_max(
        pos2(left, center.y - 11.),
        pos2(date_rect.left() - 14., center.y + 11.),
    );
    let title = if t.title.is_empty() {
        "Без названия"
    } else {
        &t.title
    };
    let target = stash::store::links::Target::Task(t.entry_id, t.marker);
    links::task_title(ui, heading, title, target, t.done, c);
    let y = area.top() + 47.;
    let width = p
        .layout_no_wrap(t.note.clone(), FontId::proportional(12.5), c.muted)
        .size()
        .x;
    let source_area = Rect::from_min_size(
        pos2(left, y - 11.),
        vec2((width + 22.).min(area.width() * 0.38), 22.),
    );
    let source = ui
        .interact(source_area, id.with("note"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("Открыть запись «{}»", t.note));
    list::line(
        p,
        source_area,
        &format!("{}  {}", icon::NOTE, t.note),
        FontId::proportional(12.5),
        if source.hovered() { c.accent } else { c.muted },
    );
    if t.priority < 4 {
        p.text(
            pos2(right, y),
            Align2::RIGHT_CENTER,
            format!("{}  P{}", icon::FLAG, t.priority),
            bold_font(12.),
            ink,
        );
    }
    let mut x = source_area.right() + 12.;
    let mut end = right - if t.priority < 4 { 50. } else { 0. };
    if let Some(rule) = t.repeat {
        let rect = p.text(
            pos2(end, y),
            Align2::RIGHT_CENTER,
            format!("{}  {}", icon::REPEAT, rule.label()),
            FontId::proportional(12.5),
            c.muted,
        );
        end = rect.left() - 8.;
    }
    let link_area = Rect::from_center_size(pos2(end - 12., y), Vec2::splat(22.));
    let link = ui
        .interact(link_area, id.with("links"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Ссылки и обратные ссылки");
    p.text(
        link_area.center(),
        Align2::CENTER_CENTER,
        icon::LINK,
        FontId::proportional(16.),
        if link.hovered() { c.accent } else { c.muted },
    );
    if link.clicked() {
        links::show(ui.ctx(), target);
        return None;
    }
    end -= 31.;
    let mut shown = std::collections::HashSet::new();
    for tag in t
        .tags
        .iter()
        .chain(&t.inherited_tags)
        .filter(|s| shown.insert(s.to_lowercase()))
        .take(4)
    {
        if x + 38. > end {
            break;
        }
        let name = format!("#{tag}");
        let font = FontId::proportional(12.);
        let w = (p
            .layout_no_wrap(name.clone(), font.clone(), c.accent)
            .size()
            .x
            + 14.)
            .min(end - x);
        let rect = Rect::from_min_size(pos2(x, y - 10.), vec2(w, 20.));
        p.rect_filled(rect, 7, c.tint);
        list::line(p, rect.shrink2(vec2(7., 0.)), &name, font, c.accent);
        let tag_hit = ui
            .interact(rect, id.with(tag), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Показать всё с этим тегом");
        if tag_hit.clicked() {
            return Some(Action::Tag(name));
        }
        x += w + 5.;
    }
    p.hline(
        left..=right,
        area.bottom(),
        Stroke::new(1_f32, mix(c.panel, c.ink, 9)),
    );
    if circle.clicked() {
        Some(Action::Toggle(index))
    } else if source.clicked() {
        Some(Action::Open(t.entry_id))
    } else if body.clicked() {
        Some(Action::Edit(index))
    } else {
        None
    }
}

fn filters(view: &mut TaskView, ui: &mut Ui, c: Palette, compact: bool) {
    if compact {
        ui.horizontal(|ui| {
            search(view, ui, ui.available_width() - 154., c);
            priority_filter(view, ui, c);
        });
    }
    ui.add_space(6.);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        for (scope, title) in [
            (Scope::Active, "Активные"),
            (Scope::Today, "Сегодня"),
            (Scope::Backlog, "Беклог"),
            (Scope::Upcoming, "Предстоит"),
            (Scope::Done, "Завершённые"),
        ] {
            let r = tab_button(ui, title, scope == view.scope);
            let r = match scope {
                Scope::Today => r.on_hover_text("На сегодня и просроченные"),
                Scope::Backlog => r.on_hover_text("Активные задачи без срока"),
                _ => r,
            };
            if r.clicked() {
                view.scope = scope;
                view.reset_scroll = true;
            }
        }
        if !compact {
            priority_filter(view, ui, c);
        }
    });
    if !view.tag.is_empty() {
        ui.horizontal(|ui| {
            if compact_button(ui, format!("#{}    {}", view.tag, icon::X)).clicked() {
                view.tag.clear();
                view.reset_scroll = true;
            }
        });
    }
}

fn priority_filter(view: &mut TaskView, ui: &mut Ui, c: Palette) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let title = if view.priority == 0 {
            "Приоритет".into()
        } else {
            format!("P{}", view.priority)
        };
        let color = priority_color(view.priority, &c);
        ComboBox::from_id_salt("priorities")
            .width(108.)
            .selected_text(
                RichText::new(format!("{}  {title}", icon::FLAG))
                    .color(color)
                    .size(13.),
            )
            .show_ui(ui, |ui| {
                for (n, title) in [
                    "Все",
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
            });
    });
}

fn search(view: &mut TaskView, ui: &mut Ui, width: f32, c: Palette) {
    Frame::new()
        .fill(c.pale)
        .corner_radius(10)
        .inner_margin(Margin::symmetric(10, 4))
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
                            .hint_text("Поиск по задачам и #тегам"),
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

pub(super) fn board(app: &mut App, ctx: &Context) {
    let c = palette(ctx);
    let today = Local::now().date_naive();
    let mut action = None;
    let view = &mut app.tasks;
    let margin = ((ctx.available_rect().width() - 880.) / 2.).clamp(22., 110.);
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(margin as i8, 18)),
        )
        .show(ctx, |ui| {
            let width = ui.available_width();
            let compact = width < 690.;
            ui.horizontal(|ui| {
                ui.label(bold("Задачи", 28.).color(c.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, format!("{}  Добавить задачу", icon::PLUS)).clicked()
                    {
                        view.new_task(ctx);
                    }
                    if !compact {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space((ui.available_width() - 280.).max(0.));
                            search(view, ui, 272., c);
                        });
                    }
                });
            });
            filters(view, ui, c, compact);
            let reveal = view.reveal.take();
            let indices = view.filtered(today);
            if indices.is_empty() {
                ui.add_space((ui.available_height() * 0.24).max(10.));
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icon::LIST_CHECKS).size(48.).color(c.accent));
                    if view.items.is_empty() {
                        ui.label(bold("Пока нет задач", 20.));
                        ui.label(small(
                            "Добавьте задачу здесь или начните строку в заметке с «- [ ] ».",
                        ));
                    } else {
                        ui.label(bold(
                            if view.scope == Scope::Active && view.open_count() == 0 {
                                "Все задачи выполнены"
                            } else {
                                "Нет подходящих задач"
                            },
                            19.,
                        ));
                        if compact_button(ui, "Показать активные задачи").clicked()
                        {
                            view.reset_filters();
                        }
                    }
                });
                return;
            }
            let mut list = ScrollArea::vertical()
                .id_salt("task-list")
                .auto_shrink([false, false]);
            if std::mem::take(&mut view.reset_scroll) {
                list = list.vertical_scroll_offset(0.);
            }
            list.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for group in indices.chunk_by(|a, b| {
                    section(&view.items[*a], today) == section(&view.items[*b], today)
                }) {
                    let label = section(&view.items[group[0]], today);
                    ui.add_space(20.);
                    ui.horizontal(|ui| {
                        let color = if label == "Просрочено" {
                            c.red
                        } else {
                            c.ink
                        };
                        ui.label(bold(label, 16.).color(color));
                        ui.label(small(group.len().to_string()).color(c.muted));
                    });
                    ui.add_space(6.);
                    for i in group {
                        let t = &view.items[*i];
                        let selected = view.target == Some((t.entry_id, t.marker));
                        if Some(t.entry_id) == reveal && (view.target.is_none() || selected) {
                            ui.scroll_to_cursor(Some(Align::Center));
                        }
                        if let Some(a) = row(ui, *i, t, today, c, selected) {
                            action = Some(a);
                        }
                        let target = stash::store::links::Target::Task(t.entry_id, t.marker);
                        if app.links.has_links(target) || app.links.unresolved(target) {
                            ui.indent(target, |ui| links::related(ui, &app.links, target, 2));
                        }
                    }
                }
            });
        });
    match action {
        Some(Action::Toggle(i)) => {
            let task = view.items[i].clone();
            app.toggle_task(&task);
        }
        Some(Action::Edit(i)) => {
            let t = view.items[i].clone();
            let draft = TaskDraft::from(&t);
            let target = stash::store::links::Target::Task(t.entry_id, t.marker);
            view.form = Some(Form::new(ctx, Some(t), draft));
            app.visit(target);
        }
        Some(Action::Open(id)) => app.open_task_note(id),
        Some(Action::Tag(query)) => app.tag_clicked(ctx, query),
        None => {}
    }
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
    calendar: bool,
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
            calendar: false,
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
        self.draft.due = due;
        match (due, self.draft.repeat) {
            (None, _) => {
                self.time.clear();
                self.draft.repeat = None;
            }
            (Some(day), Some(rule @ Repeat::Weekly(_))) => {
                self.draft.due = rule.on_or_after(day);
            }
            (Some(day), Some(Repeat::Monthly(_))) => {
                self.draft.repeat = Some(Repeat::Monthly(day.day()))
            }
            (Some(day), Some(Repeat::Yearly(..))) => {
                self.draft.repeat = Some(Repeat::Yearly(day.month(), day.day()))
            }
            _ => {}
        }
        self.error = None;
    }

    fn set_repeat(&mut self, repeat: Option<Repeat>, now: NaiveDateTime) {
        let visible = self.visible_due(now.date());
        self.apply_detection();
        self.draft.repeat = repeat;
        if let Some(rule) = repeat {
            let time = NaiveTime::parse_from_str(self.time.trim(), "%H:%M").ok();
            self.draft.due = match self.repeat_start.filter(|day| *day > now.date()) {
                Some(start) => rule.on_or_after(start),
                None => rule.first(now, time),
            };
        } else {
            // When stopping an old series, keep the visible occurrence.
            self.draft.due = visible;
        }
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
            let due = self.visible_due(today);
            if button(
                ui,
                format!("{}  {}", icon::CALENDAR_BLANK, task_date::label(due, today)),
            )
            .clicked()
            {
                self.calendar = true;
                self.month = due.unwrap_or(today);
            }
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
            if form.calendar {
                ui.set_width(290.);
                let today = Local::now().date_naive();
                let mut due = form.visible_due(today);
                if task_date::picker(ui, &mut due, &mut form.month, today) {
                    form.set_day(due);
                    form.calendar = false;
                }
                if compact_button(ui, format!("{}  Назад", icon::ARROW_LEFT)).clicked() || esc
                {
                    form.calendar = false;
                }
                return;
            }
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
        let width = 520.;
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 180.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    filters(&mut view, ui, palette(ctx), true);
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
        assert!(labels.iter().any(|s| s.contains("Приоритет")));
        for title in ["Активные", "Сегодня", "Беклог", "Предстоит", "Завершённые"]
        {
            assert!(labels.contains(&title), "{title}");
        }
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
