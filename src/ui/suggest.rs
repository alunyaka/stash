//! In-place tag completion shared by the library and quick editor.
use super::*;
use eframe::egui::{
    text::{CCursor, CCursorRange},
    text_edit::TextEditOutput,
};
use std::{ops::Range, sync::Arc};

const ROW: f32 = 27.;
const PAD: f32 = 4.;

#[derive(Clone)]
struct Menu {
    field: Id,
    pass: u64,
    span: Range<usize>,
    cursor: usize,
    fragment: String,
    // One snapshot per text change. Cursor movement reuses it and paints
    // only the rows that fit in the viewport, even for a large tag tree.
    choices: Arc<[String]>,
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
    fn new(
        field: Id,
        text: &str,
        cursor: usize,
        body: bool,
        tags: &[(String, usize)],
    ) -> Option<Self> {
        let span = if body {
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
        let choices: Vec<_> = tags
            .iter()
            .filter(|(tag, _)| prefix.is_empty() || tag.to_lowercase().starts_with(&prefix))
            .map(|(tag, _)| if hash { format!("#{tag}") } else { tag.clone() })
            .filter(|replacement| replacement != fragment)
            .collect();
        if choices.is_empty() {
            return None;
        }
        Some(Self {
            field,
            pass: 0,
            span,
            cursor,
            fragment: fragment.into(),
            choices: choices.into(),
            selected: 0,
            rect: Rect::NOTHING,
            first: 0,
        })
    }

    // Consume only unmodified navigation keys while the list is actually visible.
    // Handle a press before TextEdit drops focus when clicking outside its rect.
    fn accept(&mut self, ctx: &Context) -> bool {
        ctx.input_mut(|input| {
            if input.pointer.primary_pressed() {
                if let Some(pos) = input.pointer.interact_pos() {
                    if self.rect.shrink(PAD).contains(pos) {
                        let row = ((pos.y - self.rect.top() - PAD) / ROW) as usize;
                        self.selected = (self.first + row).min(self.choices.len() - 1);
                        return true;
                    }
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
        let chosen = &self.choices[self.selected];
        text.delete_char_range(self.span.clone());
        let offset = text.insert_text(chosen, self.span.start);
        let cursor = CCursor::new(self.span.start + offset);
        let mut state = TextEdit::load_state(ctx, self.field).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
        state.store(ctx, self.field);
    }

    fn show(mut self, ctx: &Context, caret: Rect) {
        let bounds = ctx.screen_rect().shrink(5.);
        let below = bounds.bottom() - caret.bottom() - PAD;
        let above = caret.top() - bounds.top() - PAD;
        let rows = self.choices.len().min(6);
        let up = below < ROW * rows as f32 + 2. * PAD && above > below;
        let space = if up { above } else { below };
        let visible = rows.min(((space - 2. * PAD) / ROW) as usize);
        if visible == 0 || bounds.width() < 80. {
            return;
        }
        self.first = self
            .first
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(visible))
            .min(self.choices.len() - visible);
        let size = vec2(235_f32.min(bounds.width()), ROW * visible as f32 + 2. * PAD);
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
                    let start = self.rect.min + vec2(PAD, PAD + (i - self.first) as f32 * ROW);
                    let row = Rect::from_min_size(start, vec2(size.x - 2. * PAD, ROW));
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
                    let mut offset = 8.;
                    if let Some(mark) = tag_icons::get(ctx, &self.choices[i]) {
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
                        &self.choices[i],
                        FontId::proportional(14.),
                        if selected { colors.accent } else { colors.ink },
                    );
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

pub(super) fn field(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    body: bool,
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
    let mut out = draw(ui, text);
    if accept {
        out.response.request_focus();
        out.response.mark_changed();
        ui.ctx().request_repaint();
        return out.response;
    }
    if let Some(range) = out.cursor_range.filter(|r| r.is_empty()) {
        let cursor = range.primary.ccursor.index;
        let menu = if out.response.changed() {
            Menu::new(id, text, cursor, body, tags)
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
    field(ui, id, text, true, tags, |ui, buffer| {
        let now = chrono::Local::now().naive_local();
        let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
            let spans = task_input::spans(text, options.previous, options.auto, now);
            let mut job =
                task_input::highlight_job(ui, text, wrap_width, options.font.clone(), &spans);
            markdown::style_source(ui.ctx(), &mut job);
            ui.fonts(|f| f.layout_job(job))
        };
        TextEdit::multiline(buffer)
            .id(id)
            .font(options.font.clone())
            .layouter(&mut layouter)
            .frame(false)
            .min_size(vec2(ui.available_width(), options.height))
            .desired_rows(3)
            .hint_text(RichText::new(options.hint).color(palette(ui.ctx()).muted))
            .desired_width(f32::INFINITY)
            .show(ui)
    })
}

pub(super) fn tags(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    width: f32,
    tags: &[(String, usize)],
) -> Response {
    field(ui, id, text, false, tags, |ui, buffer| {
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

    fn press(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame(ctx: &Context, text: &mut String, multiline: bool, events: Vec<Event>) {
        frame_with_tags(ctx, text, multiline, events, &catalog());
    }

    fn frame_with_tags(
        ctx: &Context,
        text: &mut String,
        multiline: bool,
        events: Vec<Event>,
        choices: &[(String, usize)],
    ) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(450., 205.))),
            events,
            ..Default::default()
        };
        let id = Id::new("field");
        let _ = ctx.run(input, |ctx| {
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
                    tags(ui, id, text, 250., choices);
                }
            });
        });
    }

    fn type_prefix(text: &mut String, prefix: &str, multiline: bool) -> Context {
        let ctx = Context::default();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, text, multiline, vec![]);
        frame(&ctx, text, multiline, vec![Event::Text(prefix.into())]);
        ctx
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
        let menu = Menu::new(Id::new("edit"), &text, 6, true, &catalog()).unwrap();
        menu.apply(&ctx, &mut text);
        assert_eq!(text, "📂 «#Работа» потом");
        for source in ["обычный текст", "`#ра`", "~~~\n#ра\n~~~"] {
            let cursor = source.trim_end_matches(['`', '~', '\n']).chars().count();
            assert!(Menu::new(Id::new("edit"), source, cursor, true, &catalog()).is_none());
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
