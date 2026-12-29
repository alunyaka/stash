//! Keep the reader's selection in character coordinates. The built-in Label
//! selection only exposes "has selection", not the selected text. In particular
//! a context menu must never borrow the system clipboard to get that text.
use super::*;
use eframe::egui::{
    text::CCursor,
    text_selection::{text_cursor_state::slice_char_range, visuals, CursorRange, TextCursorState},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Point(usize, usize); // block in display order, then Unicode scalar offset

#[derive(Clone, Copy, PartialEq, Eq)]
struct Span {
    anchor: Point,
    end: Point,
}

impl Span {
    fn range(self, index: usize, galley: &Galley) -> Option<CursorRange> {
        let Point(first, from) = self.anchor.min(self.end);
        let Point(last, to) = self.anchor.max(self.end);
        if !(first..=last).contains(&index) {
            return None;
        }
        let start = if index == first {
            galley.from_ccursor(CCursor::new(from))
        } else {
            galley.begin()
        };
        let end = if index == last {
            galley.from_ccursor(CCursor::new(to))
        } else {
            galley.end()
        };
        Some(CursorRange::two(start, end))
    }
}

#[derive(Clone)]
struct Block {
    galley: Arc<Galley>,
    line: Option<usize>,
}

#[derive(Default, Clone)]
struct Reader {
    owner: Option<Id>,
    span: Option<Span>,
    captured: Option<Span>,
    start: Option<Id>,
    blocks: Vec<Block>,
    selected: Option<Arc<Selection>>,
    menu: bool,
}

impl Reader {
    fn capture(&mut self) {
        self.captured = self.span;
        self.selected = None;
        let Some(span) = self.span else { return };
        if span.anchor == span.end || span.anchor.max(span.end).0 >= self.blocks.len() {
            return;
        }
        let mut text = String::new();
        let mut line = None;
        for (i, block) in self.blocks.iter().enumerate() {
            let Some(range) = span.range(i, &block.galley) else {
                continue;
            };
            let source = block.galley.text();
            if text.is_empty() {
                line = block.line.map(|start| {
                    let before = slice_char_range(source, 0..range.as_sorted_char_range().start);
                    start + before.bytes().filter(|b| *b == b'\n').count()
                });
            } else {
                text.push('\n');
            }
            text.push_str(range.slice_str(source));
        }
        if !text.is_empty() {
            self.selected = Some(Arc::new(Selection { text, line }));
        }
    }
}

fn id() -> Id {
    Id::new("reader-fragments")
}

pub(super) fn begin(ctx: &Context, owner: Option<Id>) {
    let clear = ctx.input(|i| {
        (i.pointer.primary_pressed() && !i.modifiers.shift) || i.key_pressed(Key::Escape)
    });
    ctx.data_mut(|d| {
        let r = d.get_temp_mut_or_default::<Reader>(id());
        if r.owner != owner || (clear && !r.menu) {
            *r = Reader {
                owner,
                ..Default::default()
            };
        }
        r.menu = false;
    });
}

fn selected(ctx: &Context) -> Option<Arc<Selection>> {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Reader>(id()).selected.clone())
}

pub(crate) fn read_selection(ctx: &Context) -> Option<String> {
    selected(ctx).map(|s| s.text.clone())
}

pub(super) fn finish(ctx: &Context) {
    let (dragging, copy) =
        ctx.input(|i| (i.pointer.primary_down(), i.events.contains(&Event::Copy)));
    ctx.data_mut(|d| {
        let r = d.get_temp_mut_or_default::<Reader>(id());
        if r.blocks.is_empty()
            || r.span
                .is_some_and(|s| s.anchor.max(s.end).0 >= r.blocks.len())
        {
            r.span = None;
        }
        if !dragging && r.span != r.captured {
            r.capture();
        }
        r.blocks.clear();
    });
    if copy {
        if let Some(text) = super::read_selection(ctx) {
            ctx.copy_text(text);
        }
    }
}

