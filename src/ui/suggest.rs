//! In-place tag, slash command and wikilink completion shared by the library and quick editor.
mod editing;
mod lists;
mod slash;
mod wiki;
use super::*;
use eframe::egui::{
    text::{CCursor, CCursorRange},
    text_edit::TextEditOutput,
};
use stash::snippets;
use std::{borrow::Cow, ops::Range, sync::Arc};

const ROW: f32 = 27.;
const PAD: f32 = 4.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Body,
    Manual,
    InlineSnippet,
    Code,
    TaskTitle,
    TaskTags,
}

enum Choices {
    Tags(Vec<String>),
    Commands(slash::Matches),
    Links(wiki::Matches),
}

impl Choices {
    fn len(&self) -> usize {
        match self {
            Self::Tags(tags) => tags.len(),
            Self::Commands(commands) => commands.len(),
            Self::Links(links) => links.len(),
        }
    }

    fn replacement(&self, index: usize) -> Cow<'_, str> {
        match self {
            Self::Tags(tags) => Cow::Borrowed(&tags[index]),
            Self::Commands(commands) => Cow::Owned(commands.replacement(index)),
            Self::Links(links) => Cow::Owned(links.replacement(index)),
        }
    }
}

#[derive(Clone)]
struct Menu {
    source: Source,
    field: Id,
    pass: u64,
    span: Range<usize>,
    cursor: usize,
    fragment: String,
    // One snapshot per text change. Cursor movement reuses it and paints
    // only the rows that fit in the viewport, even for a large tag tree.
    choices: Arc<Choices>,
    selected: usize,
    rect: Rect,
    first: usize,
}

fn key(ctx: &Context) -> Id {
    Id::new(("tag-completion", ctx.viewport_id()))
}

fn current(ctx: &Context) -> Option<Menu> {
    let key = key(ctx);
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<Menu>(key))
        .filter(|menu| menu.pass + 1 >= pass && ctx.memory(|m| m.has_focus(menu.field)))
}

/// Called before Esc can navigate away from the editor or hide the quick window.
pub(super) fn choosing(ctx: &Context, id: Id) -> bool {
    current(ctx).is_some_and(|m| {
        m.field == id
            && ctx.input(|i| {
                i.pointer.interact_pos().is_some_and(|p| m.rect.contains(p))
                    || i.key_pressed(Key::Enter)
                    || i.key_pressed(Key::Escape)
            })
    })
}

pub(crate) fn dismiss_suggestions(ctx: &Context) -> bool {
    let Some(menu) = current(ctx) else {
        return false;
    };
    let key = key(ctx);
    ctx.data_mut(|data| data.remove::<Menu>(key));
    ctx.memory_mut(|m| m.request_focus(menu.field));
    true
}

fn manual_span(text: &str, cursor: usize) -> Option<Range<usize>> {
    let split = |c: &char| c.is_whitespace() || *c == ',';
    let (before, after) = text.split_at(text.byte_index_from_char_index(cursor));
    let left = before.chars().rev().take_while(|ch| !split(ch)).count();
    let right = after.chars().take_while(|ch| !split(ch)).count();
    (left > 0).then_some(cursor - left..cursor + right)
}

