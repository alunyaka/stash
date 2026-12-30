//! Markdown preview. Only task checkboxes can request a change to the source.
mod article;
mod fold;
mod live;
pub(super) use live::style_source;
mod mark;
mod parsed;
pub(super) mod syntax;
mod table;
use super::{fonts, palette, Palette};
use eframe::egui::{text::LayoutJob, *};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Tag, TagEnd};
use stash::store::tasks::Task;
use std::{borrow::Cow, ops::Range, sync::Arc};

use stash::markup::parse;

// Keep the preview bounded. Omit only metadata attached to real list
// markers, never similar text in a code sample or an ordinary paragraph.
fn preview_source(text: &str) -> Cow<'_, str> {
    if !text.contains('[') || !(text.contains("@due(") || text.contains("@p")) {
        return Cow::Borrowed(text);
    }
    let mut output = String::new();
    let mut copied = 0;
    for (line, _) in stash::store::tasks::lines(text) {
        let marker = line.start;
        if let Some(hidden) = stash::store::tasks::metadata_range(&text[line]) {
            output.push_str(&text[copied..marker + hidden.start]);
            copied = marker + hidden.end;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    output.push_str(&text[copied..]);
    Cow::Owned(output)
}

#[derive(Clone, Copy, Hash)]
struct SummaryInput<'a> {
    prefix: &'a str,
    snippet_title: Option<&'a str>,
    tags: &'a [String],
}

impl<'a> From<&'a crate::store::Entry> for SummaryInput<'a> {
    fn from(entry: &'a crate::store::Entry) -> Self {
        let body = entry.body.trim_end();
        Self {
            prefix: &body[..body.floor_char_boundary(4096)],
            snippet_title: entry.syntax.as_ref().map(|_| entry.snippet_title.as_str()),
            // Hide trailing tags only if the preview covers the entire note.
            tags: if entry.syntax.is_none() && body.len() <= 4096 {
                &entry.tags
            } else {
                &[]
            },
        }
    }
}

#[derive(Default)]
struct Summaries;

impl cache::ComputerMut<SummaryInput<'_>, (String, String)> for Summaries {
    fn compute(&mut self, input: SummaryInput<'_>) -> (String, String) {
        summarize(input)
    }
}

/// Keep only the visible rows across frames. The title, tags and content can
/// all change without the entry ID changing.
pub(super) fn cached_summary(ctx: &Context, entry: &crate::store::Entry) -> (String, String) {
    type Cache = cache::FrameCache<(String, String), Summaries>;
    let input = SummaryInput::from(entry);
    ctx.memory_mut(|m| m.caches.cache::<Cache>().get(input))
}

pub(super) fn entry_summary(entry: &crate::store::Entry) -> (String, String) {
    summarize(entry.into())
}

/// The list and the finder already show tags on their own line. Suppress a
/// trailing group of hashtags there without touching the editor or raw text.
fn summarize(input: SummaryInput<'_>) -> (String, String) {
    if input.snippet_title.is_some() {
        return summary_lines(input.prefix, input.snippet_title);
    }
    let preview = preview_source(input.prefix);
    let text = preview.as_ref();
    if input.tags.is_empty() {
        return summary(text);
    }
    let mut body = text;
    for token in text.split_whitespace().rev() {
        let Some(tag) = token.strip_prefix('#') else {
            break;
        };
        if !input.tags.iter().any(|name| name == tag) {
            break;
        }
        body = body[..body.len() - token.len()].trim_end();
    }
    summary(if body.is_empty() { text } else { body })
}

/// Bound the work per visible list item, even for a pasted log.
fn summary(body: &str) -> (String, String) {
    let body = body.trim_start();
    let mut plain = String::new();
    let mut literal = false;
    let mut events = parse(&body[..body.floor_char_boundary(4096)]).into_offset_iter();
    let mut first_image = None;
    while let Some((event, span)) = events.next() {
        // A pasted picture already has a thumbnail. Keep its generated
        // filename out of the surrounding prose, but retain article captions.
        if matches!(&event, Event::Start(Tag::Image { dest_url, .. }) if dest_url.starts_with("stash-file:"))
            && article::token(body, &event, &span).is_some()
        {
            let caption = article::caption(&mut events);
            first_image.get_or_insert(caption);
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::Link { .. }) => literal = true,
            Event::End(TagEnd::Link) => literal = false,
            Event::End(TagEnd::TableCell) if !plain.ends_with(char::is_whitespace) => {
                plain.push(' ')
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => plain.push('\n'),
            Event::End(TagEnd::CodeBlock) => {
                literal = false;
                plain.push('\n');
            }
            Event::Text(s) if !literal && s.contains("==") && body[span.clone()] == *s => {
                mark::split(body, span, |range, _| plain.push_str(&body[range]));
            }
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                plain.push_str(&s)
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::Start(Tag::Item)
            | Event::End(TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item) => plain.push('\n'),
            _ => {}
        }
    }
    if plain.trim().is_empty() {
        if let Some(name) = first_image {
            return summary_lines(&name, None);
        }
    }
    summary_lines(&plain, None)
}

fn summary_lines(plain: &str, name: Option<&str>) -> (String, String) {
    let mut lines = plain.lines().map(str::trim).filter(|s| !s.is_empty());
    // With an explicit name the first line of code belongs in the preview.
    let title = name
        .filter(|s| !s.is_empty())
        .or_else(|| lines.next())
        .unwrap_or_default()
        .chars()
        .take(128)
        .collect();
    let preview = lines
        .flat_map(|s| s.chars().chain([' ']))
        .take(180)
        .collect::<String>();
    (title, preview.trim_end().to_owned())
}

fn web_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !rest.is_empty()
        && !rest.starts_with(['/', '?', '#'])
        && !rest
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

enum Marker<'a> {
    Bullet,
    Number(u64),
    Task(bool, Option<&'a Task>),
}