/// Render with egui's wrapping, word/line selection and highlight. Share
/// endpoints between Markdown paragraphs and between filtered log rows.
pub(in crate::ui) fn label(ui: &mut Ui, label: Label, line: Option<usize>) -> Response {
    let label = label.selectable(true);
    let ctx = ui.ctx();
    let active = ctx.viewport_id() == ViewportId::ROOT
        && ctx.data_mut(|d| d.get_temp_mut_or_default::<Reader>(id()).owner.is_some());
    if !active {
        return ui.add(label);
    }
    let (pos, mut galley, response) = label.layout_in_ui(ui);
    let ctx = ui.ctx();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), galley.text()));
    let (pointer, press, shift, drag, all) = ui.input(|i| {
        (
            i.pointer.interact_pos(),
            i.pointer.primary_pressed(),
            i.modifiers.shift,
            i.pointer.primary_down() || i.pointer.primary_released(),
            i.modifiers.command && i.key_pressed(Key::A),
        )
    });
    let mut click = None;
    let mut endpoint = None;
    if let Some(pointer) = pointer
        .filter(|_| response.contains_pointer() || response.dragged_by(PointerButton::Primary))
    {
        let cursor = galley.cursor_from_pos(pointer - pos);
        if response.double_clicked() || response.triple_clicked() {
            let mut state = TextCursorState::default();
            state.pointer_interaction(ui, &response, cursor, &galley, false);
            click = state
                .char_range()
                .map(|r| (r.secondary.index, r.primary.index));
        } else if press && response.contains_pointer() {
            click = Some((cursor.ccursor.index, cursor.ccursor.index));
        } else if drag {
            endpoint = Some(cursor.ccursor.index);
        }
    }
    let range = ctx.data_mut(|d| {
        let r = d.get_temp_mut_or_default::<Reader>(id());
        let index = r.blocks.len();
        // Filtered rows are virtualized. Scrolling or paging must never
        // offer the previous text or a link into an unrelated log line.
        let block = response.id.with((line, galley.text().len()));
        if r.span.is_some_and(|s| s.anchor.min(s.end).0 == index)
            && r.start.is_some_and(|old| old != block)
            && !drag
            && click.is_none()
        {
            r.span = None;
            r.selected = None;
        }
        r.blocks.push(Block {
            galley: galley.clone(),
            line,
        });
        if let Some((from, to)) = click {
            let anchor = r
                .span
                .filter(|_| shift)
                .map_or(Point(index, from), |s| s.anchor);
            r.span = Some(Span {
                anchor,
                end: Point(index, to),
            });
        } else if let Some(span) = &mut r.span {
            if all && span.end.0 == index {
                span.anchor = Point(index, 0);
                span.end = Point(index, galley.end().ccursor.index);
            } else if let Some(offset) = endpoint {
                span.end = Point(index, offset);
            }
        }
        if r.span.is_some_and(|s| s.anchor.min(s.end).0 == index) {
            r.start = Some(block);
        }
        r.span.and_then(|s| s.range(index, &galley))
    });
    if response.hovered() || response.dragged() {
        ctx.set_cursor_icon(CursorIcon::Text);
    }
    if ui.is_rect_visible(response.rect) {
        if let Some(range) = &range {
            visuals::paint_text_selection(&mut galley, ui.visuals(), range, None);
        }
        ui.painter().galley(pos, galley, ui.visuals().text_color());
    }
    if range.is_some_and(|r| !r.is_empty()) {
        if let Some(selection) = selected(ctx) {
            response.context_menu(|ui| {
                let text = &selection.text;
                if ui.button("Копировать").clicked() {
                    ui.ctx().copy_text(text.clone());
                    ui.close_menu();
                }
                crate::ui::transforms::menu(ui, text);
                if selection.line.is_none() {
                    editor(ui, text)
                } else {
                    menu(ui, text, selection.line)
                }
            });
            if response.context_menu_opened() {
                ctx.data_mut(|d| d.get_temp_mut_or_default::<Reader>(id()).menu = true);
            }
        }
    }
    response
}

pub(crate) fn has_selection(ctx: &Context) -> bool {
    selected(ctx).is_some()
}