impl Menu {
    fn tag_choices(
        text: &str,
        cursor: usize,
        source: Source,
        tags: &[(String, usize)],
    ) -> Option<(Range<usize>, Vec<String>)> {
        if source == Source::Code {
            return None;
        }
        let span = if !matches!(source, Source::Manual | Source::TaskTags) {
            stash::tags::active(text, cursor)?
        } else {
            manual_span(text, cursor)?
        };
        let fragment = text.char_range(span.clone());
        let hash = fragment.starts_with('#');
        let prefix = text
            .char_range(span.start..cursor)
            .trim_start_matches('#')
            .to_lowercase();
        if source == Source::InlineSnippet && !snippets::is_snippet(&prefix) {
            return None;
        }
        // Enter after an exact #snippets/c or #snippets/js should not turn
        // that tag into #snippets/cpp or #snippets/json.
        if stash::tags::builtin(&prefix)
            && prefix.eq_ignore_ascii_case(fragment.trim_start_matches('#'))
        {
            return None;
        }
        let languages = prefix.len() >= 3;
        let task = matches!(source, Source::TaskTitle | Source::TaskTags);
        let mut choices: Vec<_> = tags
            .iter()
            .filter(|(tag, _)| {
                (!task || !crate::store::tasks::builtin(tag))
                    && (!snippets::is_snippet(tag) || (!task && (languages || !tag.contains('/'))))
                    && (prefix.is_empty() || tag.to_lowercase().starts_with(&prefix))
            })
            .map(|(tag, _)| if hash { format!("#{tag}") } else { tag.clone() })
            .filter(|replacement| replacement != fragment)
            .collect();
        if choices.is_empty() {
            return None;
        }
        if !languages {
            choices.sort_by_key(|tag| snippets::is_snippet(tag));
        }
        Some((span, choices))
    }

    fn new(
        ctx: &Context,
        field: Id,
        text: &str,
        cursor: usize,
        source: Source,
        tags: &[(String, usize)],
    ) -> Option<Self> {
        let (span, choices) = if let Some(part) = wiki::active(text, cursor, source) {
            let links = wiki::Matches::new(ctx, &part)?;
            (part.span, Choices::Links(links))
        } else if let Some((span, commands)) = slash::active(text, cursor, source) {
            (span, Choices::Commands(commands))
        } else {
            let (span, tags) = Self::tag_choices(text, cursor, source, tags)?;
            (span, Choices::Tags(tags))
        };
        Some(Self {
            source,
            field,
            pass: 0,
            fragment: text.char_range(span.clone()).to_owned(),
            span,
            cursor,
            choices: Arc::new(choices),
            selected: 0,
            rect: Rect::NOTHING,
            first: 0,
        })
    }

    fn row_height(&self) -> f32 {
        match self.choices.as_ref() {
            Choices::Tags(_) | Choices::Commands(_) => ROW,
            Choices::Links(_) => 42.,
        }
    }

    // Consume only unmodified navigation keys while the list is actually visible.
    // Handle a press before TextEdit drops focus when clicking outside its rect.
    fn accept(&mut self, ctx: &Context) -> bool {
        ctx.input_mut(|input| {
            if input.pointer.primary_pressed() {
                if let Some(pos) = input.pointer.interact_pos() {
                    if self.rect.shrink(PAD).contains(pos) {
                        let row = ((pos.y - self.rect.top() - PAD) / self.row_height()) as usize;
                        self.selected = (self.first + row).min(self.choices.len() - 1);
                        return true;
                    }
                }
            }
            let visible = ((self.rect.height() - 2. * PAD) / self.row_height()).round() as usize;
            if (1..self.choices.len()).contains(&visible)
                && input.modifiers.is_none()
                && input
                    .pointer
                    .hover_pos()
                    .is_some_and(|p| self.rect.contains(p))
            {
                let scroll = std::mem::take(&mut input.raw_scroll_delta.y);
                input.smooth_scroll_delta.y = 0.;
                if scroll != 0. {
                    let step = if scroll < 0. { 1 } else { -1 };
                    self.first = self
                        .first
                        .saturating_add_signed(step)
                        .min(self.choices.len() - visible);
                    self.selected = self.selected.clamp(self.first, self.first + visible - 1);
                }
            }
            // A final character and Enter can arrive in one frame. Never
            // apply the previous frame's suggestion to a new fragment.
            if !input.modifiers.is_none()
                || input
                    .events
                    .iter()
                    .any(|e| matches!(e, Event::Text(_) | Event::Paste(_)))
            {
                return false;
            }
            let down = input.count_and_consume_key(Modifiers::NONE, Key::ArrowDown);
            let up = input.count_and_consume_key(Modifiers::NONE, Key::ArrowUp);
            let count = self.choices.len();
            self.selected = (self.selected + down + count - up % count) % count;
            input.consume_key(Modifiers::NONE, Key::Enter)
                || input.consume_key(Modifiers::NONE, Key::Tab)
        })
    }

