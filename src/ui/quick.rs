//! The quick editor owns its text, files and native window independently of the library.
mod code;
mod destination;
mod labels;
mod placement;
mod properties;
use super::*;
use crate::{
    app::{imports::ImportJob, parse_tags},
    store::{tasks, Draft, Incoming, SaveTo, Store},
};
pub(super) use placement::{placement_menu, placement_title};
use stash::store::planner::{Location, Planner};
use std::borrow::Cow;

const WIDTH: f32 = 646.;
const COMPACT: f32 = 262.;
const EXPANDED: f32 = 366.;

pub(super) fn is_body(id: Id) -> bool {
    id == Id::new("quick-body") || id == Id::new("quick-task-body")
}

#[derive(Default)]
pub struct Quick {
    pub(crate) record_paths: bool,
    import: Option<ImportJob>,
    visible: bool,
    activate: bool,
    // Which hotkey opened the draft, independent of its current system tag.
    task_slot: bool,
    destination: destination::Destination,
    check_destination: bool,
    places: Option<Planner>,
    blocked_note: Option<i64>,
    note: QuickDraft,
    task: QuickDraft,
    #[cfg(windows)]
    native: crate::desktop::QuickWindow,
}

#[derive(Default)]
struct QuickDraft {
    confirm_clear: bool,
    task_disabled: bool,
    link: destination::Link,
    properties: properties::Properties,
    picker: labels::Picker,
    after_tag: Option<labels::TypedTag>,
    padding: std::collections::HashMap<String, (usize, usize)>,
    draft: Draft,
    tags: String,
    previews: Previews,
    error: Option<String>,
}

