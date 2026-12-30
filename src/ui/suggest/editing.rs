//! Selection and keyboard behavior shared by notes and snippets.
use super::*;

// egui 0.31 treats non-ASCII letters as punctuation. Resolve a double click
// against the actual galley, in character coordinates, just like paste.
fn word_at(text: &str, at: usize) -> CCursorRange {
    let (left, right) = text.split_at(text.byte_index_from_char_index(at));
    let word = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '\u{300}'..='\u{36f}');
    let before = left.chars().rev().take_while(word).count();
    let after = right.chars().take_while(word).count();
    if before + after > 0 {
        return CCursorRange::two(CCursor::new(at - before), CCursor::new(at + after));
    }
    // A gap between words must never expand into a run of Cyrillic text.
    let gap = |c: &char| c.is_whitespace() && !matches!(c, '\n' | '\r');
    CCursorRange::two(
        CCursor::new(at - left.chars().rev().take_while(gap).count()),
        CCursor::new(at + right.chars().take_while(gap).count()),
    )
}

// The reader scrolls a stack of paragraphs, the editor scrolls a single
// TextEdit. Anchor the newly laid-out caret to the clicked row once. Retain
// its source offset for a second click while fonts and wrapping change.
pub(super) fn restore_caret(ui: &Ui, out: &TextEditOutput) {
    let id = out.response.id;
    let click = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<(f64, Pos2, usize)>(id.with("reader-click")));
    let Some(range) = out.cursor_range else {
        return;
    };
    let caret = out
        .galley
        .pos_from_cursor(&range.primary)
        .translate(out.galley_pos.to_vec2());
    let clip = ui.clip_rect();
    let mut target = caret;
    let align = if let Some(click) = click {
        ui.ctx()
            .data_mut(|d| d.insert_temp(id.with("reader-anchor"), click));
        let margin = caret.height() / 2. + 4.;
        let y = if clip.height() > 2. * margin {
            click.1.y.clamp(clip.top() + margin, clip.bottom() - margin)
        } else {
            clip.center().y
        };
        target = target.translate(vec2(0., clip.center().y - y));
        Some(Align::Center)
    } else if out.response.gained_focus()
        && !ui.memory(|m| m.had_focus_last_frame(Id::new("draft")))
        && !clip.contains_rect(caret)
    {
        None
    } else {
        return;
    };
    ui.scroll_to_rect_animation(target, align, style::ScrollAnimation::none());
    ui.ctx().request_discard("Show the new editor caret");
}

pub(super) fn double_click(ctx: &Context, out: &mut TextEditOutput) {
    let triple = out.response.triple_clicked();
    if (!out.response.double_clicked() && !triple) || out.response.changed() {
        return;
    }
    let Some(pointer) = out.response.interact_pointer_pos() else {
        return;
    };
    let text = out.galley.text();
    let options = ctx.options(|o| o.input_options.clone());
    let previous = ctx
        .data(|d| d.get_temp::<(f64, Pos2, usize)>(out.response.id.with("reader-anchor")))
        .filter(|(time, pos, at)| {
            ctx.input(|i| i.time) - time
                <= options.max_double_click_delay * if triple { 2. } else { 1. }
                && pos.distance(pointer) <= options.max_click_dist
                && *at <= text.chars().count()
        });
    let word = if triple {
        let Some((_, _, at)) = previous else {
            return;
        }; // Normally handled by egui.
        let byte = text.byte_index_from_char_index(at);
        let left = text[..byte].rsplit('\n').next().unwrap_or_default();
        let right = text[byte..].split('\n').next().unwrap_or_default();
        CCursorRange::two(
            CCursor::new(at - left.chars().count()),
            CCursor::new(at + right.chars().count()),
        )
    } else {
        let at = previous.map_or_else(
            || {
                out.galley
                    .cursor_from_pos(pointer - out.galley_pos)
                    .ccursor
                    .index
            },
            |(_, _, at)| at,
        );
        word_at(text, at)
    };
    if out.state.cursor.char_range() != Some(word) {
        out.state.cursor.set_char_range(Some(word));
        out.cursor_range = out.state.cursor.range(&out.galley);
        out.state.clone().store(ctx, out.response.id);
        // Replace the selection egui has already painted on this pass.
        ctx.request_discard("Unicode word selection");
    }
}

