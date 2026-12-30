//! Keep attachment identity separate from editable text. The marker contains
//! no original path, and only a token from the current draft can display a file.
mod pictures;
use super::*;
use crate::store::{Draft, Incoming};
use eframe::egui::{
    text::{CCursor, CCursorRange, LayoutJob},
    text_edit::TextEditOutput,
};
pub(in crate::ui) use pictures::EditorImages;
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

fn original(input: &Incoming, files: &[Attachment], index: usize) -> Option<usize> {
    let Incoming::File(path) = input else {
        return None;
    };
    if files.get(index).is_some_and(|f| f.path == *path) {
        Some(index)
    } else {
        // Removing an earlier attachment changes the index in the draft but
        // not the stored index used for opening, resizing and OCR.
        files.iter().position(|f| f.path == *path)
    }
}

fn picture(input: &Incoming, files: &[Attachment], index: usize) -> bool {
    match input {
        Incoming::Png(_) => true,
        Incoming::File(path) => match original(input, files, index) {
            Some(i) => is_image(&files[i].name),
            None => path
                .file_name()
                .is_some_and(|name| is_image(&name.to_string_lossy())),
        },
    }
}

pub(in crate::ui) fn name(input: &Incoming, originals: &[Attachment], index: usize) -> String {
    match input {
        Incoming::File(p) => original(input, originals, index)
            .map(|i| originals[i].name.clone())
            .unwrap_or_else(|| {
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }),
        Incoming::Png(_) => format!("Снимок-{}.png", index + 1),
    }
}

fn label(name: &str) -> String {
    // A filename may contain Markdown delimiters, hashtags, task syntax or
    // links. Escape these before putting a display name into the document.
    let mut out = String::new();
    for ch in name.chars() {
        if r"\[]<>!*_`|~#&".contains(ch) {
            out.push('\\');
        }
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    out
}

/// Returns the number of *new* line breaks before/after the block. Quick
/// capture uses this to restore the exact source on a switch to code.
pub(crate) fn insert_inline(
    ctx: &Context,
    id: Id,
    draft: &mut Draft,
    files: Vec<Incoming>,
) -> anyhow::Result<(usize, usize)> {
    if files.is_empty() {
        return Ok((0, 0));
    }
    // A file-only capture belongs in Files, not in Notes. Keep its body
    // genuinely empty so the library can still classify it that way.
    if draft.body.trim().is_empty() {
        draft.files.extend(files);
        ctx.request_repaint();
        return Ok((0, 0));
    }
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let text = &mut draft.body;
    let at = state
        .cursor
        .char_range()
        .map(|r| r.primary.index)
        .unwrap_or_else(|| text.chars().count())
        .min(text.chars().count());
    let byte = text.byte_index_from_char_index(at);
    // Keep the selected text, putting the new block at the active caret.
    let mut block = String::new();
    if byte != 0 && !text[..byte].ends_with('\n') {
        block.push('\n');
    }
    if byte != 0 && !text[..byte].ends_with("\n\n") {
        block.push('\n');
    }
    let leading = block.len();
    let mut bindings = Vec::with_capacity(files.len());
    for (offset, file) in files.iter().enumerate() {
        let index = draft.files.len() + offset;
        let mut token = [0; 16];
        getrandom::fill(&mut token)
            .map_err(|_| anyhow::anyhow!("Не удалось создать ссылку на вложение"))?;
        let token = format!("{:032x}", u128::from_le_bytes(token));
        let name = name(file, &[], index);
        if is_image(&name) {
            block.push('!');
        }
        block.push_str(&format!("[{}](stash-file:{token})\n\n", label(&name)));
        bindings.push((index, token));
    }
    // Reuse the line breaks that were already at the caret.
    let next = at + block.chars().count();
    let trailing = text[byte..]
        .bytes()
        .take(2)
        .take_while(|&b| b == b'\n')
        .count();
    block.truncate(block.len() - trailing);
    text.insert_str(byte, &block);
    draft.files.extend(files);
    // A paste inside a fenced example, e.g. a Python snippet in a note, must
    // not inject raw Markdown into the code. Keep such files in the footer.
    if !crate::store::inline_attachments(text).any(|(_, key)| key == bindings[0].1) {
        text.replace_range(byte..byte + block.len(), "");
        ctx.request_repaint();
        return Ok((0, 0));
    }
    draft.inline.extend(bindings);
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(next))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
    Ok((leading, 2 - trailing))
}