    fn apply(&self, ctx: &Context, text: &mut String) {
        if (self.field == Id::new("draft") || self.field == Id::new("edit-body"))
            && matches!(self.choices.as_ref(), Choices::Commands(commands) if commands.task(self.selected))
        {
            text.delete_char_range(self.span.clone());
            let mut state = TextEdit::load_state(ctx, self.field).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(self.span.start))));
            state.store(ctx, self.field);
            embedded::convert(ctx);
            return;
        }
        let replacement = self.choices.replacement(self.selected);
        let chosen = replacement.as_ref();
        text.delete_char_range(self.span.clone());
        let system = |t: &str| snippets::is_snippet(t) || crate::store::tasks::builtin(t);
        let previous = (self.source == Source::Manual && system(chosen))
            .then(|| crate::app::parse_tags(text))
            .filter(|tags| tags.iter().any(|t| system(t)));
        let position = if let Some(mut tags) = previous {
            if crate::store::tasks::builtin(chosen) {
                crate::store::tasks::assign(&mut tags);
            } else {
                snippets::assign(&mut tags, chosen);
            }
            *text = tags.join(" ");
            text.chars().count()
        } else {
            self.span.start + text.insert_text(chosen, self.span.start)
        };
        let cursor = match self.choices.as_ref() {
            Choices::Commands(commands) => commands.cursor(self.selected, self.span.start),
            _ => CCursorRange::one(CCursor::new(position)),
        };
        let mut state = TextEdit::load_state(ctx, self.field).unwrap_or_default();
        state.cursor.set_char_range(Some(cursor));
        state.store(ctx, self.field);
    }

    fn show(mut self, ctx: &Context, caret: Rect) {
        let bounds = ctx.screen_rect().shrink(5.);
        let below = bounds.bottom() - caret.bottom() - PAD;
        let above = caret.top() - bounds.top() - PAD;
        let rows = self.choices.len().min(6);
        let height = self.row_height();
        let up = below < height * rows as f32 + 2. * PAD && above > below;
        let space = if up { above } else { below };
        let visible = rows.min(((space - 2. * PAD) / height) as usize);
        if visible == 0 || bounds.width() < 80. {
            return;
        }
        self.first = self
            .first
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(visible))
            .min(self.choices.len() - visible);
        let width: f32 = match self.choices.as_ref() {
            Choices::Tags(_) | Choices::Commands(_) => 235.,
            Choices::Links(_) => 360.,
        };
        let size = vec2(
            width.min(bounds.width()),
            height * visible as f32 + 2. * PAD,
        );
        let x = caret.left().clamp(bounds.left(), bounds.right() - size.x);
        let y = if up {
            caret.top() - PAD - size.y
        } else {
            caret.bottom() + PAD
        };
        self.rect = Rect::from_min_size(pos2(x, y), size);
        let colors = palette(ctx);
        let id = key(ctx);
        Area::new(id.with("area"))
            .fixed_pos(self.rect.min)
            .default_size(size)
            .order(Order::Foreground)
            .fade_in(false)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                let p = ui.painter();
                p.rect_filled(self.rect, 8, colors.panel);
                p.rect_stroke(
                    self.rect,
                    8,
                    Stroke::new(1_f32, colors.line),
                    StrokeKind::Inside,
                );
                let pointer = ui.input(|i| i.pointer.hover_pos());
                for i in self.first..self.first + visible {
                    let start = self.rect.min + vec2(PAD, PAD + (i - self.first) as f32 * height);
                    let row = Rect::from_min_size(start, vec2(size.x - 2. * PAD, height));
                    let hover = pointer.is_some_and(|pos| row.contains(pos));
                    if hover {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let selected = i == self.selected;
                    if selected || hover {
                        let fill = if hover {
                            super::theme::mix(
                                colors.panel,
                                colors.accent,
                                if selected { 23 } else { 14 },
                            )
                        } else {
                            colors.tint
                        };
                        p.rect_filled(row, 6, fill);
                    }
                    let tag = match self.choices.as_ref() {
                        Choices::Links(links) => {
                            links.draw(ui, row, i, selected, colors);
                            continue;
                        }
                        Choices::Commands(commands) => {
                            commands.draw(ui, row, i, selected, colors);
                            continue;
                        }
                        Choices::Tags(tags) => &tags[i],
                    };
                    let mut offset = 8.;
                    if let Some(mark) = tag_icons::get(ctx, tag) {
                        mark.paint(
                            ui,
                            row.left_center() + vec2(15., 0.),
                            16.,
                            if selected {
                                colors.accent
                            } else {
                                colors.muted
                            },
                        );
                        offset = 29.;
                    }
                    p.with_clip_rect(row.shrink(3.)).text(
                        row.left_center() + vec2(offset, 0.),
                        Align2::LEFT_CENTER,
                        tag,
                        FontId::proportional(14.),
                        if selected { colors.accent } else { colors.ink },
                    );
                }
                if visible < self.choices.len() {
                    let height = self.rect.height() - 2. * PAD;
                    let count = self.choices.len() as f32;
                    let thumb = (height * visible as f32 / count).max(10.);
                    let y = (height - thumb) * self.first as f32
                        / (self.choices.len() - visible) as f32;
                    let pos = pos2(self.rect.right() - PAD, self.rect.top() + PAD + y);
                    p.rect_filled(Rect::from_min_size(pos, vec2(2., thumb)), 1, colors.muted);
                }
            });
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                self.field,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    tab: true,
                    escape: true,
                },
            )
        });
        self.pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|data| data.insert_temp(id, self));
    }
}