#[derive(Clone, Copy, PartialEq)]
enum Inline {
    Text,
    Code,
    Tag,
    Highlight,
}

impl Inline {
    fn padding(self) -> f32 {
        match self {
            Self::Text => 0.,
            Self::Highlight => 1.5,
            Self::Code => 4.,
            Self::Tag => 6.,
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Heading,
    List,
    Quote,
    Code,
    Paragraph,
}

impl Kind {
    fn gap(self, previous: Option<Self>) -> f32 {
        match (previous, self) {
            (None, _) => 0.,
            (_, Self::Heading) => 28.,
            (Some(Self::Heading), _) => 16.,
            (Some(Self::List), Self::List) => 12.,
            (Some(Self::Quote), Self::Quote) => 4.,
            (_, Self::Quote | Self::Code) | (Some(Self::Quote | Self::Code), _) => 12.,
            _ => 18.,
        }
    }
}

enum Destination {
    Web(String),
    Tag(String),
    Local(String),
}

#[derive(Default)]
struct Block<'a> {
    text: LayoutJob,
    previous: Option<Kind>,
    inline: Vec<Inline>,
    marker: Option<Marker<'a>>,
    clicked: Option<usize>,
    heading: Option<HeadingLevel>,
    progress: Option<(usize, usize)>,
    section: Option<fold::Heading>,
    language: Option<String>,
    cache_code: bool,
    raw_indented_code: bool,
    read_only: bool,
    strong: usize,
    italic: usize,
    strike: usize,
    link: Option<(usize, Destination)>,
    links: Vec<(Range<usize>, Destination)>,
}

impl Block<'_> {
    // Flushing the middle of multiline emphasis would also discard its
    // nesting state. Only a plain paragraph can contain a block illustration.
    fn plain(&self) -> bool {
        self.strong == 0
            && self.italic == 0
            && self.strike == 0
            && self.link.is_none()
            && self.heading.is_none()
            && self.language.is_none()
    }