struct Card {
    task: Option<i64>,
    key: Id,
    bytes: Range<usize>,
    chars: Range<usize>,
    index: usize,
}

type Cards = Arc<[Card]>;

#[derive(Default)]
struct Parser;

impl cache::ComputerMut<(&str, &[(usize, String)]), Cards> for Parser {
    fn compute(&mut self, (body, bindings): (&str, &[(usize, String)])) -> Cards {
        let mut positions: HashMap<_, _> = bindings
            .iter()
            .map(|(index, key)| (key.as_str(), (*index, 0usize)))
            .collect();
        let mut byte = 0;
        let mut chars = 0;
        let mut spans: Vec<_> = crate::store::inline_attachments(body)
            .filter_map(|(bytes, key)| {
                let (index, occurrence) = positions.get_mut(key)?;
                // The same token can be pasted twice. Keep the widget id
                // stable while editing the text before an illustration.
                let key = Id::new(("draft-image", key, *occurrence));
                *occurrence += 1;
                Some(Card {
                    key,
                    bytes,
                    chars: 0..0,
                    index: *index,
                    task: None,
                })
            })
            .collect();
        for (bytes, task) in crate::store::embedded::blocks(body) {
            spans.push(Card {
                key: Id::new(("embedded", task, bytes.start)),
                bytes,
                chars: 0..0,
                index: 0,
                task: Some(task),
            });
        }
        spans.sort_by_key(|card| card.bytes.start);
        for card in &mut spans {
            let start = chars + body[byte..card.bytes.start].chars().count();
            byte = card.bytes.end;
            chars = start + body[card.bytes.clone()].chars().count();
            card.chars = start..chars;
        }
        spans.into()
    }
}

// Parse at most once for the footer, TextEdit layout and overlay in a frame.
// Keep only offsets in the cache, never an extra copy of the files or note.
fn cards(ctx: &Context, body: &str, bindings: &[(usize, String)]) -> Cards {
    type Cache = cache::FrameCache<Cards, Parser>;
    ctx.memory_mut(|m| m.caches.cache::<Cache>().get((body, bindings)))
}

pub(in crate::ui) struct Inline<'a, 'images> {
    draft_files: &'a [Incoming],
    images: Option<EditorImages<'images>>,
    bindings: &'a [(usize, String)],
    previews: &'a mut thumbnails::Previews,
    quick: bool,
    displayed: Cards,
    remove: Option<usize>,
}