/// Use character offsets for egui, including non-ASCII selections.
pub(super) fn insert_at(ctx: &Context, id: Id, text: &mut String, value: &str) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let len = text.chars().count();
    let selection = state
        .cursor
        .char_range()
        .map(|r| r.primary.index.min(r.secondary.index)..r.primary.index.max(r.secondary.index))
        .filter(|r| r.end <= len)
        .unwrap_or(len..len);
    text.delete_char_range(selection.clone());
    let offset = selection.start + text.insert_text(value, selection.start);
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(offset))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

pub(super) fn field(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    source: Source,
    tags: &[(String, usize)],
    draw: impl FnOnce(&mut Ui, &mut String) -> TextEditOutput,
) -> Response {
    let mut previous = current(ui.ctx()).filter(|menu| menu.field == id);
    if previous.is_some() {
        let key = key(ui.ctx());
        ui.ctx().data_mut(|data| data.remove::<Menu>(key));
    }
    let accept = previous.as_mut().is_some_and(|m| {
        if m.fragment == text.char_range(m.span.clone()) && m.accept(ui.ctx()) {
            m.apply(ui.ctx(), text);
            return true;
        }
        false
    });
    let indented = !accept
        && matches!(source, Source::Body | Source::InlineSnippet | Source::Code)
        && editing::tab(ui.ctx(), id, text, source == Source::Body);
    let start_link = id.with("insert-link");
    let inserting = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<bool>(start_link))
        .unwrap_or(false);
    if inserting {
        insert_at(ui.ctx(), id, text, "[[");
    }
    // egui places a caret on secondary press. Keep the range the user
    // right-clicked so the menu and the eventual edit share one selection.
    let editor = id == Id::new("draft") || id == Id::new("edit-body");
    let preserve = (editor && ui.input(|i| i.pointer.secondary_pressed()))
        .then(|| TextEdit::load_state(ui.ctx(), id))
        .flatten()
        .and_then(|state| state.cursor.char_range())
        .filter(|r| r.primary.index != r.secondary.index);
    let mut out = draw(ui, text);
    if id == Id::new("edit-body") {
        editing::restore_caret(ui, &out);
    }
    editing::double_click(ui.ctx(), &mut out);
    if let Some(range) =
        preserve.filter(|_| out.response.contains_pointer() && !out.response.changed())
    {
        out.state.cursor.set_char_range(Some(range));
        out.cursor_range = out.state.cursor.range(&out.galley);
        out.state.clone().store(ui.ctx(), id);
    }
    if inserting || indented {
        out.response.mark_changed();
    }
    let selected = out
        .state
        .cursor
        .char_range()
        .filter(|r| editor && r.primary.index != r.secondary.index);
    let links = matches!(source, Source::Body | Source::TaskTitle);
    if links || selected.is_some() {
        out.response.context_menu(|ui| {
            if let Some(range) = selected {
                let [start, end] = range.sorted();
                let selected_text = text.char_range(start.index..end.index);
                crate::ui::transforms::menu(ui, selected_text);
                crate::ui::fragments::editor(ui, selected_text);
            }
            if editor
                && source == Source::Body
                && ui
                    .button(format!(
                        "{}   Превратить строку в задачу    Ctrl+Shift+T",
                        icon::CHECK_CIRCLE
                    ))
                    .clicked()
            {
                embedded::convert(ui.ctx());
                ui.close_menu();
            }
            if links
                && ui
                    .button(format!("{}   Вставить ссылку…", icon::LINK))
                    .clicked()
            {
                ui.ctx().data_mut(|d| d.insert_temp(start_link, true));
                ui.close_menu();
            }
        });
    }
    if accept {
        out.response.request_focus();
        out.response.mark_changed();
        ui.ctx().request_repaint();
        return out.response;
    }
    if source == Source::Body && lists::continue_list(ui.ctx(), text, &mut out) {
        return out.response;
    }
    if let Some(range) = out.cursor_range.filter(|r| r.is_empty()) {
        let cursor = range.primary.ccursor.index;
        let menu = if out.response.changed() {
            Menu::new(ui.ctx(), id, text, cursor, source, tags)
        } else {
            previous.filter(|m| m.cursor == cursor && m.fragment == text.char_range(m.span.clone()))
        };
        if let Some(menu) = menu {
            let mut caret = out
                .galley
                .pos_from_cursor(&range.primary)
                .translate(out.galley_pos.to_vec2());
            // Automatic scrolling can lag behind the caret for a few frames.
            // Anchor at the edge until it catches up, but honor manual scrolling.
            let clip = ui.clip_rect();
            let scrolled = ui.input(|i| i.pointer.any_down() || i.raw_scroll_delta != Vec2::ZERO);
            if clip.height() >= caret.height() && (clip.intersects(caret) || !scrolled) {
                let y = caret
                    .top()
                    .clamp(clip.top(), clip.bottom() - caret.height());
                caret = caret.translate(vec2(0., y - caret.top()));
                menu.show(ui.ctx(), caret);
            }
        }
    }
    out.response
}