    fn append(&mut self, ui: &Ui, text: &str, kind: Inline, quote: bool, colors: &Palette) {
        if text.is_empty() {
            return;
        }
        if self.language.is_some() {
            if !self.raw_indented_code {
                self.text.text.push_str(text);
            }
            return;
        }
        let (size, line) = match self.heading {
            Some(HeadingLevel::H1) => (33., 42.),
            Some(HeadingLevel::H2) => (22., 29.),
            Some(HeadingLevel::H3) => (19., 26.),
            Some(_) => (17., 24.),
            None if self.marker.is_some() => (16., 26.),
            None => (16., 28.),
        };
        let link = self.link.is_some();
        let done = matches!(self.marker, Some(Marker::Task(true, _)));
        let emphasized = self.heading.is_some() || self.strong > 0;
        let (base, font_id) = if kind == Inline::Code {
            (size - 2., fonts::code(ui.ctx(), size - 2.))
        } else {
            let base = if !emphasized && kind == Inline::Tag {
                size - 1.
            } else {
                size
            };
            (base, fonts::note(ui.ctx(), base, emphasized))
        };
        // Inline code may be larger than the surrounding text. Keep each run's
        // own leading and let egui use the tallest run when it wraps a line.
        let line = (line * font_id.size / base).max(ui.fonts(|f| f.row_height(&font_id)));
        let color = if link {
            colors.accent
        } else if done {
            colors.muted
        } else if (quote || kind == Inline::Tag) && !emphasized {
            colors.ink.gamma_multiply(0.85)
        } else {
            colors.ink
        };
        // Layout-only padding keeps copied text intact.
        let leading = self.inline.last().copied().map_or(0., Inline::padding) + kind.padding();
        self.inline.push(kind);
        self.text.append(
            text,
            leading,
            TextFormat {
                font_id,
                line_height: Some(line),
                color,
                italics: self.italic > 0,
                strikethrough: if done || self.strike > 0 {
                    Stroke::new(1_f32, colors.muted)
                } else {
                    Stroke::NONE
                },
                underline: if link {
                    Stroke::new(1_f32, colors.accent)
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
    }

    fn flush(&mut self, ui: &mut Ui, depth: usize, quotes: usize, colors: &Palette) {
        let block = std::mem::take(self);
        self.clicked = block.clicked;
        self.read_only = block.read_only;
        if block.text.text.is_empty() && block.marker.is_none() && block.language.is_none() {
            self.previous = block.previous;
            return;
        }
        let kind = if quotes > 0 {
            Kind::Quote
        } else if block.heading.is_some() {
            Kind::Heading
        } else if block.language.is_some() {
            Kind::Code
        } else if depth > 0 {
            Kind::List
        } else {
            Kind::Paragraph
        };
        ui.add_space(kind.gap(block.previous));
        self.previous = Some(kind);
        let indent = (depth * 29 + quotes * 17).min(118) as i8;
        let mut margin = Margin {
            left: indent,
            ..Default::default()
        };
        let gutter = (ui.available_rect_before_wrap().left() - ui.clip_rect().left()) >= 24.;
        if !gutter && block.section.as_ref().is_some_and(|s| s.foldable) {
            margin.left += 24;
        }
        let mut frame = Frame::new();
        if quotes > 0 {
            margin.top = 10;
            margin.right = 13;
            margin.bottom = 7;
            frame = frame
                .fill(colors.tint.gamma_multiply(0.55))
                .stroke(Stroke::new(1_f32, colors.accent.gamma_multiply(0.14)))
                .corner_radius(6);
        }
        let mut first_line = 22.;
        let rect = frame
            .inner_margin(margin)
            .show(ui, |ui| {
                if quotes > 0 {
                    ui.set_min_width(ui.available_width());
                }
                if let Some(lang) = block.language {
                    code_block(ui, &lang, &block.text.text, colors, block.cache_code);
                } else if !block.text.text.is_empty() {
                    first_line = paragraph(
                        ui,
                        block.text,
                        &block.links,
                        &block.inline,
                        colors,
                        block.section.as_ref(),
                    );
                } else {
                    ui.add_space(22.);
                }
                if let Some(Marker::Task(_, Some(task))) = block.marker {
                    deadline(ui, task, colors);
                }
            })
            .response
            .rect;
        if let Some(section) = block.section {
            let mut area = rect;
            if gutter {
                area.min.x -= 24.;
            }
            section.control(ui, area, first_line, colors);
        }
        let p = ui.painter();
        if let Some((done, count)) = block.progress {
            let origin = rect.right_top() + vec2(14., first_line / 2. + 1.);
            let status = p.layout_no_wrap(
                format!("{done} из {count}"),
                FontId::proportional(14.),
                colors.muted,
            );
            if origin.x + status.size().x < ui.max_rect().right() {
                p.galley(
                    origin - vec2(0., status.size().y / 2.),
                    status,
                    colors.muted,
                );
            }
        }
        if quotes > 0 {
            p.rect_filled(
                Rect::from_min_size(rect.min, vec2(3., rect.height())),
                2.,
                colors.accent,
            );
        }
        let center = rect.left_top()
            + vec2(
                indent as f32 - 19.,
                margin.top as f32 + first_line * 0.5 - 0.5,
            );
        match block.marker {
            Some(Marker::Bullet) => {
                p.circle_filled(center, if depth > 1 { 2. } else { 2.5 }, colors.muted);
            }
            Some(Marker::Number(n)) => {
                p.text(
                    center + vec2(7., 0.),
                    Align2::RIGHT_CENTER,
                    format!("{n}."),
                    fonts::note(ui.ctx(), 15., false),
                    colors.muted,
                );
            }
            Some(Marker::Task(done, task)) => {
                if let Some(task) = task.filter(|_| !block.read_only) {
                    if checkbox(ui, center, task, colors) {
                        self.clicked = Some(task.marker);
                    }
                } else {
                    draw_check(p, center, done, colors.muted, colors.panel);
                }
            }
            None => {}
        }
    }
}

fn deadline(ui: &mut Ui, task: &Task, colors: &Palette) {
    let now = chrono::Local::now();
    let today = now.date_naive();
    let Some(due) = super::tasks::visible_due(task, today) else {
        return;
    };
    let color = if task.done {
        colors.muted
    } else if due < today || (due == today && task.time.is_some_and(|time| time < now.time())) {
        colors.red
    } else if due == today {
        colors.accent
    } else {
        colors.muted
    };
    let calendar = egui_phosphor::regular::CALENDAR_BLANK;
    let date = super::task_date::label(Some(due), today);
    let mut label = format!("{calendar}  {date}");
    if let Some(time) = task.time {
        label.push_str(&format!(", {}", time.format("%H:%M")));
    }
    if let Some(rule) = task.repeat {
        label.push_str(&format!(
            "    {}  {}",
            egui_phosphor::regular::REPEAT,
            rule.label()
        ));
    }
    ui.label(RichText::new(label).size(12.5).color(color));
}

fn checkbox(ui: &Ui, center: Pos2, task: &Task, colors: &Palette) -> bool {
    let area = Rect::from_center_size(center, Vec2::splat(22.));
    let id = ui.make_persistent_id(("markdown-task", task.entry_id, task.marker));
    let response = ui.interact(area, id, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            ui.is_enabled(),
            task.done,
            &task.title,
        )
    });
    let hot = response.hovered() || response.has_focus();
    let color = if task.done || (hot && task.priority == 4) {
        colors.accent
    } else {
        super::tasks::priority_color(task.priority, colors)
    };
    if hot {
        let amount = if response.is_pointer_button_down_on() {
            30
        } else {
            16
        };
        ui.painter()
            .rect_filled(area, 7, super::theme::mix(colors.panel, color, amount));
    }
    draw_check(ui.painter(), center, task.done, color, colors.panel);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if task.done {
            "Вернуть в работу"
        } else if task.repeat.is_some() {
            "Выполнить и перенести на следующую дату"
        } else {
            "Выполнить задачу"
        })
        .clicked()
}

fn draw_check(p: &Painter, center: Pos2, done: bool, color: Color32, panel: Color32) {
    let rect = Rect::from_center_size(center, Vec2::splat(16.));
    if done {
        p.rect_filled(rect, 5, color);
        p.add(Shape::line(
            vec![
                center + vec2(-4., 0.),
                center + vec2(-1., 3.),
                center + vec2(4., -3.),
            ],
            Stroke::new(1.8_f32, panel),
        ));
    } else {
        p.rect_stroke(rect, 5, Stroke::new(1.5_f32, color), StrokeKind::Inside);
    }
}

fn code_block(ui: &mut Ui, lang: &str, code: &str, colors: &Palette, cache_code: bool) {
    let text = code.strip_suffix('\n').unwrap_or(code);
    let language = syntax::label(lang, text);
    Frame::new()
        .fill(colors.pale)
        .stroke(Stroke::new(1_f32, colors.line))
        .inner_margin(Margin::symmetric(14, 10))
        .corner_radius(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), ui.spacing().interact_size.y),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if super::compact_button(ui, "Копировать код").clicked() {
                        ui.ctx().copy_text(code.to_owned());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(super::bold(language, 13.).color(colors.muted)).truncate(),
                        );
                    });
                },
            );
            ui.add_space(6.);
            ScrollArea::horizontal()
                .id_salt(ui.next_auto_id())
                .show(ui, |ui| {
                    let job = syntax::highlight(
                        cache_code.then_some(ui.ctx()),
                        language,
                        text,
                        colors,
                        fonts::code(ui.ctx(), 14.),
                    );
                    super::fragments::label(ui, Label::new(job).extend(), None);
                });
        });
}