fn close_button(ui: &Ui, id: Id, rect: Rect, wide: bool) -> Response {
    let center = if wide {
        rect.right_top() + vec2(-21., 21.)
    } else {
        rect.right_center() - vec2(18., 0.)
    };
    ui.interact(
        Rect::from_center_size(center, Vec2::splat(30.)),
        id.with("remove"),
        Sense::click(),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .on_hover_text("Убрать вложение")
}

fn photo(
    painter: &Painter,
    rect: Rect,
    image: Option<TextureHandle>,
    name: &str,
    close: &Response,
    selected: bool,
) {
    let c = palette(&close.ctx);
    painter.rect_filled(rect, 10, c.pale);
    if let Some(image) = image {
        // Crop only the UV rectangle. Keep the original pixels in the draft.
        let ratio = rect.size() / image.size_vec2();
        let uv = Rect::from_center_size(pos2(0.5, 0.5), ratio / ratio.max_elem());
        painter
            .add(epaint::RectShape::filled(rect, 10, Color32::WHITE).with_texture(image.id(), uv));
    } else {
        // Also serves as the fallback for corrupt and oversized images.
        list::line(
            painter,
            rect.shrink2(vec2(40., 0.)),
            &format!("{}   {name}", icon::IMAGE),
            FontId::proportional(14.),
            c.muted,
        );
    }
    if selected {
        painter.rect_stroke(rect, 10, Stroke::new(2_f32, c.accent), StrokeKind::Inside);
    }
    paint_close(painter, close);
}

fn paint_close(painter: &Painter, close: &Response) {
    let c = palette(&close.ctx);
    let center = close.rect.center();
    painter.circle_filled(center, 13., c.panel);
    controls::glyph(
        painter,
        center,
        icon::X,
        15.,
        if close.hovered() || close.has_focus() {
            c.red
        } else {
            c.muted
        },
    );
}

impl Inline<'_, '_> {
    // Reserve a row for each attachment without losing the text offsets egui
    // uses to move the caret, undo and select the surrounding paragraphs.
    pub(in crate::ui) fn layout(&mut self, ui: &Ui, job: &mut LayoutJob) {
        self.displayed = cards(ui.ctx(), &job.text, self.bindings);
        if self.displayed.is_empty() {
            return;
        }
        let mut spans = self.displayed.iter().peekable();
        for mut section in std::mem::take(&mut job.sections) {
            while let Some(card) = spans.peek() {
                let range = &card.bytes;
                if section.byte_range.is_empty() || range.start >= section.byte_range.end {
                    break;
                }
                if (card.task.is_none() && card.index >= self.draft_files.len())
                    || range.end <= section.byte_range.start
                {
                    spans.next();
                    continue;
                }
                if section.byte_range.start < range.start {
                    let mut before = section.clone();
                    before.byte_range.end = range.start;
                    job.sections.push(before);
                    section.byte_range.start = range.start;
                }
                let mut row = section.clone();
                row.byte_range.end = range.end.min(section.byte_range.end);
                let height = if card.task.is_some() {
                    38.
                } else if picture(&self.draft_files[card.index], self.originals(), card.index) {
                    if self.quick {
                        116.
                    } else {
                        let width = (job.wrap.max_width - 2.).max(1.);
                        self.photo_size(ui, card.key, card.index, width).y.max(46.) + 6.
                    }
                } else {
                    52.
                };
                row.format = TextFormat {
                    font_id: FontId::proportional(1.),
                    color: Color32::TRANSPARENT,
                    line_height: Some(height),
                    ..Default::default()
                };
                section.byte_range.start = row.byte_range.end;
                job.sections.push(row);
            }
            if !section.byte_range.is_empty() {
                job.sections.push(section);
            }
        }
    }

    pub(in crate::ui) fn paint(&mut self, ui: &mut Ui, out: &TextEditOutput) {
        let colors = palette(ui.ctx());
        let clip = out.text_clip_rect.intersect(ui.clip_rect());
        let painter = ui.painter().with_clip_rect(clip);
        let displayed = Arc::clone(&self.displayed);
        let mut cards = displayed.iter().peekable();
        let mut chars = 0;
        for row in &out.galley.rows {
            let Some(card) = cards.peek() else {
                break;
            };
            chars += row.char_count_including_newline();
            if card.chars.start >= chars {
                continue;
            }
            let card = cards.next().unwrap();
            let mut rect = row.rect.translate(out.galley_pos.to_vec2());
            rect.max.x = out.galley_pos.x + out.galley.job.wrap.max_width;
            let rect = rect.shrink2(vec2(1., 3.));
            if !clip.intersects(rect) {
                continue;
            }
            if let Some(task) = card.task {
                super::super::embedded::paint(ui, rect, task, card.key, self.quick);
                continue;
            }
            let Some(file) = self.draft_files.get(card.index) else {
                continue;
            };
            let file_name = name(file, self.originals(), card.index);
            let id = out
                .response
                .id
                .with(("editor-attachment", card.bytes.start));
            let selected = out.state.cursor.char_range().is_some_and(|r| {
                let [a, b] = r.sorted();
                a.index < card.chars.end && b.index > card.chars.start
            });
            let wide = is_image(&file_name);
            let picture = wide && !self.quick;
            let controls = if picture {
                self.paint_photo(ui, &painter, card.key, card.index, rect, selected);
                None
            } else {
                let remove = close_button(ui, id, rect, wide);
                let select = ui
                    .interact(
                        Rect::from_min_max(rect.min, pos2(remove.rect.left(), rect.bottom())),
                        id,
                        Sense::click(),
                    )
                    .on_hover_text(&file_name);
                if remove.clicked() {
                    self.remove = Some(card.index);
                }
                Some((remove, select))
            };
            if controls
                .as_ref()
                .is_some_and(|(_, select)| select.clicked())
                || out.state.cursor.char_range().is_some_and(|r| {
                    // Crossing a card with the arrow keys should take one step,
                    // not a separate step for every character in a hidden URL.
                    r.primary.index == r.secondary.index
                        && r.primary.index > card.chars.start
                        && r.primary.index < card.chars.end
                })
            {
                let mut state = out.state.clone();
                state.cursor.set_char_range(Some(CCursorRange::two(
                    CCursor::new(card.chars.start),
                    CCursor::new(card.chars.end),
                )));
                state.store(ui.ctx(), out.response.id);
                out.response.request_focus();
                ui.ctx().request_repaint();
            }
            let Some((remove, _)) = controls else {
                continue;
            };
            let close = remove.rect;
            if wide {
                photo(
                    &painter,
                    rect,
                    self.previews.texture(ui.ctx(), card.index, file),
                    &file_name,
                    &remove,
                    selected,
                );
                continue;
            }
            painter.rect_filled(
                rect,
                8,
                if selected {
                    colors.selected
                } else {
                    colors.pale
                },
            );
            let thumbnail =
                Rect::from_min_size(rect.min + Vec2::splat(6.), Vec2::splat(rect.height() - 12.));
            controls::glyph(&painter, thumbnail.center(), icon::FILE, 20., colors.accent);
            let label = Rect::from_min_max(
                pos2(thumbnail.right() + 10., rect.top()),
                pos2(close.left() - 6., rect.bottom()),
            );
            if label.is_positive() {
                list::line(
                    &painter,
                    label,
                    &file_name,
                    FontId::proportional(14.),
                    colors.ink,
                );
            }
            controls::glyph(
                &painter,
                close.center(),
                icon::X,
                16.,
                if remove.hovered() {
                    colors.red
                } else {
                    colors.muted
                },
            );
        }
    }
}

// Let TextEdit delete a whole marker in one undoable operation at its
// boundary. Deleting a single bracket would expose the private token.
fn select_for_delete(ctx: &Context, id: Id, draft: &Draft) {
    let (back, del) = ctx.input(|input| {
        (
            input.key_pressed(Key::Backspace),
            input.key_pressed(Key::Delete),
        )
    });
    if !(back || del) || !ctx.memory(|m| m.has_focus(id)) {
        return;
    }
    let Some(mut state) = TextEdit::load_state(ctx, id) else {
        return;
    };
    let Some(cursor) = state
        .cursor
        .char_range()
        .filter(|r| r.primary.index == r.secondary.index)
    else {
        return;
    };
    let index = cursor.primary.index;
    let cards = cards(ctx, &draft.body, &draft.inline);
    if let Some(card) = cards
        .iter()
        .find(|c| (back && index == c.chars.end) || (del && index == c.chars.start))
    {
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(card.chars.start),
            CCursor::new(card.chars.end),
        )));
        state.store(ctx, id);
    }
}