impl QuickDraft {
    fn attach(&mut self, ctx: &Context, body_id: Id, as_task: bool, files: Vec<Incoming>) {
        if files.is_empty() {
            return;
        }
        if as_task || self.snippet().is_some() {
            self.draft.files.extend(files);
            return;
        }
        let first = self.draft.inline.len();
        match attachment::insert_inline(ctx, body_id, &mut self.draft, files) {
            Ok((before, after)) => {
                let added = &self.draft.inline[first..];
                for (i, (_, key)) in added.iter().enumerate() {
                    let left = if i == 0 { before } else { 0 };
                    let right = if i + 1 == added.len() { after } else { 2 };
                    self.padding.insert(key.clone(), (left, right));
                }
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn has_draft(&self) -> bool {
        !self.draft.body.is_empty()
            || !self.draft.snippet_title.is_empty()
            || !self.draft.files.is_empty()
            || self.draft.starred
            || !self.tags.is_empty()
            || self.link.id().is_some()
            || self.properties.changed()
    }

    fn prepare(&mut self, as_task: bool) -> Option<Draft> {
        let now = chrono::Local::now().naive_local();
        let mut tags = parse_tags(&self.tags);
        let body = if as_task {
            if stash::snippets::language(&self.draft.body, &tags).is_some() {
                self.error = Some("Для задачи уберите тег #snippets или его вложенный тег.".into());
                return None;
            }
            tasks::assign(&mut tags);
            let body = match self.properties.prepare(&self.draft.body, now) {
                Ok(body) => body,
                Err(e) => {
                    self.error = Some(e.to_string());
                    return None;
                }
            };
            if tasks::parse(0, &body, &[])
                .first()
                .is_none_or(|t| t.title.is_empty())
            {
                self.error = Some("Введите название задачи".into());
                return None;
            }
            body
        } else if stash::snippets::language(&self.draft.body, &tags).is_some() {
            self.draft.body.clone()
        } else {
            let body = tasks::prepare_entry(&self.draft.body, &tags);
            if !self.task_disabled && task_input::suggest(&body, now).is_some() {
                // Inferred quick tasks, like explicit ones, carry their type.
                // An ordinary Markdown checkbox by itself stays a checklist.
                tasks::assign(&mut tags);
            }
            task_input::prepare(&body, None, !self.task_disabled, now)
        };
        Some(Draft {
            body,
            snippet_title: self.draft.snippet_title.clone(),
            tags,
            starred: self.draft.starred,
            files: std::mem::take(&mut self.draft.files),
            inline: self.draft.inline.clone(),
        })
    }
}

impl Quick {
    pub(crate) fn visible(&self) -> bool {
        self.visible
    }

    pub(crate) fn set_remember_minutes(&mut self, minutes: u32) {
        self.destination.set_minutes(minutes);
    }

    pub fn rebase_files(&mut self, old: &std::path::Path, new: &std::path::Path) {
        self.note.draft.rebase_files(old, new);
        self.task.draft.rebase_files(old, new);
    }

    pub(crate) fn files(&self) -> impl Iterator<Item = &Incoming> {
        self.note.draft.files.iter().chain(&self.task.draft.files)
    }

    pub(crate) fn importing(&self) -> bool {
        self.import.is_some()
    }

    pub(crate) fn import_progress(&self, ctx: &Context) {
        if let Some(job) = &self.import {
            job.progress(ctx);
        }
    }

    pub fn has_draft(&self) -> bool {
        self.importing() || self.note.has_draft() || self.task.has_draft()
    }

    fn current(&mut self) -> &mut QuickDraft {
        if self.task_slot {
            &mut self.task
        } else {
            &mut self.note
        }
    }

    // Each draft owns its text selection and undo history, including while the
    // same native popup switches modes without closing.
    fn fields(&self) -> [Id; 2] {
        if self.task_slot {
            [Id::new("quick-task-body"), Id::new("quick-task-tags")]
        } else {
            [Id::new("quick-body"), Id::new("quick-tags")]
        }
    }

    fn reset_fields(ctx: &Context, [body, tags]: [Id; 2]) {
        for id in [body, tags, body.with("title")] {
            eframe::egui::text_edit::TextEditState::default().store(ctx, id);
        }
    }

    #[cfg(any(windows, test))]
    pub fn open(&mut self) {
        self.show(false);
    }

    pub fn open_task(&mut self) {
        self.show(true);
    }

    // Never replace an unsaved capture or redirect a pending file import. The
    // existing draft can still be finished or discarded in the popup.
    pub(crate) fn open_planned_task(&mut self, draft: tasks::TaskDraft) -> bool {
        if self.importing() {
            return false;
        }
        self.open_task();
        if self.task.has_draft() {
            self.task.error = Some("Сначала завершите предыдущую быструю запись.".into());
            return false;
        }
        self.task = QuickDraft::default();
        self.task.properties.preset(&draft);
        self.task.tags = draft.tags.join(" ");
        self.task.draft.body = draft.title;
        true
    }

    pub(crate) fn open_linked_task(&mut self, note_id: i64, title: &str, prefill: &str) -> bool {
        if !self.open_planned_task(tasks::TaskDraft::default()) {
            return false;
        }
        self.task.link.select(note_id, title);
        self.task.draft.body = prefill.to_owned();
        true
    }

    #[cfg(test)]
    pub(crate) fn set_location(&mut self, location: Option<Location>) {
        self.current().properties.location = location;
    }

    fn show(&mut self, as_task: bool) {
        if self.importing() {
            return;
        }
        #[cfg(windows)]
        self.native.prepare();
        self.current().confirm_clear = false;
        self.places = None;
        self.check_destination = true;
        self.task_slot = as_task;
        self.visible = true;
        self.activate = true;
    }

    pub fn dismiss(&mut self, ctx: &Context) {
        if !self.visible || self.importing() {
            return;
        }
        self.current().confirm_clear = false;
        self.visible = false;
        self.activate = false;
        #[cfg(windows)]
        self.native.close();
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn save(&mut self, db: &mut Store, ctx: &Context) -> bool {
        if self.importing() {
            return false;
        }
        let slot = self.task_slot;
        let current = self.current();
        let as_task = current.is_task(slot);
        let link = as_task.then(|| current.link.id()).flatten();
        let location = current.properties.location.filter(|_| as_task);
        let Some(saved) = current.prepare(as_task) else {
            return false;
        };
        // Use the final type, including date recognition, when deciding whether
        // the remembered append destination applies to this capture.
        let append = current.snippet().is_none() && !saved.tags.iter().any(|t| tasks::builtin(t));
        let target = self.destination.id().filter(|_| append);
        if self.blocked_note.is_some() && self.blocked_note == link.or(target) {
            self.current().draft.files = saved.files;
            self.current().error = Some(
                "Завершите редактирование этой заметки в основном окне или выберите другую.".into(),
            );
            return false;
        }
        if !saved.files.is_empty() {
            let destination = match (location, link, target) {
                (Some(location), _, _) => SaveTo::PlacedTask(link, location),
                (_, Some(id), _) => SaveTo::LinkedTask(id),
                (_, _, Some(id)) => SaveTo::Append(id),
                _ => SaveTo::New,
            };
            match ImportJob::start(db, ctx, destination, saved, self.record_paths) {
                Ok(job) => self.import = Some(job),
                Err((files, err)) => {
                    self.current().draft.files = files;
                    self.current().error = Some(format!("{err:#}"));
                }
            }
            return false;
        }
        let result = match (location, link, target) {
            (Some(place), _, _) => db.insert_placed_task(&saved, link, place).map(|_| ()),
            (_, Some(id), _) => db.insert_linked_task(&saved, id).map(|_| ()),
            (_, _, Some(id)) => db.append_quick(id, &saved),
            _ => db.insert(&saved).map(|_| ()),
        };
        self.saved(ctx, target.is_some(), result)
    }

    fn poll_import(&mut self, db: &mut Store, ctx: &Context) -> bool {
        let Some(result) = self.import.as_ref().and_then(|job| job.poll(db, None)) else {
            return false;
        };
        let job = self.import.take().unwrap();
        let appended = matches!(job.destination, SaveTo::Append(_));
        if result.is_err() {
            self.current().draft.files = job.files();
        }
        self.saved(ctx, appended, result.map(|_| ()))
    }

    fn saved(&mut self, ctx: &Context, appended: bool, result: anyhow::Result<()>) -> bool {
        if let Err(err) = result {
            self.current().error = Some(format!("{err:#}"));
            return false;
        }
        *self.current() = QuickDraft::default();
        if appended {
            self.destination.remember();
        }
        self.dismiss(ctx);
        Self::reset_fields(ctx, self.fields());
        true
    }

    fn draw(&mut self, ctx: &Context, db: &mut Store, tags: &[(String, usize)]) -> bool {
        if self.importing() {
            #[cfg(windows)]
            let _ = crate::desktop::take_quick_paste();
            self.import_progress(ctx);
            return self.poll_import(db, ctx);
        }
        let [body_id, tags_id] = self.fields();
        let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let close_picker = escape && ctx.memory(|m| m.any_popup_open());
        if ctx.input(|i| i.viewport().close_requested())
            || (escape && !close_picker && !suggest::dismiss_suggestions(ctx))
        {
            self.dismiss(ctx);
            return false;
        }
        let activate = std::mem::take(&mut self.activate);
        if activate {
            #[cfg(windows)]
            self.native.activate();
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if activate || close_picker {
            ctx.memory_mut(|m| {
                m.close_popup();
                m.request_focus(body_id);
            });
        }
        let slot = self.task_slot;
        let before = self.height();
        let current = if slot { &mut self.task } else { &mut self.note };
        let destination = &mut self.destination;
        if activate {
            if let Err(err) = current.link.refresh(db) {
                current.error = Some(err.to_string());
            }
        }
        current.continue_tag(ctx, body_id);
        #[cfg(windows)]
        if let Some(paste) = crate::desktop::take_quick_paste() {
            match paste {
                Ok(files) => current.attach(ctx, body_id, current.is_task(slot), files),
                Err(e) => current.error = Some(e),
            }
        }
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|d| d.path.clone().map(Incoming::File))
                .collect()
        });
        current.attach(ctx, body_id, current.is_task(slot), dropped);
        let colors = palette(ctx);
        let mut submit = ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter))
            && !ctx.memory(|m| m.any_popup_open());
        let mut cancel = false;
        CentralPanel::default()
            .frame(popup_frame(ctx, colors).inner_margin(Margin::symmetric(22, 13)))
            .show(ctx, |ui| {
                let mut focus = false;
                ui.spacing_mut().item_spacing = vec2(5., 5.);
                ui.horizontal(|ui| {
                    if current.confirm_clear {
                        ui.label("Очистить черновик?");
                        if compact_danger(ui, "Очистить").clicked() {
                            *current = QuickDraft::default();
                            Self::reset_fields(ctx, [body_id, tags_id]);
                            focus = true;
                        }
                        if compact_button(ui, "Отмена").clicked() {
                            current.confirm_clear = false;
                        }
                    } else {
                        focus |= current.tabs(ui, body_id, slot);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel = tool(
                            ui,
                            icon::X,
                            "Скрыть и оставить черновик · Esc",
                            colors.muted,
                        )
                        .clicked();
                        if star(ui, current.draft.starred).clicked() {
                            current.draft.starred = !current.draft.starred;
                        }
                        if current.has_draft()
                            && !current.confirm_clear
                            && tool(ui, icon::TRASH, "Очистить черновик", colors.muted).clicked()
                        {
                            current.confirm_clear = true;
                        }
                    });
                });
                let as_task = current.is_task(slot);
                let snippet = current.snippet();
                let mut implicit = false;
                if !as_task && snippet.is_none() {
                    // The popup may first have been opened with the task hotkey.
                    // Only refresh the append timer on entering the note tab.
                    if std::mem::take(&mut self.check_destination) {
                        if let Err(err) = destination.reopen(db, Instant::now()) {
                            current.error = Some(err.to_string());
                        }
                    }
                    ui.horizontal(|ui| {
                        let now = chrono::Local::now().naive_local();
                        let suggestion = task_input::suggest(&current.draft.body, now);
                        if destination.show(ui, db, suggestion.is_some(), colors) {
                            current.error = None;
                            focus = true;
                        }
                        if let Some(suggestion) = suggestion {
                            task_input::badge(
                                ui,
                                &suggestion,
                                &mut current.task_disabled,
                                now.date(),
                            );
                            implicit = !current.task_disabled;
                        }
                    });
                }
                if let Some(msg) = current.error.as_ref() {
                    ui.add(Label::new(RichText::new(msg).size(13.).color(colors.red)).truncate())
                        .on_hover_text(msg);
                }
                ui.add_space(7.);
                let files = !current.draft.files.is_empty()
                    && (as_task
                        || snippet.is_some()
                        || attachment::has_footer(ctx, &current.draft));
                let file_height = if files
                    && current.draft.files.len() == 1
                    && crate::store::is_image(&attachment::name(&current.draft.files[0], &[], 0))
                {
                    110.
                } else {
                    54.
                };
                let bottom = if as_task { 137. } else { 55. };
                let h =
                    (ui.available_height() - bottom - if files { file_height + 6. } else { 0. })
                        .max(36.);
                ScrollArea::vertical()
                    .id_salt(body_id)
                    .min_scrolled_height(36.)
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let response = if as_task {
                            task_field(
                                ui,
                                body_id,
                                &mut current.draft.body,
                                tags,
                                h,
                                &mut current.properties,
                            )
                        } else if let Some(snippet) = snippet {
                            code::show(
                                ui,
                                body_id,
                                &mut current.draft,
                                &mut current.tags,
                                tags,
                                snippet,
                            )
                        } else {
                            attachment::editor(
                                ui,
                                body_id,
                                &mut current.draft,
                                None,
                                &mut current.previews,
                                tags,
                                suggest::Body {
                                    height: h,
                                    font: fonts::note(ui.ctx(), 16., false),
                                    hint: "Что записать?",
                                    previous: None,
                                    auto: !current.task_disabled,
                                },
                            )
                        };
                        if focus {
                            response.request_focus();
                        }
                        if response.changed() {
                            current.error = None;
                            if snippet.is_none() {
                                let accepted = ctx.input(|i| {
                                    i.key_pressed(Key::Tab)
                                        || i.key_pressed(Key::Enter)
                                        || i.pointer.primary_pressed()
                                });
                                current.extract_system(ctx, body_id, accepted || submit);
                            }
                            ctx.request_repaint();
                        }
                    });
                if files {
                    attachment::footer(
                        ui,
                        body_id,
                        &mut current.draft,
                        &[],
                        &mut current.previews,
                        file_height,
                        as_task || snippet.is_some(),
                    );
                }
                if as_task {
                    if current.properties.show(ui, &current.draft.body) {
                        ctx.request_repaint();
                    }
                    let places = self.places.get_or_insert_with(|| {
                        db.places().unwrap_or_else(|err| {
                            current.error = Some(err.to_string());
                            Planner::default()
                        })
                    });
                    ui.horizontal(|ui| {
                        if placement::show(ui, places, &mut current.properties.location, colors) {
                            current.error = None;
                            ctx.memory_mut(|m| m.request_focus(body_id));
                        }
                        match current.link.show(ui, db, colors) {
                            Ok(true) => {
                                current.error = None;
                                ctx.memory_mut(|m| m.request_focus(body_id));
                            }
                            Ok(false) => {}
                            Err(err) => current.error = Some(err.to_string()),
                        }
                    });
                } else {
                    ui.separator();
                }
                ui.add_space(3.);
                ui.horizontal(|ui| {
                    let task_action = current.is_task(slot) || implicit;
                    let action_width = if task_action { 203. } else { 169. };
                    let tags_width = (ui.available_width() - action_width - 50.).max(120.);
                    ui.allocate_ui_with_layout(
                        vec2(tags_width, 38.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(tags_width);
                            current.chips(ui, body_id, tags_id, slot, tags);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let action = if task_action {
                            "Создать задачу"
                        } else if current.snippet().is_none() && destination.id().is_some() {
                            "Дополнить"
                        } else {
                            "Сохранить"
                        };
                        let valid = !current.draft.body.trim().is_empty()
                            || (!current.is_task(slot) && !current.draft.files.is_empty());
                        submit |= ui
                            .add_enabled_ui(valid, |ui| {
                                popup_action(ui, action, "Ctrl+Enter", action_width, colors)
                            })
                            .inner
                            .clicked();
                        #[cfg(windows)]
                        if tool(ui, icon::PAPERCLIP, "Прикрепить файлы", colors.muted).clicked()
                        {
                            if let Some(files) = rfd::FileDialog::new().pick_files() {
                                current.attach(
                                    ctx,
                                    body_id,
                                    current.is_task(slot),
                                    files.into_iter().map(Incoming::File).collect(),
                                );
                            }
                        }
                    });
                });
            });
        if cancel {
            self.dismiss(ctx);
            return false;
        }
        // Commit ambiguous prefixes (#snippets, /c, /js) before choosing
        // between a new entry and the remembered append target.
        if submit && current.snippet().is_none() {
            current.extract_system(ctx, body_id, true);
        }
        let after = self.height();
        if before != after {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, after)));
            ctx.request_repaint();
        }
        submit && self.save(db, ctx)
    }

    fn height(&self) -> f32 {
        let draft = if self.task_slot {
            &self.task
        } else {
            &self.note
        };
        if draft.is_task(self.task_slot) && !draft.draft.files.is_empty() {
            EXPANDED + 110.
        } else if draft.is_task(self.task_slot)
            || draft.snippet().is_some()
            || !draft.draft.files.is_empty()
        {
            EXPANDED
        } else {
            COMPACT
        }
    }
}