// Use a single selectable galley so mixed styles wrap like one paragraph. A link
// is active only over its own glyphs, even when its label wraps onto another row.
fn paragraph(
    ui: &mut Ui,
    mut text: LayoutJob,
    links: &[(Range<usize>, Destination)],
    inline: &[Inline],
    colors: &Palette,
    section: Option<&fold::Heading>,
) -> f32 {
    let tail = inline.last().copied().map_or(0., Inline::padding);
    text.wrap.max_width = (ui.available_width() - tail).max(1.);
    let galley = ui.fonts(|f| f.layout_job(text));
    let first_line = galley.rows.first().map_or(22., |row| row.rect.height());
    let background = inline
        .iter()
        .any(|kind| *kind != Inline::Text)
        .then(|| ui.painter().add(Shape::Noop));
    let response = super::fragments::label(ui, Label::new(galley.clone()), None);
    if let Some(section) = section.filter(|_| !super::fragments::has_selection(ui.ctx())) {
        section.menu(&response, &galley.job.text);
    }
    if let Some(layer) = background {
        let mut shapes = Vec::new();
        let origin = response.rect.min.to_vec2();
        for row in &galley.rows {
            if !ui.is_rect_visible(row.rect.translate(origin)) {
                continue;
            }
            // A long tag or code fragment can wrap across several rows.
            for run in row
                .glyphs
                .chunk_by(|a, b| a.section_index == b.section_index)
            {
                let first = &run[0];
                let kind = inline[first.section_index as usize];
                let (fill, radius) = match kind {
                    Inline::Text => continue,
                    Inline::Tag => (colors.pale, 12),
                    Inline::Code => (colors.tint, 4),
                    Inline::Highlight => (mark::fill(colors), 3),
                };
                let mut rect = first.logical_rect();
                rect.max.x = run[run.len() - 1].max_x();
                rect.max.y = rect.top() + first.font_height;
                shapes.push(Shape::rect_filled(
                    rect.translate(origin).expand2(vec2(kind.padding(), 1.)),
                    radius,
                    fill,
                ));
            }
        }
        ui.painter().set(layer, Shape::Vec(shapes));
    }
    if links.is_empty() {
        return first_line;
    }
    let Some(pos) = response.hover_pos() else {
        return first_line;
    };
    let offset = pos - response.rect.min;
    let section = galley
        .rows
        .iter()
        .find(|row| row.rect.y_range().contains(offset.y))
        .and_then(|row| {
            row.glyphs
                .iter()
                .find(|g| g.pos.x <= offset.x && offset.x < g.max_x())
        })
        .map(|glyph| glyph.section_index as usize);
    if let Some((_, url)) = links
        .iter()
        .find(|(range, _)| section.is_some_and(|i| range.contains(&i)))
    {
        match url {
            Destination::Web(url) => {
                if response.clicked() {
                    ui.ctx().open_url(OpenUrl::new_tab(url));
                }
                response
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(url);
            }
            Destination::Tag(label) => super::links::tag(response, label),
            Destination::Local(label) => super::links::inline(response, label),
        }
    }
    first_line
}

pub(super) fn render_entry(
    ui: &mut Ui,
    entry: &crate::store::Entry,
    start: usize,
    tasks: &[&Task],
    read_only: bool,
    bindings: &[(usize, String)],
    mut draw: impl FnMut(&mut Ui, usize),
) -> (Option<usize>, std::collections::HashSet<usize>) {
    let mut images = article::Images::new(&entry.files, bindings, &mut draw);
    let marker = render_document(
        ui,
        (!read_only).then_some(entry.id),
        &entry.body[start..],
        start,
        tasks,
        Some(&mut images),
    );
    (marker, images.used)
}

#[cfg(test)]
fn render(ui: &mut Ui, note: i64, body: &str, tasks: &[&Task]) -> Option<usize> {
    render_document(ui, Some(note), body, 0, tasks, None)
}

fn render_document(
    ui: &mut Ui,
    note: Option<i64>,
    body: &str,
    start: usize,
    tasks: &[&Task],
    images: Option<&mut article::Images<'_>>,
) -> Option<usize> {
    ui.push_id(("note-reader", note), |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let mut sections = note.map(|id| fold::Sections::new(ui.ctx(), body, id));
        let marker = render_blocks(ui, body, start, tasks, sections.as_mut(), images);
        if note.is_some() {
            ui.ctx()
                .data_mut(|d| d.remove::<String>(Id::new("jump-heading")));
        }
        marker
    })
    .inner
}

pub(super) fn read_only(ui: &mut Ui, body: &str, tasks: &[&Task]) {
    let _ = render_document(ui, None, body, 0, tasks, None);
}