pub(in crate::ui) fn editor(
    ui: &mut Ui,
    id: Id,
    draft: &mut Draft,
    images: Option<EditorImages<'_>>,
    previews: &mut thumbnails::Previews,
    tags: &[(String, usize)],
    mut options: suggest::Body<'_>,
) -> Response {
    let photos = images.as_ref().map_or(&[][..], |v| v.tail);
    if draft.inline.is_empty() && photos.is_empty() && !draft.body.contains("](stash-task:") {
        return suggest::body(ui, id, &mut draft.body, tags, options);
    }
    if !photos.is_empty() {
        options.height = 48.;
    }
    select_for_delete(ui.ctx(), id, draft);
    let mut inline = Inline {
        draft_files: &draft.files,
        images,
        bindings: &draft.inline,
        previews,
        quick: quick::is_body(id),
        displayed: Arc::default(),
        remove: None,
    };
    let mut response =
        suggest::body_inline(ui, id, &mut draft.body, tags, options, Some(&mut inline));
    for &index in photos {
        let key = id.with(("trailing-image", index));
        let width = ui.available_width();
        let size = inline.photo_size(ui, key, index, width);
        let (area, _) = ui.allocate_exact_size(vec2(width, size.y.max(46.)), Sense::hover());
        if ui.is_rect_visible(area) {
            inline.paint_photo(ui, &ui.painter().clone(), key, index, area, false);
        }
    }
    if let Some(index) = inline.remove {
        remove(ui.ctx(), id, draft, index, previews);
        response.mark_changed();
    }
    response
}

// Deleting just the marker in the text makes the file visible in the footer
// again. Only the explicit remove action detaches it from the note.
fn placed(ctx: &Context, draft: &Draft) -> HashSet<usize> {
    if draft.inline.is_empty() {
        return HashSet::new();
    }
    cards(ctx, &draft.body, &draft.inline)
        .iter()
        .filter(|c| c.task.is_none())
        .map(|c| c.index)
        .collect()
}