// The checkbox is implicit in the task popup. Reuse explicit checklist parsing
// for dates without a clock, priorities and recurrences, and accept pasted lists.
fn task_markdown(text: &str) -> Cow<'_, str> {
    if tasks::lines(text.lines().next().unwrap_or_default())
        .next()
        .is_some()
    {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(format!("- [ ] {text}"))
    }
}

// The first line and the description stay in one edit buffer, including
// selection, multiline pastes, undo, and the position of the caret.
pub(super) fn heading(ctx: &Context, job: &mut text::LayoutJob) {
    let end = job.text.find('\n').unwrap_or(job.text.len());
    if job.text.starts_with(['#', '-', '*', '>', '`']) || job.text.starts_with("    ") {
        return;
    }
    let mut font = fonts::note(ctx, 22., true);
    if !ctx.fonts(|f| f.families().contains(&font.family)) {
        font.family = FontFamily::Proportional;
    }
    let mut split = None;
    for (i, section) in job.sections.iter_mut().enumerate() {
        if section.byte_range.start >= end {
            break;
        }
        if section.byte_range.end > end {
            let mut rest = section.clone();
            rest.byte_range.start = end;
            section.byte_range.end = end;
            split = Some((i + 1, rest));
        }
        section.format.font_id = font.clone();
        section.format.line_height = Some(font.size * 1.4);
    }
    if let Some((i, rest)) = split {
        job.sections.insert(i, rest)
    }
}