pub(super) struct Body<'a> {
    pub height: f32,
    pub font: FontId,
    pub hint: &'a str,
    pub previous: Option<&'a str>,
    pub auto: bool,
}

pub(super) fn body(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    tags: &[(String, usize)],
    options: Body<'_>,
) -> Response {
    body_inline(ui, id, text, tags, options, None)
}

pub(super) fn body_inline(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    tags: &[(String, usize)],
    options: Body<'_>,
    mut inline: Option<&mut super::attachment::Inline<'_, '_>>,
) -> Response {
    field(ui, id, text, Source::Body, tags, |ui, buffer| {
        let now = chrono::Local::now().naive_local();
        let cursor = TextEdit::load_state(ui.ctx(), id).and_then(|state| state.cursor.char_range());
        // TextEdit lays out both sides of a keystroke before storing its new
        // cursor. At a line end Backspace would briefly activate the next
        // line, hide the heading marker and shift the entire heading left.
        let before_delete = (buffer.len() <= task_input::MAX_LIVE_BYTES
            && ui.input(|i| i.key_pressed(Key::Backspace)))
        .then(|| buffer.chars().count());
        let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
            let spans = task_input::spans(text, options.previous, options.auto, now);
            let mut job =
                task_input::highlight_job(ui, text, wrap_width, options.font.clone(), &spans);
            let active = cursor.map(|range| {
                let removed = before_delete.map_or(0, |n| n.saturating_sub(text.chars().count()));
                if removed == 0 {
                    range
                } else {
                    let end = range.sorted()[1].index;
                    CCursorRange::one(CCursor::new(end.saturating_sub(removed)))
                }
            });
            if super::quick::is_body(id) {
                super::quick::heading(ui.ctx(), &mut job);
            }
            markdown::style_source(ui.ctx(), &mut job, active);
            if let Some(files) = &mut inline {
                files.layout(ui, &mut job);
            }
            ui.fonts(|f| f.layout_job(job))
        };
        let out = TextEdit::multiline(buffer)
            .lock_focus(true)
            .id(id)
            .font(options.font.clone())
            .layouter(&mut layouter)
            .frame(false)
            .min_size(vec2(ui.available_width(), options.height))
            .desired_rows(3)
            .hint_text(RichText::new(options.hint).color(palette(ui.ctx()).muted))
            .desired_width(f32::INFINITY)
            .show(ui);
        if let Some(files) = &mut inline {
            files.paint(ui, &out);
        }
        if out.state.cursor.char_range() != cursor {
            ui.ctx().request_repaint();
        }
        out
    })
}