pub(in crate::ui) fn has_footer(ctx: &Context, draft: &Draft) -> bool {
    draft.files.len() > draft.inline.len() || draft.files.len() > placed(ctx, draft).len()
}

/// Bare images keep a genuinely empty source for Files. Display them after
/// the editable text just like unplaced illustrations in the reader.
pub(in crate::ui) fn unplaced(
    ctx: &Context,
    draft: &Draft,
    originals: &[Attachment],
    snippet: bool,
) -> (Vec<usize>, bool) {
    if snippet {
        return (Vec::new(), !draft.files.is_empty());
    }
    let used = placed(ctx, draft);
    let mut photos = Vec::new();
    let mut has_files = false;
    for (i, file) in draft.files.iter().enumerate() {
        if !used.contains(&i) {
            if picture(file, originals, i) {
                photos.push(i);
            } else {
                has_files = true;
            }
        }
    }
    (photos, has_files)
}

pub(in crate::ui) fn footer(
    ui: &mut Ui,
    id: Id,
    draft: &mut Draft,
    original_files: &[Attachment],
    previews: &mut thumbnails::Previews,
    files_height: f32,
    snippet: bool,
) -> bool {
    let colors = palette(ui.ctx());
    if quick::is_body(id) && draft.files.len() == 1 && (snippet || has_footer(ui.ctx(), draft)) {
        let file = &draft.files[0];
        let label = name(file, original_files, 0);
        if is_image(&label) {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), files_height), Sense::hover());
            response.on_hover_text(&label);
            let close = close_button(ui, id, rect, true);
            if ui.is_rect_visible(rect) {
                photo(
                    ui.painter(),
                    rect,
                    previews.texture(ui.ctx(), 0, file),
                    &label,
                    &close,
                    false,
                );
            }
            if close.clicked() {
                remove(ui.ctx(), id, draft, 0, previews);
                return true;
            }
            return false;
        }
    }
    if draft.inline.is_empty() && (quick::is_body(id) || snippet) {
        let count = draft.files.len();
        super::super::editor::incoming(
            ui,
            &mut draft.files,
            original_files,
            previews,
            files_height,
            colors,
        );
        return draft.files.len() != count;
    }
    let used = if snippet {
        HashSet::new()
    } else {
        placed(ui.ctx(), draft)
    };
    let indices: Vec<_> = (0..draft.files.len())
        .filter(|i| !used.contains(i))
        .filter(|&i| quick::is_body(id) || snippet || !picture(&draft.files[i], original_files, i))
        .collect();
    if indices.is_empty() {
        return false;
    }
    let Some(index) = super::super::editor::incoming_rows(
        ui,
        &draft.files,
        original_files,
        previews,
        files_height,
        colors,
        Some(&indices),
    ) else {
        return false;
    };
    remove(ui.ctx(), id, draft, index, previews);
    true
}

fn remove(
    ctx: &Context,
    id: Id,
    draft: &mut Draft,
    index: usize,
    previews: &mut thumbnails::Previews,
) {
    if draft.inline.iter().any(|(i, _)| *i == index) {
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        let mut cursor = state.cursor.char_range();
        for card in cards(ctx, &draft.body, &draft.inline)
            .iter()
            .rev()
            .filter(|c| c.index == index)
        {
            let mut span = card.bytes.clone();
            let newline = draft.body[span.end..]
                .bytes()
                .take(2)
                .take_while(|&b| b == b'\n')
                .count();
            span.end += newline;
            draft.body.replace_range(span, "");
            if let Some(range) = &mut cursor {
                for c in [&mut range.primary, &mut range.secondary] {
                    let removed = c
                        .index
                        .saturating_sub(card.chars.start)
                        .min(card.chars.len() + newline);
                    c.index -= removed;
                }
            }
        }
        state.cursor.set_char_range(cursor);
        state.store(ctx, id);
    }
    draft.inline.retain_mut(|(i, _)| {
        if *i == index {
            return false;
        }
        if *i > index {
            *i -= 1;
        }
        true
    });
    draft.files.remove(index);
    previews.remove(index);
    ctx.request_repaint();
}

#[cfg(test)]
mod tests;