fn task_field(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    tags: &[(String, usize)],
    height: f32,
    properties: &mut properties::Properties,
) -> Response {
    let mut description = false;
    let mut response = ui
        .horizontal_top(|ui| {
            let clicked = properties.circle(ui, text);
            let mut response =
                suggest::field(ui, id, text, suggest::Source::Body, tags, |ui, buffer| {
                    let now = chrono::Local::now().naive_local();
                    let font = fonts::note(ui.ctx(), 16., false);
                    let mut layouter = |ui: &Ui, text: &str, width: f32| {
                        let mut spans = Vec::new();
                        if text.len() <= task_input::MAX_LIVE_BYTES {
                            let input = task_markdown(text);
                            let prefix = input.len() - text.len();
                            spans = task_input::spans(&input, None, false, now);
                            for span in &mut spans {
                                span.start -= prefix;
                                span.end -= prefix;
                            }
                        }
                        let mut job =
                            task_input::highlight_job(ui, text, width, font.clone(), &spans);
                        heading(ui.ctx(), &mut job);
                        // Keep the schedule visually distinct from accent-coloured
                        // links and tags, even when they touch in the title.
                        let c = palette(ui.ctx());
                        let title_end = text.find('\n').unwrap_or(text.len());
                        for section in &mut job.sections {
                            let style = &mut section.format;
                            if style.underline.width > 0. {
                                style.color =
                                    theme::mix(c.gold, c.ink, if c.dark { 5 } else { 26 });
                                style.background = theme::mix(c.panel, c.gold, 15);
                                style.underline.color = style.color;
                            } else if section.byte_range.start >= title_end {
                                style.color = theme::mix(c.ink, c.muted, 65);
                            }
                        }
                        markdown::style_source(ui.ctx(), &mut job, None);
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let out = TextEdit::multiline(buffer)
                        .id(id)
                        .frame(false)
                        .font(font.clone())
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .desired_rows(1)
                        .min_size(vec2(ui.available_width(), height))
                        .desired_width(f32::INFINITY)
                        .show(ui);
                    let origin = out.galley_pos;
                    if buffer.is_empty() {
                        ui.painter().text(
                            origin + vec2(0., 15.),
                            Align2::LEFT_CENTER,
                            "Что нужно сделать?",
                            fonts::note(ui.ctx(), 20., false),
                            palette(ui.ctx()).muted,
                        );
                    } else if !buffer.contains('\n') {
                        let y = origin.y + out.galley.rect.height().max(30.);
                        if y + 22. <= out.response.rect.bottom() {
                            ui.painter().text(
                                pos2(origin.x, y + 14.),
                                Align2::LEFT_CENTER,
                                "Добавить описание…",
                                font,
                                palette(ui.ctx()).muted,
                            );
                            description = out.response.clicked()
                                && out.response.interact_pointer_pos().is_some_and(|p| p.y > y);
                        }
                    }
                    out
                });
            if clicked {
                response.mark_changed();
                ui.ctx().request_repaint();
            }
            response
        })
        .inner;
    if description {
        text.push('\n');
        labels::caret(ui.ctx(), id, text.chars().count());
        response.request_focus();
        response.mark_changed();
    }
    response
}

pub fn quick_window(
    quick: &mut Quick,
    db: &mut Store,
    ctx: &Context,
    tags: &[(String, usize)],
    blocked_note: Option<i64>,
) -> bool {
    quick.blocked_note = blocked_note;
    if !quick.visible {
        return false;
    }
    let builder = ViewportBuilder::default()
        .with_title("Stash — Быстрая запись")
        .with_taskbar(false)
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_always_on_top()
        .with_drag_and_drop(true)
        .with_inner_size([WIDTH, quick.height()]);
    ctx.show_viewport_immediate(ViewportId::from_hash_of("quick"), builder, |ctx, _| {
        quick.draw(ctx, db, tags)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save_with_files(quick: &mut Quick, store: &mut Store, ctx: &Context) -> bool {
        assert!(!quick.save(store, ctx));
        assert!(quick.importing() && quick.has_draft());
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut saved = false;
        while quick.importing() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            saved = quick.poll_import(store, ctx);
        }
        saved
    }

    #[test]
    fn quick_save_with_files_finishes_once_from_the_main_event_loop() {
        use eframe::App as _;
        let tmp = tempfile::tempdir().unwrap();
        let db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut app = crate::app::App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            db,
            stash::location::Location::new(tmp.path()).unwrap(),
        );
        app.quick.open_task();
        app.quick.task.draft = Draft {
            body: "Проверить".into(),
            files: vec![Incoming::Png(vec![7])],
            ..Default::default()
        };
        assert!(!app.quick.save(&mut app.db.lock().unwrap(), &ctx));
        assert!(app.moving());
        app.quick.open();
        assert!(app.quick.task_slot);
        app.quick.dismiss(&ctx);
        assert!(app.quick.visible);
        assert!(!app.quick.save(&mut app.db.lock().unwrap(), &ctx));
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while app.quick.importing() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            let _ = ctx.run(RawInput::default(), |ctx| {
                app.update(ctx, &mut eframe::Frame::_new_kittest())
            });
        }
        assert!(!app.quick.visible && !app.quick.has_draft());
        assert_eq!(app.catalog.count, 0);
        assert_eq!(app.tasks.open_count(), 1);
        assert_eq!(app.catalog.files, 1);
        assert_eq!(
            app.db.lock().unwrap().tasks().unwrap()[0].title,
            "Проверить"
        );
    }

    #[test]
    fn original_paths_follow_the_quick_import_preference_for_new_and_appended_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let path = tmp.path().join("отчёт.log");
        std::fs::write(&path, "content").unwrap();
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "Первая".into();
        quick.note.draft.files.push(Incoming::File(path.clone()));
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let id = db.search("Первая", false, 1).unwrap()[0].id;
        assert!(db.sources(id).unwrap().is_empty());
        quick.record_paths = true;
        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Новая запись");
        picker_click(&ctx, &mut quick, &mut db, "Первая");
        assert_eq!(quick.destination.id(), Some(id));
        quick.note.draft.files.push(Incoming::File(path.clone()));
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        assert_eq!(
            db.sources(id).unwrap().files,
            [(1, path.display().to_string())]
        );
    }

    #[test]
    fn quick_inline_files_keep_their_positions_after_retry_and_append() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        let [field, _] = quick.fields();
        quick.note.draft.body = "Первая".into();
        quick
            .note
            .attach(&ctx, field, false, vec![Incoming::Png(vec![1])]);
        let first = quick.note.draft.inline[0].1.clone();
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let id = db.search("Первая", false, 1)?[0].id;
        assert_eq!(db.article_images(id)?, [(0, first.clone())]);

        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Новая запись");
        picker_click(&ctx, &mut quick, &mut db, "Первая");
        assert_eq!(quick.destination.id(), Some(id));
        quick.note.draft.body = "ДоПосле".into();
        let mut state = TextEdit::load_state(&ctx, field).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(eframe::egui::text::CCursorRange::one(
                eframe::egui::text::CCursor::new(2),
            )));
        state.store(&ctx, field);
        let path = tmp.path().join("session.log");
        quick
            .note
            .attach(&ctx, field, false, vec![Incoming::File(path.clone())]);
        let second = quick.note.draft.inline[0].1.clone();
        assert!(!save_with_files(&mut quick, &mut db, &ctx));
        assert_eq!(quick.note.draft.inline, [(0, second.clone())]);
        assert_eq!(db.article_images(id)?, [(0, first.clone())]);
        std::fs::write(&path, "example")?;
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let note = db.editor_entry(id)?;
        assert_eq!(note.files.len(), 2);
        assert_eq!(db.article_images(id)?, [(0, first), (1, second.clone())]);
        assert!(note.body.ends_with(&format!(
            "До\n\n[session.log](stash-file:{second})\n\nПосле"
        )));
        Ok(())
    }

    #[test]
    fn quick_task_keeps_the_original_draft_on_error_then_retries() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let path = tmp.path().join("отчёт.log");
        let text = "завтра в 10:00 проверить логи #сервер";
        let mut quick = Quick {
            visible: true,
            note: QuickDraft {
                tags: "#тест".into(),
                draft: Draft {
                    body: text.into(),
                    starred: true,
                    files: vec![Incoming::File(path.clone())],
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!save_with_files(&mut quick, &mut store, &ctx));
        assert!(quick.visible && quick.note.draft.starred && quick.note.error.is_some());
        assert_eq!(quick.note.draft.body, text);
        assert_eq!(quick.note.tags, "#тест");
        assert!(matches!(quick.files().next(), Some(Incoming::File(file)) if file == &path));
        assert!(store.search("", false, 1).unwrap().is_empty());

        std::fs::write(&path, "ok").unwrap();
        assert!(save_with_files(&mut quick, &mut store, &ctx));
        let entries = store.search("#тест", true, 1).unwrap();
        let entry = &entries[0];
        assert_eq!(entry.files.len(), 1);
        assert!(entry.tags.iter().any(|tag| tag == "сервер"));
        assert!(entry.body.starts_with("- [ ] проверить логи #сервер @due("));
        assert!(entry.body.ends_with("T10:00)"));
    }

    fn quick_frame(
        ctx: &Context,
        quick: &mut Quick,
        store: &mut Store,
        events: Vec<Event>,
    ) -> FullOutput {
        ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, quick.height()))),
                ..Default::default()
            },
            |ctx| {
                quick.draw(ctx, store, &[]);
            },
        )
    }

    #[test]
    fn quick_fields_keep_the_selected_fonts_and_cyrillic_draft_across_modes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut prefs = stash::typography::Fonts::default();
        prefs.note.family = "Ubuntu Light".into();
        prefs.note.size = 28;
        prefs.code.size = 26;
        fonts::apply(&ctx, &prefs).unwrap();
        let mut quick = Quick::default();
        quick.open();
        let text = "я = 42";
        quick.note.draft.body = text.into();
        for (tag, expected) in [
            ("", fonts::note(&ctx, 22., true)),
            ("snippets/text", fonts::note(&ctx, 16., false)),
            ("#snippets/python", fonts::code(&ctx, 14.)),
        ] {
            quick.note.tags = tag.into();
            let output = quick_frame(&ctx, &mut quick, &mut store, vec![]);
            let job = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(label) if label.galley.text() == text => Some(&label.galley.job),
                    _ => None,
                })
                .expect("visible quick field");
            assert!(job
                .sections
                .iter()
                .all(|part| part.format.font_id == expected));
            assert_eq!(quick.note.draft.body, text);
        }
    }

    #[test]
    fn named_snippet_separates_title_paste_focus_and_code_in_quick_capture() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.tags = "snippets/python".into();
        let [body, _] = quick.fields();
        let title = body.with("title");
        let enter = |modifiers| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        assert!(ctx.memory(|m| m.has_focus(body)));
        ctx.memory_mut(|m| m.request_focus(title));
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![
                Event::Paste("Формат\r\nдаты".into()),
                enter(Modifiers::NONE),
            ],
        );
        assert_eq!(quick.note.draft.snippet_title, "Формат даты");
        assert!(quick.note.draft.body.is_empty());
        assert!(ctx.memory(|m| m.has_focus(body)));
        let code = "  print(today)\n";
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::Paste(code.into())],
        );
        quick.dismiss(&ctx);
        quick.open();
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        ctx.memory_mut(|m| m.request_focus(title));
        quick_frame(&ctx, &mut quick, &mut store, vec![enter(Modifiers::CTRL)]);
        assert!(!quick.visible && !quick.has_draft());
        let entry = store.search("формат", false, 1).unwrap().remove(0);
        assert_eq!(entry.snippet_title, "Формат даты");
        assert_eq!(entry.body, code);
        assert_eq!(entry.tags, ["snippets/python"]);
        assert!(TextEdit::load_state(&ctx, title)
            .unwrap()
            .cursor
            .char_range()
            .is_none());
    }

    #[test]
    fn new_task_hotkey_saves_an_undated_task_without_touching_a_quick_note() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "черновик заметки".into();
        quick.note.draft.files.push(Incoming::Png(vec![1, 2]));
        quick.note.tags = "#заметка".into();
        let note_ids = quick.fields();
        quick.open_task();
        assert_ne!(note_ids, quick.fields());
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::Text("Купить молоко #дом @p1".into())],
        );
        quick.task.tags = "#покупки".into();
        quick.dismiss(&ctx);
        quick.open();
        assert_eq!(quick.current().draft.body, "черновик заметки");
        quick.open_task();
        assert_eq!(quick.current().draft.body, "Купить молоко #дом @p1");
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }],
        );
        assert!(!quick.visible && quick.has_draft());
        assert!(quick.task.draft.body.is_empty());
        assert_eq!(quick.files().count(), 1);
        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Купить молоко");
        assert_eq!(tasks[0].priority, 1);
        assert_eq!(tasks[0].due, None);
        assert_eq!(tasks[0].tags, ["дом"]);
        assert_eq!(tasks[0].inherited_tags, ["покупки"]);
        quick.open();
        assert_eq!(quick.current().tags, "#заметка");
        assert_eq!(quick.current().draft.body, "черновик заметки");
        assert!(save_with_files(&mut quick, &mut store, &ctx));
        assert_eq!(
            store.search("#заметка", false, 1).unwrap()[0].files.len(),
            1
        );
        assert!(!quick.has_draft());
    }

    #[test]
    fn task_popup_highlights_dates_and_respects_pasted_checkbox_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open_task();
        assert!(!quick.save(&mut store, &ctx));
        assert!(quick.visible);
        quick_frame(&ctx, &mut quick, &mut store, vec![]);
        let text = "Купить билеты завтра";
        let out = quick_frame(&ctx, &mut quick, &mut store, vec![Event::Text(text.into())]);
        assert!(out.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(label) if label.galley.text() == text
                && label.galley.job.sections.iter().any(|span|
                    span.format.underline.width > 0. && &text[span.byte_range.clone()] == "завтра"))));
        assert!(quick.save(&mut store, &ctx));
        let task = store.tasks().unwrap().pop().unwrap();
        assert_eq!(task.title, "Купить билеты");
        assert!(task.due.is_some() && task.time.is_none());
        quick.open_task();
        quick.task.draft.body = "- [ ] каждый понедельник в 16:30 Статус @p2".into();
        assert!(quick.save(&mut store, &ctx));
        let entries = store.search("Статус", false, 1).unwrap();
        assert!(entries[0].body.starts_with("- [ ] Статус @due("));
        assert!(entries[0].body.ends_with("T16:30) @repeat(mo) @p2"));
    }

    #[test]
    fn escape_closes_the_quick_snippets_menu_before_hiding_the_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "let x = 10;".into();
        let pos = quick_frame(&ctx, &mut quick, &mut store, vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text() == icon::PLUS => {
                    Some(label.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("snippet tag shortcut");
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![Event::PointerMoved(pos), button(true)],
        );
        quick_frame(&ctx, &mut quick, &mut store, vec![button(false)]);
        assert!(ctx.memory(|m| m.any_popup_open()));
        let escape = |pressed| Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        quick_frame(
            &ctx,
            &mut quick,
            &mut store,
            vec![escape(true), escape(false)],
        );
        assert!(quick.visible && !ctx.memory(|m| m.any_popup_open()));
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[0])));
        quick_frame(&ctx, &mut quick, &mut store, vec![escape(true)]);
        assert!(!quick.visible && quick.has_draft());
        assert_eq!(quick.note.draft.body, "let x = 10;");
    }

    #[test]
    fn code_syntax_preserves_quick_text_and_only_manual_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut quick = Quick::default();
        let text = "завтра в 10:00 проверить #сервер";
        quick.open();
        quick.note.draft.body = text.into();
        quick.note.tags = "#код snippets/python".into();
        quick.open_task();
        assert!(quick.current().tags.is_empty());
        quick.open();
        assert!(quick.save(&mut store, &ctx));
        let entries = store.search("#код", false, 1).unwrap();
        assert_eq!(entries[0].syntax.as_deref(), Some("python"));
        assert_eq!(entries[0].body, text);
        assert_eq!(entries[0].tags, ["код", "snippets/python"]);
        assert!(store.tasks().unwrap().is_empty());
    }

    #[test]
    fn cannot_save_a_task_that_would_disappear_into_snippets() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut quick = Quick::default();
        quick.open_task();
        for (title, tags) in [
            ("Разобрать код", "#snippets/python"),
            ("Разобрать код #snippets", ""),
        ] {
            quick.task.draft.body = title.into();
            quick.task.tags = tags.into();
            assert!(!quick.save(&mut store, &ctx));
            assert!(quick.visible && quick.task.error.is_some());
            assert_eq!(quick.task.draft.body, title);
            assert_eq!(quick.task.tags, tags);
            assert!(store.search("", false, 1).unwrap().is_empty());
        }
        quick.task.draft.body = "Разобрать код".into();
        assert!(quick.save(&mut store, &ctx));
        assert_eq!(store.tasks().unwrap().len(), 1);
    }

    #[test]
    fn snippet_shortcut_retags_from_a_compact_popup_without_touching_source() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        let code = "  // привет #друг