// An indent applies to the whole list item or the touched lines. A range
// ending at column zero does not include the following line.
fn block_indent(
    text: &mut String,
    cursor: &mut CCursorRange,
    list: Option<usize>,
    outdent: bool,
) -> bool {
    let [lo, hi] = cursor.sorted();
    let first = text.byte_index_from_char_index(lo.index);
    let last = text.byte_index_from_char_index(hi.index);
    let start = text[..first].rfind('\n').map_or(0, |i| i + 1);
    let end = if first < last && text[..last].ends_with('\n') {
        last
    } else {
        text[last..].find('\n').map_or(text.len(), |n| last + n + 1)
    };
    let indent = list.map_or_else(|| "\t".to_owned(), |n| " ".repeat(n));
    let mut replacement = String::new();
    let mut position = text[..start].chars().count();
    let mut adjusted = *cursor;
    for line in text[start..end].split_inclusive('\n') {
        let remove = if !outdent {
            0
        } else if line.starts_with('\t') {
            1
        } else {
            line.bytes()
                .take(list.unwrap_or(4))
                .take_while(|b| *b == b' ')
                .count()
        };
        let add = if outdent { "" } else { &indent };
        replacement.push_str(add);
        replacement.push_str(&line[remove..]);
        for (old, new) in [
            (cursor.primary, &mut adjusted.primary),
            (cursor.secondary, &mut adjusted.secondary),
        ] {
            if old.index >= position {
                new.index += add.len();
                new.index -= remove.min(old.index - position);
            }
        }
        position += line.chars().count();
    }
    if replacement == text[start..end] {
        return false;
    }
    text.replace_range(start..end, &replacement);
    *cursor = adjusted;
    true
}