pub(super) fn tags(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    width: f32,
    tags: &[(String, usize)],
    task: bool,
) -> Response {
    let source = if task {
        Source::TaskTags
    } else {
        Source::Manual
    };
    field(ui, id, text, source, tags, |ui, buffer| {
        TextEdit::singleline(buffer)
            .id(id)
            .frame(false)
            .hint_text(RichText::new("Теги через пробел").color(palette(ui.ctx()).muted))
            .font(FontId::proportional(14.))
            .desired_width(width - 8.)
            .min_size(vec2(width, 30.))
            .vertical_align(Align::Center)
            .show(ui)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<(String, usize)> {
        vec![
            ("Работа".into(), 5),
            ("Радар".into(), 2),
            ("город".into(), 1),
            ("путь".into(), 2),
            ("путь/подтег".into(), 2),
            ("путь/подтег/ещё".into(), 1),
            ("путём/другой".into(), 1),
        ]
    }

    pub(super) fn press(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    pub(super) fn frame(
        ctx: &Context,
        text: &mut String,
        multiline: bool,
        events: Vec<Event>,
    ) -> FullOutput {
        frame_with_tags(ctx, text, multiline, events, &catalog())
    }

    fn frame_with_tags(
        ctx: &Context,
        text: &mut String,
        multiline: bool,
        events: Vec<Event>,
        choices: &[(String, usize)],
    ) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(450., 205.))),
            events,
            ..Default::default()
        };
        let id = Id::new("field");
        ctx.run(input, |ctx| {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                assert!(dismiss_suggestions(ctx));
            }
            CentralPanel::default().show(ctx, |ui| {
                if multiline {
                    ScrollArea::vertical().max_height(100.).show(ui, |ui| {
                        body(
                            ui,
                            id,
                            text,
                            choices,
                            Body {
                                height: 100.,
                                font: FontId::proportional(15.),
                                hint: "",
                                previous: None,
                                auto: true,
                            },
                        );
                    });
                } else {
                    ui.add_space(148.);
                    tags(ui, id, text, 250., choices, false);
                }
            });
        })
    }

    fn type_prefix(text: &mut String, prefix: &str, multiline: bool) -> Context {
        let ctx = Context::default();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, text, multiline, vec![]);
        frame(&ctx, text, multiline, vec![Event::Text(prefix.into())]);
        ctx
    }

    #[test]
    fn built_in_snippet_choices_stay_out_of_generic_lists_and_code_comments() {
        let tags = vec![
            ("snippets".into(), 0),
            ("snippets/python".into(), 0),
            ("snippets/yara".into(), 0),
            ("работа".into(), 1),
        ];
        let menu = |s: &str, field| {
            Menu::tag_choices(s, s.chars().count(), field, &tags).map(|(_, tags)| tags)
        };
        assert_eq!(menu("#", Source::Body).unwrap(), &["#работа", "#snippets"]);
        assert_eq!(
            menu("sni", Source::Manual).unwrap(),
            &["snippets", "snippets/python", "snippets/yara"]
        );
        assert!(menu("#snippets", Source::Body).is_none());
        assert_eq!(menu("#", Source::TaskTitle).unwrap(), &["#работа"]);
        assert!(menu("sni", Source::TaskTags).is_none());
        let js = [("snippets/js".into(), 0), ("snippets/json".into(), 0)];
        let exact = "#snippets/js";
        assert!(Menu::tag_choices(exact, exact.len(), Source::Manual, &js).is_none());
        assert_eq!(
            menu("#snippets/", Source::InlineSnippet).unwrap(),
            &["#snippets/python", "#snippets/yara"]
        );
        assert!(menu("#snippets/yara\n// #ра", Source::InlineSnippet).is_none());
    }

    #[test]
    fn completing_another_snippet_tag_switches_the_manual_language() {
        let ctx = Context::default();
        let tags = vec![("snippets/yara".into(), 0)];
        let mut text = "работа, snippets/python #snippets/y".to_owned();
        let choice = Menu::new(
            &ctx,
            Id::new("tags"),
            &text,
            text.chars().count(),
            Source::Manual,
            &tags,
        )
        .unwrap();
        choice.apply(&ctx, &mut text);
        assert_eq!(text, "работа snippets/yara");
        let mut body = "snippets/python #snippets/y".to_owned();
        let choice = Menu::new(
            &ctx,
            Id::new("body"),
            &body,
            body.chars().count(),
            Source::InlineSnippet,
            &tags,
        )
        .unwrap();
        choice.apply(&ctx, &mut body);
        assert_eq!(body, "snippets/python #snippets/yara");
    }

    #[test]
    fn keyboard_completion_restores_cursor_without_newline() {
        let mut text = String::new();
        let ctx = type_prefix(&mut text, "📎 да #ра", true);
        frame(&ctx, &mut text, true, vec![press(Key::ArrowDown)]);
        frame(&ctx, &mut text, true, vec![press(Key::Enter)]);
        frame(&ctx, &mut text, true, vec![Event::Text("!".into())]);
        assert_eq!(text, "📎 да #Радар!");
    }

    #[test]
    fn completion_after_scrolling_a_long_note_to_the_caret() {
        let mut text = String::new();
        let prefix = "строка\n".repeat(100);
        let ctx = type_prefix(&mut text, &format!("{prefix}#ра"), true);
        frame(&ctx, &mut text, true, vec![]);
        frame(&ctx, &mut text, true, vec![press(Key::Tab)]);
        assert_eq!(text, format!("{prefix}#Работа"));
    }

    #[test]
    fn tab_completes_manual_tag_and_escape_closes_only_menu() {
        let mut text = String::new();
        let ctx = type_prefix(&mut text, "раз, ра", false);
        frame(&ctx, &mut text, false, vec![press(Key::Tab)]);
        assert_eq!(text, "раз, Работа");
        frame(&ctx, &mut text, false, vec![Event::Text(" #ра".into())]);
        frame(&ctx, &mut text, false, vec![press(Key::Escape)]);
        assert!(current(&ctx).is_none());
        frame(&ctx, &mut text, false, vec![Event::Text("з".into())]);
        assert_eq!(text, "раз, Работа #раз");
    }

    #[test]
    fn tab_descends_through_nested_tags_in_body_and_manual_field() {
        for (body, before) in [(true, "Текст #"), (false, "первый, "), (false, "первый #")]
        {
            let mut text = String::new();
            let ctx = type_prefix(&mut text, &format!("{before}ПУТЬ/"), body);
            assert_eq!(current(&ctx).unwrap().choices.len(), 2);
            frame(&ctx, &mut text, body, vec![press(Key::Tab)]);
            assert_eq!(text, format!("{before}путь/подтег"));
            frame(&ctx, &mut text, body, vec![Event::Text("/".into())]);
            frame(&ctx, &mut text, body, vec![press(Key::Tab)]);
            assert_eq!(text, format!("{before}путь/подтег/ещё"));
        }
    }

    #[test]
    fn arrows_reach_every_matching_tag_without_rebuilding_the_menu() {
        let choices: Vec<_> = (0..64).map(|n| (format!("путь/тег-{n:02}"), 1)).collect();
        let ctx = Context::default();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        let mut text = String::new();
        let mut send = |events| frame_with_tags(&ctx, &mut text, true, events, &choices);
        send(vec![]);
        send(vec![Event::Text("#путь/".into())]);
        let initial = current(&ctx).unwrap();
        send(vec![press(Key::ArrowUp)]);
        let last = current(&ctx).unwrap();
        assert_eq!(last.selected, 63);
        assert!(last.first > 0);
        assert!(Arc::ptr_eq(&initial.choices, &last.choices));
        send(vec![press(Key::ArrowDown)]);
        assert_eq!(current(&ctx).unwrap().selected, 0);
        send((0..47).map(|_| press(Key::ArrowDown)).collect());
        send(vec![press(Key::Tab)]);
        assert_eq!(text, "#путь/тег-47");
    }

    #[test]
    fn completing_in_the_middle_preserves_surrounding_text() {
        let ctx = Context::default();
        let mut text = "📂 «#рАзное» потом".to_string();
        let menu = Menu::new(&ctx, Id::new("edit"), &text, 6, Source::Body, &catalog()).unwrap();
        menu.apply(&ctx, &mut text);
        assert_eq!(text, "📂 «#Работа» потом");
        for source in ["обычный текст", "`#ра`", "~~~\n#ра\n~~~"] {
            let cursor = source.trim_end_matches(['`', '~', '\n']).chars().count();
            assert!(Menu::new(
                &ctx,
                Id::new("edit"),
                source,
                cursor,
                Source::Body,
                &catalog()
            )
            .is_none());
        }
    }

    #[test]
    fn enter_in_detail_first_completes_then_applies_manual_tags() {
        use crate::store::{Draft, Store};
        use eframe::App as _;
        use stash::location::Location;

        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut store = Store::open(dir.path()).unwrap();
        let id = store
            .insert(&Draft {
                body: "#Работа #дом".into(),
                ..Default::default()
            })
            .unwrap();
        let mut app = App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            store,
            Location::new(dir.path()).unwrap(),
        );
        app.navigate(Page::Detail);
        app.edit_tags = true;
        let field = Id::new(("entry_tags", id));
        ctx.memory_mut(|m| m.request_focus(field));
        let update = |app: &mut App, events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    app.update(ctx, &mut eframe::Frame::_new_kittest());
                },
            );
        };
        update(&mut app, vec![]);
        update(&mut app, vec![Event::Text("ра".into())]);
        update(&mut app, vec![press(Key::Enter)]);
        assert!(app.edit_tags);
        assert_eq!(app.detail_tags, "Работа");
        assert!(ctx.memory(|m| m.has_focus(field)));
        assert!(app.rows[0].manual_tags().is_empty());
        update(&mut app, vec![press(Key::Enter)]);
        assert!(!app.edit_tags);
        assert_eq!(app.rows[0].manual_tags(), ["Работа"]);
        assert_eq!(app.rows[0].tags, ["Работа", "дом"]);
    }

    #[test]
    fn popup_above_field_keeps_pointer_selection_focused() {
        let mut text = String::new();
        let ctx = type_prefix(&mut text, "тег #ра", false);
        frame(&ctx, &mut text, false, vec![]);
        let menu = current(&ctx).unwrap();
        assert!(menu.rect.top() > 0. && menu.rect.bottom() < 160.);
        let pos = menu.rect.left_top() + vec2(24., PAD + 1.5 * ROW);
        let click = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut text,
            false,
            vec![Event::PointerMoved(pos), click(true)],
        );
        frame(&ctx, &mut text, false, vec![click(false)]);
        frame(&ctx, &mut text, false, vec![Event::Text("!".into())]);
        assert_eq!(text, "тег #Радар!");
    }
}