fn render_blocks(
    ui: &mut Ui,
    body: &str,
    start: usize,
    tasks: &[&Task],
    mut sections: Option<&mut fold::Sections>,
    mut images: Option<&mut article::Images<'_>>,
) -> Option<usize> {
    let read_only = sections.is_none();
    let colors = palette(ui.ctx());
    let doc = parsed::Document::new(ui.ctx(), body);
    let mut tags = doc.tags().peekable();
    let mut lists = Vec::new();
    let mut quotes = 0;
    let mut block = Block {
        read_only,
        ..Block::default()
    };
    let mut hidden = 0..0;
    let mut table = table::Table::default();
    let mut events = doc.events().peekable();
    while let Some((mut event, mut span)) = events.next() {
        let folded = sections
            .as_ref()
            .is_some_and(|s| s.hidden.contains(&span.start));
        if let Event::Start(Tag::Link { dest_url, .. }) = &event {
            if let Some(task_id) = crate::store::embedded::id_at(body, span.clone(), dest_url) {
                let _ = article::caption(&mut events);
                events.next_if(|(e, _)| matches!(e, Event::SoftBreak | Event::HardBreak));
                if !folded {
                    block.flush(ui, lists.len(), quotes, &colors);
                    ui.add_space(Kind::Paragraph.gap(block.previous));
                    ui.push_id(("task-block", span.start), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
                        super::embedded::paint(ui, rect, task_id, ui.id(), read_only);
                    });
                    block.previous = Some(Kind::Paragraph);
                }
                continue;
            }
        }
        if let Some((images, token)) = images
            .as_deref_mut()
            .zip(article::token(body, &event, &span))
            .filter(|_| lists.is_empty() && quotes == 0 && block.plain())
        {
            let index = images.resolve(token);
            let caption = article::caption(&mut events);
            events.next_if(|(e, _)| matches!(e, Event::SoftBreak | Event::HardBreak));
            if !folded {
                block.flush(ui, lists.len(), quotes, &colors);
                ui.add_space(Kind::Paragraph.gap(block.previous));
                ui.push_id(("article-image", span.start), |ui| {
                    // Local file cards show the current filename. Keep imported
                    // article captions, including after a file is renamed.
                    let local = matches!(&event,
                        Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. })
                        if dest_url.starts_with("stash-file:")
                    );
                    let caption = if index.is_some() && local {
                        ""
                    } else {
                        &caption
                    };
                    images.show(ui, index, caption, &colors);
                });
                block.previous = Some(Kind::Paragraph);
            }
            continue;
        }
        if folded {
            continue;
        }
        // Clip the task suffix in the event stream. Parsing the original
        // source keeps byte offsets valid for nested tasks, tags and links.
        if let Event::Text(text) = &mut event {
            if span.start < hidden.end && span.end > hidden.start && span.end <= hidden.end {
                if span.start >= hidden.start {
                    continue;
                }
                span.end = hidden.start;
                *text = body[span.clone()].into();
            }
        }
        let depth = lists.len();
        let quote = quotes > 0;
        match event {
            Event::Start(Tag::Table(columns)) => {
                block.flush(ui, depth, quotes, &colors);
                ui.add_space(Kind::Paragraph.gap(block.previous));
                table = table::Table::new(columns);
            }
            Event::Start(Tag::TableHead) => {
                block.strong += 1;
                table.row();
            }
            Event::End(TagEnd::TableHead) => block.strong -= 1,
            Event::Start(Tag::TableRow) => table.row(),
            Event::End(TagEnd::TableCell) => table.cell(&mut block),
            Event::End(TagEnd::Table) => {
                std::mem::take(&mut table).show(ui, &colors);
                block.previous = Some(Kind::Paragraph);
            }
            Event::Start(Tag::List(start)) => {
                block.flush(ui, depth, quotes, &colors);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                block.marker = Some(match lists.last_mut() {
                    Some(Some(n)) => {
                        let label = Marker::Number(*n);
                        *n += 1;
                        label
                    }
                    _ => Marker::Bullet,
                });
            }
            Event::TaskListMarker(done) => {
                // Pulldown may include list indentation before the three-byte marker.
                let marker = span.end - 3;
                let task = tasks
                    .binary_search_by_key(&(start + marker), |task| task.marker)
                    .ok()
                    .map(|index| tasks[index])
                    .filter(|task| {
                        body[marker..].split(['\r', '\n']).next() == Some(task.source.as_str())
                    });
                hidden = task
                    .and_then(Task::metadata_range)
                    .map(|range| range.start - start..range.end - start)
                    .unwrap_or_default();
                block.marker = Some(Marker::Task(done, task));
            }
            Event::Start(Tag::BlockQuote(_)) => {
                if !block.text.text.is_empty() {
                    block.flush(ui, depth, quotes, &colors);
                }
                quotes += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                block.flush(ui, depth, quotes, &colors);
                quotes -= 1;
            }
            Event::Start(Tag::Heading { level, .. }) => {
                block.heading = Some(level);
                block.section = sections
                    .as_mut()
                    .and_then(|s| s.heading(ui.ctx(), body, span.start));
            }
            Event::Start(Tag::Paragraph) if depth == 0 && !quote => {
                let prefix = body[..span.start].rsplit('\n').next().unwrap_or_default();
                if !prefix.is_empty() && prefix.trim().is_empty() {
                    block.append(ui, prefix, Inline::Text, quote, &colors);
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(ref info) => {
                        info.split_whitespace().next().unwrap_or_default()
                    }
                    CodeBlockKind::Indented => {
                        // CommonMark drops four spaces from every indented line.
                        // Top-level pasted snippets must round-trip with those spaces.
                        if depth == 0 && !quote {
                            block.raw_indented_code = true;
                            let start = body[..span.start].rfind('\n').map_or(0, |i| i + 1);
                            block.text.text.push_str(&body[start..span.end]);
                        }
                        ""
                    }
                };
                // Keep the aggregate syntax cache bounded even for a long
                // document containing many individually small code blocks.
                block.cache_code = doc.is_cached();
                block.language = Some(lang.chars().take(32).collect());
            }
            Event::Start(Tag::Strong) => block.strong += 1,
            Event::End(TagEnd::Strong) => block.strong -= 1,
            Event::Start(Tag::Emphasis) => block.italic += 1,
            Event::End(TagEnd::Emphasis) => block.italic -= 1,
            Event::Start(Tag::Strikethrough) => block.strike += 1,
            Event::End(TagEnd::Strikethrough) => block.strike -= 1,
            Event::Start(Tag::Link {
                link_type: pulldown_cmark::LinkType::WikiLink { .. },
                ..
            }) => {
                let label = body[span]
                    .trim_start_matches("[[")
                    .trim_end_matches("]]")
                    .split('|')
                    .next()
                    .unwrap_or_default()
                    .trim();
                block.link = Some((
                    block.text.sections.len(),
                    Destination::Local(label.to_owned()),
                ));
            }
            Event::Start(Tag::Link { dest_url, .. }) if web_link(&dest_url) => {
                block.link = Some((
                    block.text.sections.len(),
                    Destination::Web(dest_url.into_string()),
                ));
            }
            Event::End(TagEnd::Link) => {
                if let Some((start, url)) = block.link.take() {
                    block.links.push((start..block.text.sections.len(), url));
                }
            }
            // Only decorate source-aligned text. Markdown escapes and entities
            // may have a different length in the original note.
            Event::Text(s)
                if block.language.is_none()
                    && block.link.is_none()
                    && (s.contains('#') || s.contains("=="))
                    && body[span.clone()] == *s =>
            {
                mark::split(body, span, |run, highlighted| {
                    let kind = if highlighted {
                        Inline::Highlight
                    } else {
                        Inline::Text
                    };
                    if !body[run.clone()].contains('#') {
                        block.append(ui, &body[run], kind, quote, &colors);
                        return;
                    }
                    let mut start = run.start;
                    while let Some(tag) = tags.next_if(|t| t.end <= run.end) {
                        if tag.start <= start {
                            continue;
                        }
                        block.append(ui, &body[start..tag.start - 1], kind, quote, &colors);
                        if !read_only {
                            let section = block.text.sections.len();
                            block.links.push((
                                section..section + 1,
                                Destination::Tag(body[tag.start - 1..tag.end].to_owned()),
                            ));
                        }
                        block.append(
                            ui,
                            &body[tag.start - 1..tag.end],
                            Inline::Tag,
                            quote,
                            &colors,
                        );
                        start = tag.end;
                    }
                    block.append(ui, &body[start..run.end], kind, quote, &colors);
                });
            }
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => {
                block.append(ui, &s, Inline::Text, quote, &colors)
            }
            Event::Code(s) => block.append(ui, &s, Inline::Code, quote, &colors),
            Event::SoftBreak | Event::HardBreak => {
                if images.is_some()
                    && depth == 0
                    && !quote
                    && block.plain()
                    && events
                        .peek()
                        .is_some_and(|(e, s)| article::token(body, e, s).is_some())
                {
                    continue;
                }
                block.append(ui, "\n", Inline::Text, quote, &colors);
                // Keep indentation in pasted snippets outside Markdown fences.
                if depth == 0 && !quote {
                    let rest = &body[span.end..];
                    let indent = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                    if indent > 0 {
                        block.append(ui, &rest[..indent], Inline::Text, quote, &colors);
                    }
                }
            }
            Event::Rule => {
                block.flush(ui, depth, quotes, &colors);
                ui.add(Separator::default().spacing(24.));
                block.previous = None;
            }
            Event::End(TagEnd::Heading(_)) if start > 0 => {
                // Progress belongs only to the checklist immediately following
                // this heading. It is painted separately, never copied as text.
                if let Some((Event::Start(Tag::List(_)), range)) = events.peek() {
                    let first = tasks.partition_point(|t| t.marker < start + range.start);
                    let end = tasks.partition_point(|t| t.marker < start + range.end);
                    if end > first {
                        let done = tasks[first..end].iter().filter(|t| t.done).count();
                        block.progress = Some((done, end - first));
                    }
                }
                block.flush(ui, depth, quotes, &colors);
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock,
            ) => block.flush(ui, depth, quotes, &colors),
            _ => {}
        }
    }
    block.clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(body: &str, theme: &str) -> FullOutput {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        crate::ui::by_id(theme).apply(&ctx);
        ctx.run(Default::default(), |ctx| {
            let tasks = stash::store::tasks::parse(1, body, &[]);
            let refs = tasks.iter().collect::<Vec<_>>();
            CentralPanel::default().show(ctx, |ui| render(ui, 1, body, &refs));
        })
    }

    fn galley<'a>(output: &'a FullOutput, text: &str) -> &'a Galley {
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(label) if label.galley.text() == text => Some(&*label.galley),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing text {text:?}"))
    }

    #[test]
    fn highlights_hide_delimiters_but_preserve_code_links_and_tags() {
        let body = "==Заметка== #дом и ==ещё раз==, `==код==` [==сайт==](https://example.org)\n\n~~~\n==пример==\n~~~";
        let expected = "Заметка #дом и ещё раз, ==код== ==сайт==";
        assert_eq!(summary(body), (expected.into(), "==пример==".into()));
        for theme in ["paper", "dark"] {
            let output = paint(body, theme);
            let text = galley(&output, expected);
            galley(&output, "==пример==");
            let fill = mark::fill(&crate::ui::by_id(theme).colors(None));
            assert!(output.shapes.iter().any(|s| matches!(&s.shape, Shape::Vec(parts)
                if parts.iter().filter(|p| matches!(p, Shape::Rect(r) if r.fill == fill)).count() == 2)));
            assert!(text.job.sections.last().unwrap().format.underline.width > 0.);
        }
    }

    #[test]
    fn wide_tables_do_not_expand_the_reading_column() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let _ = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.scope(|ui| {
                    ui.set_width(245.);
                    render(
                        ui,
                        1,
                        "| А | Б | В | Г | Д |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |",
                        &[],
                    );
                    assert!(ui.min_rect().width() <= 246., "{:?}", ui.min_rect());
                });
            });
        });
    }

    #[test]
    fn tables_keep_cells_selectable_and_formatted_and_summarize_by_row() {
        let body = concat!(
            "| Язык | Статус | Сайт |\n",
            "| :--- | :----: | ---: |\n",
            "| `Rust` | ==готово== | [ссылка](https://example.org) |\n",
            "| А | | Б |\n\n",
            "После таблицы",
        );
        assert_eq!(
            summary(body),
            (
                "Язык Статус Сайт".into(),
                "Rust готово ссылка А Б После таблицы".into()
            )
        );
        let output = paint(body, "paper");
        let style = |label| &galley(&output, label).job.sections[0].format;
        assert_eq!(style("Язык").font_id, crate::ui::bold_font(16.));
        assert_eq!(style("Rust").font_id.family, FontFamily::Monospace);
        assert!(style("ссылка").underline.width > 0.);
        assert_eq!(
            style("После таблицы").font_id.family,
            FontFamily::Proportional
        );
        galley(&output, "готово");
        galley(&output, "Б");
        let pos = |text| {
            output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(label) if label.galley.text() == text => Some(label.pos),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(pos("Язык").x, pos("Rust").x);
        assert!(pos("готово").x > pos("Rust").x);
        assert!(pos("ссылка").x > pos("готово").x);
        assert!(pos("После таблицы").y > pos("Б").y);
    }

    #[test]
    fn summary_cache_distinguishes_changed_tags_text_and_snippet_titles() {
        let mut cache = cache::FrameCache::<_, Summaries>::default();
        let mut input = SummaryInput {
            prefix: "**Заголовок** #тег",
            snippet_title: None,
            tags: &[],
        };
        assert_eq!(cache.get(input).0, "Заголовок #тег");
        let tags = ["тег".to_owned()];
        input.tags = &tags;
        assert_eq!(cache.get(input).0, "Заголовок");
        input.prefix = "**Правка** #тег";
        assert_eq!(cache.get(input).0, "Правка");
        input.snippet_title = Some("Пример");
        assert_eq!(cache.get(input), ("Пример".into(), input.prefix.into()));
        input.snippet_title = Some("Другое");
        assert_eq!(cache.get(input).0, "Другое");
    }

    #[test]
    fn summary_skips_the_generated_image_name_but_keeps_article_captions() {
        let image = "![Снимок-1.png](stash-file:0123456789abcdef0123456789abcdef)";
        let note = format!("Заголовок\n\nДо\n\n{image}\n\nПосле");
        assert_eq!(summary(&note), ("Заголовок".into(), "До После".into()));
        assert_eq!(summary(image).0, "Снимок-1.png");
        let article = note
            .replace("stash-file:", "stash-image:")
            .replace("Снимок-1.png", "Ладога");
        assert_eq!(summary(&article).1, "До Ладога После");
    }

    #[test]
    fn summary_keeps_tags_and_extracts_readable_lines() {
        let body = "\n## **Заметка** #работа\n\n- [x] *первый*\n- [ ] [второй](https://example.com) с `кодом`";
        assert_eq!(
            summary(body),
            ("Заметка #работа".into(), "первый второй с кодом".into())
        );
        assert_eq!(summary("```rs\nfn test() {}\n```").0, "fn test() {}");
        let long = format!("A{}", "я".repeat(2050));
        assert_eq!(summary(&long).0.chars().count(), 128);
    }

    #[test]
    fn task_metadata_is_hidden_only_on_actual_checklist_lines() {
        let body = concat!(
            "- [ ] **Сверить** [API](https://example.org) #работа/отчёт @due(2001-08-03T08:05) @p1\r\n",
            "  - [x] Согласовать @p2\r\n\r\n",
            "Обычный текст @p1\n\n",
            "```\n- [ ] пример @p1\n```",
        );
        let source = preview_source(body);
        assert!(source.starts_with(
            "- [ ] **Сверить** [API](https://example.org) #работа/отчёт\r\n  - [x] Согласовать\r\n"
        ));
        assert!(source.contains("- [ ] пример @p1"));
        for theme in ["paper", "dark"] {
            let output = paint(body, theme);
            let title = galley(&output, "Сверить API #работа/отчёт");
            assert!(title
                .job
                .sections
                .iter()
                .any(|s| s.format.underline.width > 0.));
            assert_eq!(
                title.job.sections.last().unwrap().leading_space,
                Inline::Tag.padding()
            );
            galley(&output, "Согласовать");
            galley(&output, "Обычный текст @p1");
            galley(&output, "- [ ] пример @p1");
            let calendar = egui_phosphor::regular::CALENDAR_BLANK;
            galley(&output, &format!("{calendar}  3 августа 2001, 08:05"));
        }
    }

    #[test]
    fn clicking_a_nested_checkbox_returns_its_original_utf8_offset() {
        use eframe::egui::Event as Input;
        let body = "## План\n\n- [ ] Первая @p1\n  - [ ] Вторая @p2\n- [ ] Третья";
        let tasks = stash::store::tasks::parse(1, body, &[]);
        let refs = tasks.iter().collect::<Vec<_>>();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let frame = |events| {
            let mut clicked = None;
            let out = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        clicked = render(ui, 1, body, &refs);
                    });
                },
            );
            (out, clicked)
        };
        let (output, clicked) = frame(vec![]);
        assert!(clicked.is_none());
        let priority = super::super::tasks::priority_color(2, &palette(&ctx));
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.stroke.color == priority && r.rect.size() == Vec2::splat(16.) =>
                {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .expect("second task");
        let (hover, clicked) = frame(vec![Input::PointerMoved(pos)]);
        assert!(clicked.is_none());
        assert_eq!(hover.platform_output.cursor_icon, CursorIcon::PointingHand);
        let button = |pressed| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(frame(vec![button(true)]).1, None);
        assert_eq!(frame(vec![button(false)]).1, body.find("[ ] Вторая"));
    }

    #[test]
    fn only_explicit_web_urls_are_actionable() {
        assert!(web_link("HTTPS://example.com/a?q=1"));
        for url in [
            "file:///C:/app.exe",
            "javascript:alert(1)",
            "//example.com",
            "https://",
            "http://bad\npath",
        ] {
            assert!(!web_link(url));
        }
    }

    #[test]
    fn rendering_rich_text_does_not_launch_anything() {
        let output = paint("# Заголовок\n\n> **Текст** [ссылка](https://example.com)\n\n1. Задачи\n   - [x] ~~готово~~\n   - [ ] ещё\n\n![alt](file:///etc/passwd)\n\n```rust\n    run();\n```", "stash");
        assert!(output.platform_output.commands.is_empty());
    }

    #[test]
    fn headings_and_checked_tasks_keep_their_hierarchy_in_both_themes() {
        for id in ["paper", "dark"] {
            let output = paint(
                "# Заголовок\n\n## Задачи\n\n- [x] Готово\n  - [ ] В работе\n\n#\n\nТекст",
                id,
            );
            let colors = crate::ui::by_id(id).colors(None);
            let style = |text| &galley(&output, text).job.sections[0].format;
            let title = style("Заголовок");
            assert_eq!(title.font_id, crate::ui::bold_font(title.font_id.size));
            assert!(title.font_id.size > style("Задачи").font_id.size);
            assert!(style("Задачи").font_id.size > style("Текст").font_id.size);
            assert_eq!(style("Текст").font_id.family, FontFamily::Proportional);
            assert!(style("Готово").strikethrough.width > 0.);
            assert_eq!(style("Готово").color, colors.muted);
            assert_eq!(style("В работе").strikethrough, Stroke::NONE);
            assert_eq!(style("В работе").color, colors.ink);
        }
    }

    #[test]
    fn inline_tags_share_one_selectable_paragraph_and_skip_protected_text() {
        let output = paint(
            r"См. #Дом/Сад и `#код` [#ссылка](https://example.org) \#текст #abc",
            "dark",
        );
        let galley = galley(&output, "См. #Дом/Сад и #код #ссылка #текст #abc");
        let sections = &galley.job.sections;
        let marked = sections
            .iter()
            .filter(|s| s.leading_space == Inline::Tag.padding())
            .map(|s| &galley.job.text[s.byte_range.clone()])
            .filter(|text| text.starts_with('#'))
            .collect::<Vec<_>>();
        assert_eq!(marked, ["#Дом/Сад"]);
        let style = |token| {
            &sections
                .iter()
                .find(|s| &galley.job.text[s.byte_range.clone()] == token)
                .unwrap()
                .format
        };
        assert_eq!(style("#код").font_id.family, FontFamily::Monospace);
        assert!(style("#ссылка").underline.width > 0.);
    }

    #[test]
    fn custom_note_and_code_fonts_are_independent_in_markdown_and_plain_text() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut prefs = stash::typography::Fonts::default();
        prefs.note.family = "Ubuntu Light".into();
        prefs.note.size = 21;
        prefs.code.size = 18;
        fonts::apply(&ctx, &prefs).unwrap();
        let output = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                render(ui, 1, "# Тема\n\nСм. `файл`\n\n~~~sql\nSELECT 1\n~~~", &[]);
                super::super::note_syntax::read(ui, "Пример", "text");
                super::super::note_syntax::read(ui, "SELECT 2", "sql");
            });
        });
        let section = |text, index: usize| &galley(&output, text).job.sections[index].format;
        assert_eq!(section("Тема", 0).font_id, fonts::note(&ctx, 33., true));
        let note = fonts::note(&ctx, 16., false);
        let code = fonts::code(&ctx, 14.);
        assert_eq!(note.size, 21.);
        assert_eq!(code.size, 18.);
        assert_ne!(note.family, FontFamily::Proportional);
        assert_eq!(section("См. файл", 0).font_id, note);
        assert_eq!(section("Пример", 0).font_id, note);
        assert_eq!(section("См. файл", 1).font_id, code);
        for text in ["SELECT 1", "SELECT 2"] {
            for part in &galley(&output, text).job.sections {
                assert_eq!(part.format.font_id, code);
                assert_eq!(part.format.line_height, Some(27.));
            }
        }
    }

    #[test]
    fn editor_keeps_source_and_highlight_ranges_when_code_uses_another_face() {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let input = "Текст `завтра в 10:00` здесь\n\n~~~sql\nSELECT 1\n~~~";
        let start = input.find("завтра").unwrap();
        let end = input.find(" в ").unwrap();
        let mut job = LayoutJob::default();
        let _ = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                job = super::super::task_input::highlight_job(
                    ui,
                    input,
                    200.,
                    fonts::note(ctx, 16., false),
                    std::slice::from_ref(&(start..end)),
                );
                style_source(ctx, &mut job, None);
            });
        });
        assert_eq!(job.text, input);
        let mut cursor = 0;
        for part in &job.sections {
            assert_eq!(part.byte_range.start, cursor);
            let code = input.find('`').unwrap()..=input.rfind('`').unwrap();
            let in_code = code.contains(&cursor) || cursor >= input.find("~~~").unwrap();
            assert_eq!(part.format.font_id.family == FontFamily::Monospace, in_code);
            assert_eq!(
                part.format.underline.width > 0.,
                part.byte_range == (start..end)
            );
            cursor = part.byte_range.end;
        }
        assert_eq!(cursor, input.len());
    }

    #[test]
    fn detected_code_stays_selectable_as_one_monospace_block_in_both_themes() {
        let code = "$logs = Get-ChildItem -Path $env:TEMP # отчёт";
        for theme in ["paper", "dark"] {
            let colors = crate::ui::by_id(theme).colors(None);
            let output = paint(&format!("~~~\n{code}\n~~~"), theme);
            galley(&output, "PowerShell");
            let job = &galley(&output, code).job;
            assert!(job.sections.iter().all(|s| {
                s.format.font_id == FontId::monospace(14.) && s.format.line_height == Some(21.)
            }));
            for token in ["Get-ChildItem", "-Path", "$env:TEMP", "# отчёт"] {
                assert!(
                    job.sections.iter().any(|s| {
                        &job.text[s.byte_range.clone()] == token && s.format.color != colors.ink
                    }),
                    "{theme} {token}"
                );
            }
        }
    }

    #[test]
    fn code_preserves_indentation_with_and_without_fences() {
        let output = paint(
            "    if ready:\n        start()\n\n```rs\n    run();\n```\n\nplain\n  snippet",
            "stash",
        );
        let text = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(label) => Some(label.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(text.contains(&"    if ready:\n        start()"));
        assert!(text.contains(&"    run();"));
        assert!(text.contains(&"plain\n  snippet"));
    }
}