pub(super) fn tab(ctx: &Context, id: Id, text: &mut String, markdown: bool) -> bool {
    if !ctx.input(|i| i.key_pressed(Key::Tab)) || !ctx.memory(|m| m.has_focus(id)) {
        return false;
    }
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let mut cursor = state
        .cursor
        .char_range()
        .unwrap_or_else(|| CCursorRange::one(CCursor::new(text.chars().count())));
    let list = if markdown {
        let first = text.byte_index_from_char_index(cursor.sorted()[0].index);
        let start = text[..first].rfind('\n').map_or(0, |i| i + 1);
        lists::indent_width(text, start)
    } else {
        None
    };
    let block = list.is_some() || cursor.primary.index != cursor.secondary.index;
    let actions = ctx.input_mut(|i| {
        let mut actions = Vec::new();
        let mut prior_edit = false;
        i.events.retain(|event| match event {
            Event::Key {
                key: Key::Tab,
                pressed: true,
                modifiers,
                ..
            } => {
                // Unhandled shortcuts such as Ctrl+Tab must never insert text.
                if !modifiers.is_none() && *modifiers != Modifiers::SHIFT {
                    return false;
                }
                // TextEdit handles a literal tab natively. Preserve event order
                // if another key already moved the cursor in the same frame.
                if prior_edit || (!block && !modifiers.shift) {
                    return true;
                }
                actions.push(modifiers.shift);
                false
            }
            Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Cut => {
                prior_edit = true;
                true
            }
            _ => true,
        });
        actions
    });
    if actions.is_empty() {
        return false;
    }
    let mut undo = state.undoer();
    undo.add_undo(&(cursor, text.clone()));
    let mut changed = false;
    for outdent in actions {
        changed |= block_indent(text, &mut cursor, list, outdent);
    }
    if changed {
        state.set_undoer(undo);
        state.cursor.set_char_range(Some(cursor));
        state.store(ctx, id);
        ctx.request_repaint();
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frame, press};
    use super::*;

    fn start(text: &mut String) -> Context {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, text, true, vec![]);
        ctx
    }

    fn cursor(ctx: &Context) -> CCursorRange {
        TextEdit::load_state(ctx, Id::new("field"))
            .unwrap()
            .cursor
            .char_range()
            .unwrap()
    }

    fn select(ctx: &Context, cursor: CCursorRange) {
        let id = Id::new("field");
        let mut state = TextEdit::load_state(ctx, id).unwrap();
        state.cursor.set_char_range(Some(cursor));
        state.store(ctx, id);
    }

    fn rendered<'a>(out: &'a FullOutput, text: &str) -> (Pos2, &'a Galley) {
        out.shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(label) if label.galley.text() == text => {
                    Some((label.pos, &*label.galley))
                }
                _ => None,
            })
            .unwrap()
    }

    fn modified(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            modifiers,
            pressed: true,
            physical_key: None,
            repeat: false,
        }
    }

    #[test]
    fn double_click_selects_cyrillic_word_and_triple_click_selects_line() {
        let mut text = "верх\nчто за слово здесь?\nниз".to_owned();
        let ctx = start(&mut text);
        let out = frame(&ctx, &mut text, true, vec![]);
        let (pos, galley) = rendered(&out, &text);
        let pos = pos + galley.rows[1].glyphs[9].logical_rect().center().to_vec2();
        for expected in ["", "слово", "что за слово здесь?"] {
            for pressed in [true, false] {
                let click = Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                frame(&ctx, &mut text, true, vec![Event::PointerMoved(pos), click]);
            }
            let [start, end] = cursor(&ctx).sorted();
            assert_eq!(text.char_range(start.index..end.index), expected);
        }
    }

    #[test]
    fn backspace_keeps_the_active_heading_in_place_on_the_deletion_frame() {
        let mut text = "## Заголовок\nследующая строка".to_owned();
        let ctx = start(&mut text);
        select(
            &ctx,
            CCursorRange::one(CCursor::new("## Заголовок".chars().count())),
        );
        let out = frame(&ctx, &mut text, true, vec![]);
        let (_, galley) = rendered(&out, &text);
        let before = galley.rows[0].glyphs[3].pos;
        for _ in 0..7 {
            for events in [vec![press(Key::Backspace)], vec![]] {
                let out = frame(&ctx, &mut text, true, events);
                let (_, galley) = rendered(&out, &text);
                assert_eq!(galley.rows[0].glyphs[3].pos, before);
                assert_eq!(galley.job.sections[0].format.color, palette(&ctx).muted);
            }
        }
        assert_eq!(text, "## За\nследующая строка");
    }

    #[test]
    fn plain_tab_inserts_at_caret_keeps_focus_and_undo() {
        let mut text = "я🙂я".to_owned();
        let ctx = start(&mut text);
        select(&ctx, CCursorRange::one(CCursor::new(2)));
        frame(&ctx, &mut text, true, vec![press(Key::Tab)]);
        assert_eq!(text, "я🙂\tя");
        assert_eq!(cursor(&ctx).primary.index, 3);
        assert!(ctx.memory(|m| m.has_focus(Id::new("field"))));
        frame(
            &ctx,
            &mut text,
            true,
            vec![modified(Key::Z, Modifiers::COMMAND)],
        );
        assert_eq!(text, "я🙂я");
    }

    #[test]
    fn tab_preserves_event_order_and_leaves_code_and_shortcuts_alone() {
        let mut text = "~~~\n- комментарий".to_owned();
        let ctx = start(&mut text);
        frame(&ctx, &mut text, true, vec![press(Key::Tab)]);
        assert_eq!(text, "~~~\n- комментарий\t");
        frame(
            &ctx,
            &mut text,
            true,
            vec![
                Event::Text("а".into()),
                press(Key::Tab),
                Event::Text("б".into()),
            ],
        );
        assert_eq!(text, "~~~\n- комментарий\tа\tб");
        frame(
            &ctx,
            &mut text,
            true,
            vec![modified(Key::Tab, Modifiers::CTRL)],
        );
        assert_eq!(text, "~~~\n- комментарий\tа\tб");
    }

    #[test]
    fn tab_indents_a_checklist_and_enter_continues_at_the_same_depth() {
        let mut text = "- родитель\n- [x] ребёнок".to_owned();
        let ctx = start(&mut text);
        frame(&ctx, &mut text, true, vec![press(Key::Tab)]);
        assert_eq!(text, "- родитель\n  - [x] ребёнок");
        assert_eq!(cursor(&ctx).primary.index, text.chars().count());
        frame(&ctx, &mut text, true, vec![press(Key::Enter)]);
        assert_eq!(text, "- родитель\n  - [x] ребёнок\n  - [ ] ");
        frame(
            &ctx,
            &mut text,
            true,
            vec![modified(Key::Tab, Modifiers::SHIFT)],
        );
        assert_eq!(text, "- родитель\n  - [x] ребёнок\n- [ ] ");
        frame(&ctx, &mut text, true, vec![Event::Text("ещё".into())]);
        assert!(text.ends_with("\n- [ ] ещё"));
    }

    #[test]
    fn tab_and_shift_tab_restore_backward_selection_and_exclude_final_line() {
        let mut text = "верх\n1. раз\n2. два\n3. три".to_owned();
        let ctx = start(&mut text);
        let start = CCursor::new(5);
        let end = CCursor::new(19);
        let original = CCursorRange {
            primary: start,
            secondary: end,
        };
        select(&ctx, original);
        frame(&ctx, &mut text, true, vec![press(Key::Tab)]);
        assert_eq!(text, "верх\n   1. раз\n   2. два\n3. три");
        assert_eq!(cursor(&ctx).primary.index, start.index + 3);
        assert_eq!(cursor(&ctx).secondary.index, end.index + 6);
        frame(
            &ctx,
            &mut text,
            true,
            vec![modified(Key::Tab, Modifiers::SHIFT)],
        );
        assert_eq!(text, "верх\n1. раз\n2. два\n3. три");
        assert_eq!(cursor(&ctx).primary.index, start.index);
        assert_eq!(cursor(&ctx).secondary.index, end.index);
    }
}