rule sample { condition: true }
";
        quick.open();
        quick.note.draft.body = code.into();
        quick.note.tags = "#работа".into();
        let mut click = |quick: &mut Quick, text: &str| {
            quick_frame(&ctx, quick, &mut store, vec![]);
            if text.starts_with("#snippets/") {
                quick_frame(
                    &ctx,
                    quick,
                    &mut store,
                    vec![Event::Text("snippets/".into())],
                );
            }
            let area = quick_frame(&ctx, quick, &mut store, vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(label) if label.galley.text() == text => {
                        Some(label.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {text}"));
            assert!(
                ctx.screen_rect().contains_rect(area),
                "{text} clipped at {area:?}"
            );
            let pos = area.center();
            for pressed in [true, false] {
                quick_frame(
                    &ctx,
                    quick,
                    &mut store,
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
        };
        for (label, expected) in [
            ("#snippets/python", "работа snippets/python"),
            ("#snippets/yara", "работа snippets/yara"),
            ("Заметка", "работа"),
        ] {
            if label != "Заметка" {
                click(&mut quick, icon::PLUS);
            }
            click(&mut quick, label);
            assert_eq!(quick.note.tags, expected);
            assert_eq!(quick.note.draft.body, code);
            assert!(!ctx.memory(|m| m.any_popup_open()));
        }
    }

    #[test]
    fn quick_typing_marks_the_current_schedule_and_saves_the_recurrence() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick {
            visible: true,
            ..Default::default()
        };
        let schedule = "каждый понедельник среду и пятницу в 16:30";
        let input = format!("{schedule} Статус по проекту");
        ctx.memory_mut(|m| m.request_focus(Id::new("quick-body")));
        let mut frame = |events| quick_frame(&ctx, &mut quick, &mut store, events);
        frame(vec![]);
        let output = frame(vec![Event::Text(input.clone())]);
        let job = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text() == input => Some(&label.galley.job),
                _ => None,
            })
            .expect("same-frame schedule preview in the actual field");
        assert_eq!(job.sections.len(), 2);
        let marked = &job.sections[0];
        let title = &job.sections[1];
        assert_eq!(&input[marked.byte_range.clone()], schedule);
        assert_eq!(&input[title.byte_range.clone()], " Статус по проекту");
        assert!(marked.format.underline.width > 0.);
        assert_ne!(marked.format.background, title.format.background);
        assert_eq!(marked.format.font_id, title.format.font_id);
        let output = frame(vec![]);
        assert!(output.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(label) if label.galley.text().contains("Пн, Ср, Пт 16:30")
                && label.visual_bounding_rect().right() < 450.)));
        assert_eq!(quick.note.draft.body, input);
        assert!(quick.save(&mut store, &ctx));
        let body = &store.search("", false, 1).unwrap()[0].body;
        assert!(body.starts_with("- [ ] Статус по проекту @due("));
        assert!(body.ends_with("T16:30) @repeat(mo,we,fr)"));
    }

    #[test]
    fn clicking_the_deadline_keeps_a_plain_note() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let text = "завтра в 10:00 созвон с коллегой";
        let mut quick = Quick {
            visible: true,
            ..Default::default()
        };
        quick.note.draft.body = text.into();
        let mut frame = |events| quick_frame(&ctx, &mut quick, &mut store, events);
        let output = frame(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text().contains("Задача · Завтра 10:00") => {
                    Some(label.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("task preview in the quick header");
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        let plain = frame(vec![button(false)]);
        assert!(plain.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(label) if label.galley.text() == text
                && label.galley.job.sections.iter().all(|s| s.format.underline.width == 0.))));
        frame(vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }]);
        assert!(!quick.visible && !quick.note.task_disabled);
        assert_eq!(store.search("", false, 1).unwrap()[0].body, text);
    }

    #[test]
    fn quick_cancel_keeps_draft_and_save_only_closes_the_child() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        let mut quick = Quick {
            visible: true,
            ..Default::default()
        };
        quick.note.draft.body = "Срочное".into();
        quick.note.tags = "#test".into();
        quick.dismiss(&ctx);
        assert!(!quick.visible && quick.has_draft());
        assert!(store.search("", false, 10).unwrap().is_empty());
        quick.visible = true;
        let frame = ctx.run(RawInput::default(), |ctx| {
            assert!(quick.save(&mut store, ctx))
        });
        assert!(!quick.visible && !quick.has_draft());
        assert!(frame.viewport_output[&ViewportId::ROOT].commands.is_empty());
        assert_eq!(store.search("#test", false, 1).unwrap()[0].body, "Срочное");
    }
    fn picker_click(ctx: &Context, quick: &mut Quick, db: &mut Store, label: &str) {
        quick_frame(ctx, quick, db, vec![]);
        let output = quick_frame(ctx, quick, db, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        assert!(ctx.screen_rect().contains(pos));
        for pressed in [true, false] {
            quick_frame(
                ctx,
                quick,
                db,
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
    }

    #[test]
    fn quick_picker_searches_remembers_switches_and_returns_to_new_note() {
        let temp = tempfile::tempdir().unwrap();
        let mut db = Store::open(temp.path()).unwrap();
        let note = |body: &str| Draft {
            body: body.into(),
            ..Draft::default()
        };
        let a = db.insert(&note("Первая\n#работа/июнь")).unwrap();
        let b = db.insert(&note("Вторая")).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "Добавлено".into();
        picker_click(&ctx, &mut quick, &mut db, "Новая запись");
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Text("#работа".into())],
        );
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        quick_frame(&ctx, &mut quick, &mut db, vec![key(Key::Enter)]);
        assert_eq!(quick.destination.id(), Some(a));
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[0])));
        assert_eq!(quick.note.draft.body, "Добавлено");
        picker_click(&ctx, &mut quick, &mut db, "Дополнить");
        assert!(!quick.visible);
        assert_eq!(db.search("добавлено", false, 1).unwrap()[0].id, a);

        quick.open_task();
        quick.task.draft.body = "Другая задача".into();
        assert!(quick.save(&mut db, &ctx));
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        assert_eq!(quick.destination.id(), Some(a));
        picker_click(&ctx, &mut quick, &mut db, "Первая");
        picker_click(&ctx, &mut quick, &mut db, "Вторая");
        assert_eq!(quick.destination.id(), Some(b));
        quick.note.draft.body = "Другая строка".into();
        quick.blocked_note = Some(b);
        assert!(!quick.save(&mut db, &ctx));
        assert!(quick.has_draft());
        quick.blocked_note = None;
        assert!(quick.save(&mut db, &ctx));
        assert_eq!(
            db.search("строка", false, 1).unwrap()[0].body,
            "Вторая\nДругая строка"
        );

        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Вторая");
        quick_frame(&ctx, &mut quick, &mut db, vec![key(Key::Escape)]);
        assert!(quick.visible && !ctx.memory(|m| m.any_popup_open()));
        picker_click(&ctx, &mut quick, &mut db, "Вторая");
        picker_click(
            &ctx,
            &mut quick,
            &mut db,
            &format!("{}   Новая запись", icon::PLUS),
        );
        assert_eq!(quick.destination.id(), None);
        quick.note.draft.body = "Новая строка".into();
        assert!(quick.save(&mut db, &ctx));
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        assert_eq!(quick.destination.id(), None);
        assert_eq!(db.quick_targets("", None, 10).unwrap().len(), 4);
    }

    #[test]
    fn only_task_mode_promotes_an_undated_single_checkbox() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let ctx = Context::default();
        let mut quick = Quick::default();
        let text = "- [ ] Проверить";
        quick.open();
        quick.note.draft.body = text.into();
        assert!(quick.save(&mut db, &ctx));
        quick.open_task();
        quick.task.draft.body = text.into();
        assert!(quick.save(&mut db, &ctx));
        let mut index = stash::store::LibraryIndex::default();
        let (links, mut agenda, mut catalog) = db.refresh_index(&mut index)?;
        index.agenda(&links, &mut agenda, &mut catalog);
        assert_eq!(catalog.notes, 1);
        assert_eq!(agenda.len(), 1);
        let standalone = db.editor_entry(agenda[0].entry_id)?;
        assert_eq!(standalone.body, text);
        assert_eq!(standalone.tags, [tasks::ROOT]);
        let note = db.editor_entry(db.task_destinations("", None, 2)?[0].0)?;
        assert_eq!(note.body, text);
        assert!(note.tags.is_empty());
        Ok(())
    }

    #[test]
    fn quick_task_can_belong_to_a_section_and_appear_inside_a_note() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let source = db.insert(&Draft {
            body: "Обновление стенда\n#работа".into(),
            ..Default::default()
        })?;
        let area = db.add_place("Команда", false, None)?;
        let project = db.add_place("Stash", true, Some(area))?;
        let section = db.add_section(project, "Запуск")?;
        let location = Location {
            place: project,
            section: Some(section),
        };
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "Настроить мониторинг #devops".into();
        picker_click(&ctx, &mut quick, &mut db, "Задача");
        picker_click(&ctx, &mut quick, &mut db, "Проект или область");
        picker_click(&ctx, &mut quick, &mut db, "Запуск");
        assert_eq!(quick.note.properties.location, Some(location));
        picker_click(&ctx, &mut quick, &mut db, "Вставить в заметку");
        picker_click(&ctx, &mut quick, &mut db, "Обновление стенда");
        assert_eq!(quick.note.link.id(), Some(source));
        assert_eq!(quick.destination.id(), None);
        assert_eq!(quick.note.link.inherited, ["работа"]);
        let frame = quick_frame(&ctx, &mut quick, &mut db, vec![]);
        for label in [
            "Stash / Запуск",
            "В любое время",
            "#работа",
            "#devops",
            "Создать задачу",
        ] {
            assert!(frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == label && ctx.screen_rect().contains_rect(t.visual_bounding_rect()))),"missing {label}");
        }
        quick.note.draft.files.push(Incoming::Png(vec![1]));
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let task = db.tasks()?.pop().unwrap();
        assert_eq!(task.slot, tasks::Slot::Anytime);
        assert_eq!(db.planner(&[])?.location(task.entry_id), Some(location));
        let parent = db.editor_entry(source)?;
        assert_eq!(
            stash::store::embedded::blocks(&parent.body)[0].1,
            task.entry_id
        );
        assert!(parent.files.is_empty());
        let child = db.editor_entry(task.entry_id)?;
        assert_eq!(child.files.len(), 1);
        assert!(child.tags.iter().any(|tag| tasks::builtin(tag)));
        assert!(!child.tags.iter().any(|tag| tag == "работа"));
        let mut index = stash::store::LibraryIndex::default();
        let (links, mut agenda, mut catalog) = db.refresh_index(&mut index)?;
        index.agenda(&links, &mut agenda, &mut catalog);
        assert_eq!(agenda[0].inherited_tags, ["работа"]);
        assert!(!quick.has_draft());
        Ok(())
    }

    #[test]
    fn quick_task_date_popups_work_in_the_expanded_capture_viewport() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open_task();
        quick.task.draft.body = "Настроить мониторинг".into();
        for label in [
            "Входящие",
            "Этим вечером",
            "Напомнить",
            "18:00",
            "Крайний срок",
            "Завтра",
            "Создать задачу",
        ] {
            picker_click(&ctx, &mut quick, &mut db, label);
        }
        let task = db.tasks()?.pop().unwrap();
        let today = chrono::Local::now().date_naive();
        assert_eq!(task.slot, tasks::Slot::Evening);
        assert_eq!(task.due, Some(today));
        assert_eq!(task.time, chrono::NaiveTime::from_hms_opt(18, 0, 0));
        assert_eq!(task.deadline, today.succ_opt());
        Ok(())
    }

    #[test]
    fn pending_linked_task_survives_edit_conflicts_and_a_missing_parent() -> anyhow::Result<()> {
        use crate::store::ShelfAction;
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let source = db.insert(&Draft {
            body: "План".into(),
            ..Default::default()
        })?;
        let ctx = Context::default();
        let mut quick = Quick::default();
        assert!(quick.open_linked_task(source, "План", "Позвонить"));
        quick.dismiss(&ctx);
        assert!(!quick.open_planned_task(tasks::TaskDraft::default()));
        assert_eq!(quick.task.draft.body, "Позвонить");
        assert_eq!(quick.task.link.id(), Some(source));
        quick.blocked_note = Some(source);
        assert!(!quick.save(&mut db, &ctx));
        quick.blocked_note = None;
        db.change_shelf(&[source], ShelfAction::Archive, 0)?;
        assert!(!quick.save(&mut db, &ctx));
        assert!(db.tasks()?.is_empty());
        assert!(quick.visible && quick.has_draft());
        db.change_shelf(&[source], ShelfAction::Unarchive, 0)?;
        assert!(quick.save(&mut db, &ctx));
        assert_eq!(db.tasks()?.len(), 1);
        assert_eq!(
            stash::store::embedded::blocks(&db.editor_entry(source)?.body).len(),
            1
        );
        Ok(())
    }

    #[test]
    fn planned_task_keeps_deadline_when_text_changes_planned_date() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let area = db.add_place("Дом", false, None)?;
        let location = Location {
            place: area,
            section: None,
        };
        let today = chrono::Local::now().date_naive();
        let deadline = today.checked_add_days(chrono::Days::new(4));
        let mut quick = Quick::default();
        assert!(quick.open_planned_task(tasks::TaskDraft {
            title: "Выбрать билеты завтра".into(),
            tags: vec!["отпуск".into()],
            due: Some(today),
            deadline,
            ..Default::default()
        }));
        quick.set_location(Some(location));
        assert!(quick.save(&mut db, &Context::default()));
        let item = db.tasks()?.pop().unwrap();
        assert_eq!(item.due, today.succ_opt());
        assert_eq!(item.deadline, deadline);
        assert!(item.inherited_tags.iter().any(|t| t == "отпуск"));
        assert_eq!(db.planner(&[])?.location(item.entry_id), Some(location));
        assert_eq!(quick.task.properties.location, None);
        Ok(())
    }

    #[test]
    fn auto_task_never_appends_to_the_remembered_note() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut db = Store::open(tmp.path())?;
        let note = db.insert(&Draft {
            body: "Список".into(),
            ..Default::default()
        })?;
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Новая запись");
        picker_click(&ctx, &mut quick, &mut db, "Список");
        quick.note.draft.body = "Завтра в 11:00 купить билеты".into();
        assert!(quick.save(&mut db, &ctx));
        let task = db.tasks()?.pop().unwrap();
        let entry = db.editor_entry(task.entry_id)?;
        assert!(entry.tags.iter().any(|tag| tasks::builtin(tag)));
        assert_eq!(db.editor_entry(note)?.body, "Список");
        assert_eq!(quick.destination.id(), Some(note));
        quick.set_remember_minutes(0);
        quick.open_task();
        picker_click(&ctx, &mut quick, &mut db, "Заметка");
        assert_eq!(quick.destination.id(), None);
        Ok(())
    }

    #[test]
    fn typed_system_tags_switch_the_current_draft_without_changing_its_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let old = db
            .insert(&Draft {
                body: "Протокол".into(),
                ..Default::default()
            })
            .unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open_task();
        quick.task.draft.body = "Отдельный черновик".into();
        quick.open();
        picker_click(&ctx, &mut quick, &mut db, "Новая запись");
        picker_click(&ctx, &mut quick, &mut db, "Протокол");
        quick.note.tags = "работа".into();
        for ch in "Проверить импорт завтра в 10:00 #tasks".chars() {
            quick_frame(&ctx, &mut quick, &mut db, vec![Event::Text(ch.to_string())]);
        }
        assert!(quick.note.is_task(false));
        assert_eq!(quick.note.draft.body, "Проверить импорт завтра в 10:00");
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[0])));
        assert_eq!(quick.height(), EXPANDED);
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Paste("\nОписание".into())],
        );
        assert!(quick.save(&mut db, &ctx));
        let found = db.tasks().unwrap().pop().unwrap();
        assert_ne!(old, found.entry_id);
        assert_eq!(found.title, "Проверить импорт");
        assert_eq!(found.time, chrono::NaiveTime::from_hms_opt(10, 0, 0));
        assert_eq!(db.editor_entry(old).unwrap().body, "Протокол");
        let entry = db.editor_entry(found.entry_id).unwrap();
        assert!(entry.body.ends_with("\nОписание"));
        assert!(!entry.body.contains("#tasks"));
        assert!(entry.tags.iter().any(|s| s == "работа"));
        assert_eq!(quick.task.draft.body, "Отдельный черновик");
    }

    #[test]
    fn selecting_note_tab_keeps_an_ordinary_note_even_with_a_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        let text = "Завтра в 10:00 обсудить бюджет #финансы";
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Paste(format!("#tasks {text}"))],
        );
        assert!(quick.note.is_task(false));
        picker_click(&ctx, &mut quick, &mut db, "Заметка");
        assert!(!quick.note.is_task(false));
        assert_eq!(quick.height(), COMPACT);
        assert!(quick.save(&mut db, &ctx));
        assert!(db.tasks().unwrap().is_empty());
        assert_eq!(db.search("#финансы", false, 1).unwrap()[0].body, text);
    }

    #[test]
    fn quick_snippet_prefixes_do_not_steal_code_or_comment_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        for lang in ["python", "json", "cpp", "csharp", "yara"] {
            quick.open();
            quick_frame(&ctx, &mut quick, &mut db, vec![]);
            let token = format!("#snippets/{lang}");
            for ch in token.chars() {
                quick_frame(&ctx, &mut quick, &mut db, vec![Event::Text(ch.to_string())]);
            }
            assert_eq!(quick.note.snippet().unwrap().language, lang);
            assert_eq!(quick.note.draft.body, "");
            quick_frame(&ctx, &mut quick, &mut db, vec![Event::Text(" ".into())]);
            let code = "    print(42) #tasks #snippets/sql\n";
            quick_frame(&ctx, &mut quick, &mut db, vec![Event::Paste(code.into())]);
            assert_eq!(quick.note.draft.body, code);
            assert_eq!(quick.note.snippet().unwrap().language, lang);
            assert!(quick.save(&mut db, &ctx));
            let entry = db.search(&token, false, 1).unwrap().remove(0);
            assert_eq!(entry.body, code);
            assert_eq!(entry.syntax.as_deref(), Some(lang));
        }
        assert!(db.tasks().unwrap().is_empty());
    }

    #[test]
    fn custom_language_uses_plain_text_and_keeps_source_literal() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        let body = "print(42) #tasks/пример";
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Paste(format!("#snippets/свои/пример {body}"))],
        );
        assert_eq!(quick.note.snippet().unwrap().language, "text");
        assert_eq!(quick.note.draft.body, body);
        assert!(quick.save(&mut db, &ctx));
        let entry = db
            .search("#snippets/свои/пример", false, 1)
            .unwrap()
            .remove(0);
        assert_eq!(entry.body, body);
        assert_eq!(entry.syntax.as_deref(), Some("text"));
        assert!(db.tasks().unwrap().is_empty());
    }

    #[test]
    fn inline_file_turns_into_a_card_without_leaking_a_token_into_the_code() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "print(42)".into();
        let id = quick.fields()[0];
        quick
            .note
            .attach(&ctx, id, false, vec![Incoming::Png(vec![1])]);
        assert!(!quick.note.draft.inline.is_empty());
        picker_click(&ctx, &mut quick, &mut db, "Сниппет");
        assert_eq!(quick.note.draft.body, "print(42)");
        assert_eq!(quick.note.draft.files.len(), 1);
        assert!(quick.note.draft.inline.is_empty());
        quick.note.draft.snippet_title = "Проверка".into();
        picker_click(&ctx, &mut quick, &mut db, "Заметка");
        assert_eq!(quick.note.draft.body, "Проверка\nprint(42)");
        assert!(save_with_files(&mut quick, &mut db, &ctx));
        let entry = db.search("Проверка", false, 1).unwrap().remove(0);
        assert_eq!(entry.files.len(), 1);
        assert_eq!(entry.body, "Проверка\nprint(42)");
        assert_eq!(entry.syntax, None);
    }

    #[test]
    fn protected_literals_do_not_change_the_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        let text = "Пример `#tasks` и `#tasks/личное`\n~~~\n#snippets/python\n~~~";
        quick_frame(&ctx, &mut quick, &mut db, vec![Event::Paste(text.into())]);
        assert!(!quick.note.is_task(false) && quick.note.snippet().is_none());
        assert!(quick.save(&mut db, &ctx));
        assert_eq!(db.search("Пример", false, 1).unwrap()[0].body, text);
    }

    #[test]
    fn quick_tag_picker_filters_and_creates_labels_without_stealing_the_body() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick.note.draft.body = "Запись".into();
        picker_click(&ctx, &mut quick, &mut db, icon::PLUS);
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[1])));
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Text("#проект/отчёт".into())],
        );
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                modifiers: Modifiers::NONE,
                repeat: false,
            }],
        );
        assert_eq!(quick.note.tags, "проект/отчёт");
        assert_eq!(quick.note.draft.body, "Запись");
        assert!(ctx.memory(|m| m.has_focus(quick.fields()[0])));
    }

    #[test]
    fn typing_a_path_after_tasks_starts_an_independent_label() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        let text = "Список #tasks/личное";
        for ch in text.chars() {
            quick_frame(&ctx, &mut quick, &mut db, vec![Event::Text(ch.to_string())]);
        }
        assert!(quick.note.is_task(false));
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }],
        );
        assert!(!quick.visible);
        assert_eq!(db.tasks().unwrap()[0].inherited_tags, ["личное"]);
        assert!(db.search("#tasks/личное", false, 1).unwrap().is_empty());
        assert_eq!(
            db.search("#личное", false, 1).unwrap()[0].body,
            "- [ ] Список"
        );

        quick.open();
        quick_frame(&ctx, &mut quick, &mut db, vec![]);
        quick_frame(
            &ctx,
            &mut quick,
            &mut db,
            vec![Event::Paste("Прочитать #tasks/книги".into())],
        );
        assert!(quick.note.is_task(false));
        assert_eq!(quick.note.draft.body, "Прочитать");
        assert_eq!(parse_tags(&quick.note.tags), ["tasks", "книги"]);
        assert!(quick.save(&mut db, &ctx));
        assert!(!db.catalog().unwrap().is_parent("tasks"));
        assert_eq!(db.tasks().unwrap()[0].inherited_tags, ["книги"]);
    }

    #[test]
    fn swapping_inline_files_for_cards_restores_original_whitespace() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let id = Id::new("quick-body");
        for text in [
            "  print(42)",
            "  print(42)\n",
            "  print(42)\n\n",
            "  print(42)\n\n\n",
        ] {
            let mut quick = QuickDraft::default();
            quick.draft.body = text.into();
            Quick::reset_fields(&ctx, [id, Id::new("quick-tags")]);
            quick.attach(
                &ctx,
                id,
                false,
                vec![Incoming::Png(vec![0]), Incoming::File("build.log".into())],
            );
            assert_eq!(quick.draft.inline.len(), 2);
            quick.draft.body.push_str("#snippets/python");
            quick.extract_system(&ctx, id, true);
            assert_eq!(quick.draft.body, text);
            assert_eq!(quick.draft.files.len(), 2);
            assert!(quick.draft.inline.is_empty());
        }
    }

    #[test]
    fn completion_in_the_task_draft_can_switch_to_code_and_back() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(tmp.path()).unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut quick = Quick::default();
        quick.open_task();
        let catalog = [("snippets/python".into(), 0), ("tasks".into(), 0)];
        let mut frame = |quick: &mut Quick, events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, EXPANDED))),
                    ..Default::default()
                },
                |ctx| {
                    quick.draw(ctx, &mut db, &catalog);
                },
            );
        };
        frame(&mut quick, vec![]);
        frame(&mut quick, vec![Event::Text("#snippets/py".into())]);
        frame(
            &mut quick,
            vec![Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                modifiers: Modifiers::NONE,
                repeat: false,
            }],
        );
        assert_eq!(quick.task.snippet().unwrap().language, "python");
        assert!(!quick.task.is_task(true));
        frame(&mut quick, vec![Event::Paste("print(42)".into())]);
        assert_eq!(quick.task.draft.body, "print(42)");
        picker_click(&ctx, &mut quick, &mut db, "Заметка");
        assert!(quick.task.snippet().is_none() && !quick.task.is_task(true));
        assert_eq!(quick.task.draft.body, "print(42)");
        assert!(quick.save(&mut db, &ctx));
        assert!(db.tasks().unwrap().is_empty());
    }
}
