//! A type label belongs to the draft, never to the code or checkbox title.
use super::*;
use eframe::egui::text::{CCursor, CCursorRange};
use stash::{snippets, tags};

#[derive(Default)]
pub(super) struct Picker {
    query: String,
    cursor: usize,
    focus: bool,
}

// Remember the token until the next character disambiguates a path
// (#snippets/python/tools) or a longer label (#tasks-work).
pub(super) struct TypedTag {
    removed: String,
    previous: String,
    disabled: bool,
}

fn system(tag: &str) -> bool {
    tasks::builtin(tag) || tags::task_child(tag).is_some() || snippets::is_snippet(tag)
}

// Don't eat "#snippets" on the way to "/python", or "js" on the way to "json".
fn prefix(tag: &str) -> bool {
    let tag = tag.to_ascii_lowercase();
    snippets::is_snippet(&tag)
        && snippets::SYNTAXES.iter().any(|(key, _)| {
            let path = snippets::path(key);
            path.len() > tag.len() && path.starts_with(&tag)
        })
}

pub(super) fn caret(ctx: &Context, id: Id, index: usize) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(index))));
    state.store(ctx, id);
}

impl QuickDraft {
    pub(super) fn tabs(&mut self, ui: &mut Ui, id: Id, slot: bool) -> bool {
        let c = palette(ui.ctx());
        let task = self.is_task(slot);
        let snippet = self.snippet().is_some();
        let mut clicked = false;
        for (key, title, mark, active) in [
            ("", "Заметка", icon::NOTE, !task && !snippet),
            (tasks::ROOT, "Задача", icon::CHECK_CIRCLE, task),
            (snippets::ROOT, "Сниппет", icon::CODE, snippet),
        ] {
            let font = if active {
                bold_font(14.)
            } else {
                FontId::proportional(14.)
            };
            let ink = if active { c.accent } else { c.muted };
            let width = ui
                .painter()
                .layout_no_wrap(title.into(), font.clone(), ink)
                .size()
                .x;
            let (rect, r) = ui.allocate_exact_size(vec2(width + 44., 32.), Sense::click());
            let r = r.on_hover_cursor(CursorIcon::PointingHand);
            r.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), active, title)
            });
            let hot = r.hovered() || r.has_focus();
            if active || hot {
                ui.painter()
                    .rect_filled(rect, 8, if active { c.selected } else { c.hover });
            }
            let color = if hot && !active { c.ink } else { ink };
            glyph(
                ui.painter(),
                rect.left_center() + vec2(17., 0.),
                mark,
                17.,
                color,
            );
            let mut line = rect;
            line.min.x += 32.;
            list::line(ui.painter(), line, title, font, color);
            if r.clicked() && (!active || key.is_empty()) {
                self.set_system(ui.ctx(), id, key);
                clicked = true;
            }
        }
        clicked
    }

    pub(super) fn is_task(&self, slot: bool) -> bool {
        (slot && !self.task_disabled) || parse_tags(&self.tags).iter().any(|t| tasks::builtin(t))
    }

    pub(super) fn snippet(&self) -> Option<note_syntax::Snippet> {
        // Only committed chips set the language. An incomplete path still needs
        // the Markdown editor, its caret and its tag completions.
        note_syntax::snippet("", &self.tags)
    }

    fn set_system(&mut self, ctx: &Context, id: Id, tag: &str) {
        let mut labels = parse_tags(&self.tags);
        let code = snippets::is_snippet(tag);
        if !code && self.snippet().is_some() && !self.draft.snippet_title.is_empty() {
            // A regular entry has no separate title. Keep what was typed visible.
            let title = std::mem::take(&mut self.draft.snippet_title);
            self.draft.body.insert_str(0, &format!("{title}\n"));
            caret(ctx, id, self.draft.body.chars().count());
        }
        labels.retain(|t| !system(t));
        if !tag.is_empty() {
            for item in parse_tags(tag) {
                if !labels
                    .iter()
                    .any(|t| t.to_lowercase() == item.to_lowercase())
                {
                    labels.push(item);
                }
            }
            // In the other two editors files are cards, never Markdown URLs.
            unplace(ctx, id, &mut self.draft, &mut self.padding);
        }
        self.tags = labels.join(" ");
        self.task_disabled = !labels.iter().any(|t| tasks::builtin(t));
        self.error = None;
        self.after_tag = None;
        suggest::dismiss_suggestions(ctx);
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }

    pub(super) fn extract_system(&mut self, ctx: &Context, id: Id, finish: bool) {
        let body = &mut self.draft.body;
        if !body.contains('#') {
            return;
        }
        let cursor = TextEdit::load_state(ctx, id)
            .and_then(|s| s.cursor.char_range())
            .map_or_else(|| body.chars().count(), |c| c.primary.index);
        let byte = body.byte_index_from_char_index(cursor);
        let Some(range) = tags::occurrences(body).find(|span| {
            let tag = &body[span.clone()];
            if !system(tag) || body[span.end..].starts_with(['/', '-']) {
                return false;
            }
            // A child may still be under construction. Keep tag chains and
            // aliases intact until accepted, delimited or explicitly saved.
            finish
                || span.end != byte
                || (!prefix(tag) && tags::builtin(tag))
                || (tags::task_child(tag).is_some()
                    && ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Paste(_)))))
        }) else {
            return;
        };
        let raw = &body[range.clone()];
        let tag = if tags::builtin(raw) {
            raw.to_ascii_lowercase()
        } else {
            raw.to_owned()
        };
        let mut start = range.start - 1;
        let mut end = range.end;
        let before = &body[..start];
        let after = &body[end..];
        if before.is_empty() && after.starts_with("\r\n") {
            end += 2;
        } else if before.is_empty() && after.starts_with('\n')
            || after.starts_with(' ')
                && (before.is_empty() || before.ends_with(char::is_whitespace))
        {
            end += 1;
        } else if before.ends_with('\n') && after.is_empty() {
            start -= if before.ends_with("\r\n") { 2 } else { 1 };
        } else if before
            .strip_suffix(' ')
            .is_some_and(|s| !s.is_empty() && !s.ends_with(char::is_whitespace))
        {
            start -= 1;
        }
        let next = if byte >= end {
            byte - (end - start)
        } else {
            byte.min(start)
        };
        let pending = (end == body.len() && range.end == byte && !finish).then(|| TypedTag {
            removed: body[start..end].to_owned(),
            previous: self.tags.clone(),
            disabled: self.task_disabled,
        });
        body.replace_range(start..end, "");
        let pos = body[..next].chars().count();
        caret(ctx, id, pos);
        self.set_system(ctx, id, &tag);
        self.after_tag = pending;
    }

    pub(super) fn continue_tag(&mut self, ctx: &Context, id: Id) {
        if self.after_tag.is_none() {
            return;
        }
        if !ctx.memory(|m| m.has_focus(id)) {
            self.after_tag = None;
            return;
        }
        let mut task_path = false;
        let extend = ctx.input_mut(|input| {
            for (i, event) in input.events.iter().enumerate() {
                match event {
                    Event::Text(s) => {
                        if s == " " && self.draft.body.is_empty() {
                            input.events.remove(i);
                            return Some(false);
                        }
                        task_path = !self.task_disabled && s.starts_with('/');
                        return Some(s.starts_with(['/', '-', '_']));
                    }
                    Event::Paste(s) => {
                        task_path = !self.task_disabled && s.starts_with('/');
                        return Some(task_path);
                    }
                    Event::PointerButton { pressed: true, .. }
                    | Event::Key {
                        pressed: true,
                        key:
                            Key::ArrowLeft
                            | Key::ArrowRight
                            | Key::Home
                            | Key::End
                            | Key::Enter
                            | Key::Tab
                            | Key::Backspace
                            | Key::Delete,
                        ..
                    } => return Some(false),
                    _ => {}
                }
            }
            None
        });
        if let Some(extend) = extend {
            let Some(previous) = self.after_tag.take().filter(|_| extend) else {
                return;
            };
            // Keep the task editor active until the suffix is complete.
            // Treat #tasks/snippets/x and #tasks/abc exactly as on paste:
            // neither a change of type nor a colour literal.
            if !task_path {
                self.tags = previous.previous;
                self.task_disabled = previous.disabled;
            }
            self.draft.body.push_str(&previous.removed);
            caret(ctx, id, self.draft.body.chars().count());
        }
    }

    pub(super) fn chips(
        &mut self,
        ui: &mut Ui,
        body_id: Id,
        tags_id: Id,
        slot: bool,
        catalog: &[(String, usize)],
    ) {
        let colors = palette(ui.ctx());
        let mut manual = parse_tags(&self.tags);
        let is_task = self.is_task(slot);
        let code = self.snippet().is_some();
        let mut all = manual.clone();
        if !code && self.draft.body.len() <= task_input::MAX_LIVE_BYTES {
            all.extend(tags::inline(&self.draft.body));
        }
        let mut seen = std::collections::HashSet::new();
        all.retain(|t| !system(t) && seen.insert(t.to_lowercase()));
        let own = all.len();
        if is_task {
            all.extend(
                self.link
                    .inherited
                    .iter()
                    .filter(|s| seen.insert(s.to_lowercase()))
                    .cloned(),
            );
        }
        let mut remove = None;
        let available = ui.available_width();
        let mut visible = 0;
        for (i, tag) in all.iter().enumerate() {
            let inherited = i >= own;
            let color = if inherited {
                colors.muted
            } else {
                colors.accent
            };
            let text = format!("#{tag}");
            let font = FontId::proportional(13.);
            let measured = ui
                .painter()
                .layout_no_wrap(text.clone(), font.clone(), color)
                .size()
                .x;
            let width = (measured + 33.).min((available - 87.).max(80.));
            let reserve = if i + 1 < all.len() { 80. } else { 39. };
            if ui.available_width() < width + reserve {
                break;
            }
            let sense = if inherited {
                Sense::hover()
            } else {
                Sense::click()
            };
            let (rect, response) = ui.allocate_exact_size(vec2(width, 26.), sense);
            let fill = if inherited {
                colors.pale
            } else {
                theme::mix(colors.panel, color, if colors.dark { 13 } else { 9 })
            };
            let hover = response.hovered() || response.has_focus();
            ui.painter().rect_filled(
                rect,
                13,
                if hover {
                    theme::mix(fill, color, 14)
                } else {
                    fill
                },
            );
            let mut line = rect.shrink2(vec2(8., 0.));
            if inherited {
                line.min.x += 15.;
                glyph(
                    ui.painter(),
                    rect.left_center() + vec2(13., 0.),
                    icon::LINK,
                    12.,
                    color,
                );
            } else {
                line.max.x -= 16.;
                glyph(
                    ui.painter(),
                    rect.right_center() - vec2(12., 0.),
                    icon::X,
                    11.,
                    color,
                );
            }
            list::line(ui.painter(), line, &text, font, color);
            if inherited {
                response.on_hover_text(format!("{text} из связанной заметки"));
            } else if response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(format!("Убрать {text}"))
                .clicked()
            {
                remove = Some(tag.clone());
            }
            visible += 1;
        }
        let count = all.len();
        let more = if visible < count {
            Some(compact_button(ui, format!("+{}", count - visible)))
        } else {
            None
        };
        let add = tool(ui, icon::PLUS, "Добавить или изменить теги", colors.muted);
        let popup_id = tags_id.with("choose");
        if add.clicked() || more.is_some_and(|r| r.clicked()) {
            self.picker = Picker {
                focus: true,
                ..Default::default()
            };
            ui.memory_mut(|m| m.toggle_popup(popup_id));
            text_edit::TextEditState::default().store(ui.ctx(), tags_id);
        }
        let choice = popup_above_or_below_widget(
            ui,
            popup_id,
            &add,
            AboveOrBelow::Above,
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                self.picker
                    .show(ui, tags_id, catalog, &all[..own], &all[own..])
            },
        )
        .flatten();
        if let Some(chosen) = choice {
            ui.memory_mut(|m| m.close_popup());
            if system(&chosen) {
                self.set_system(ui.ctx(), body_id, &chosen);
                return;
            }
            if all.iter().any(|s| s.eq_ignore_ascii_case(&chosen)) {
                remove = Some(chosen);
            } else {
                manual.push(chosen);
                self.tags = manual.join(" ");
            }
            ui.memory_mut(|m| m.request_focus(body_id));
            ui.ctx().request_repaint();
        }
        if let Some(tag) = remove {
            manual.retain(|t| !tag.eq_ignore_ascii_case(t));
            self.tags = manual.join(" ");
            if !code {
                self.draft.body = tags::rewrite(&self.draft.body, |t| {
                    tag.eq_ignore_ascii_case(t).then(String::new)
                });
            }
            ui.memory_mut(|m| m.request_focus(body_id));
            ui.ctx().request_repaint();
        }
    }
}

impl Picker {
    fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        catalog: &[(String, usize)],
        active: &[String],
        inherited: &[String],
    ) -> Option<String> {
        ui.set_width(266.);
        ui.spacing_mut().item_spacing.y = 2.;
        let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
        let down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
        let field = ui.add(
            TextEdit::singleline(&mut self.query)
                .id(id)
                .desired_width(f32::INFINITY)
                .hint_text("Найти или добавить #тег"),
        );
        if std::mem::take(&mut self.focus) {
            field.request_focus();
        }
        if field.changed() {
            self.cursor = 0;
        }
        let query = self.query.trim().trim_start_matches('#').to_lowercase();
        let mut items: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |tag: &str| {
            let key = tag.to_lowercase();
            if key.starts_with(&query) && seen.insert(key) {
                items.push(tag.to_owned())
            }
        };
        if !query.is_empty() {
            for name in ["tasks", "snippets/python", "snippets/yara"] {
                push(name)
            }
        }
        for name in active.iter().chain(inherited) {
            push(name)
        }
        for (name, _) in catalog {
            if !query.is_empty() || !system(name) {
                push(name)
            }
        }
        if !query.is_empty() {
            for (lang, _) in snippets::SYNTAXES {
                push(&snippets::path(lang))
            }
        }
        if !query.is_empty() && !query.contains([',', ' ']) && !seen.contains(&query) {
            items.push(query);
        }
        if items.is_empty() {
            return None;
        }
        self.cursor = self
            .cursor
            .saturating_add(usize::from(down))
            .saturating_sub(usize::from(up))
            .min(items.len() - 1);
        let mut selected = None;
        let height = (ui.ctx().screen_rect().height() - 120.).clamp(72., 180.);
        let mut scroll = ScrollArea::vertical()
            .drag_to_scroll(false)
            .max_height(height)
            .id_salt(id);
        if up || down || field.changed() {
            let offset = (self.cursor as f32 * 28. - height / 2.).max(0.);
            scroll = scroll.vertical_scroll_offset(offset);
        }
        scroll.show_rows(ui, 26., items.len(), |ui, range| {
            for i in range {
                let tag = &items[i];
                let label = if tags::task_child(tag).is_some() {
                    format!("#{}", parse_tags(tag).join("  #"))
                } else {
                    format!("#{tag}")
                };
                let marked = active.iter().any(|t| t.eq_ignore_ascii_case(tag));
                let linked = inherited.iter().any(|t| t.eq_ignore_ascii_case(tag));
                let (area, r) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click());
                let c = palette(ui.ctx());
                if i == self.cursor || r.hovered() {
                    ui.painter().rect_filled(area, 5, c.pale);
                }
                let glyph = if tasks::builtin(tag) {
                    icon::CHECK_CIRCLE
                } else if snippets::is_snippet(tag) {
                    icon::CODE
                } else {
                    icon::HASH
                };
                let color = if snippets::is_snippet(tag) {
                    super::super::tasks::priority_color(3, &c)
                } else if tasks::builtin(tag) {
                    c.accent
                } else {
                    c.muted
                };
                tag_icons::get(ui.ctx(), tag)
                    .unwrap_or(tag_icons::Mark::Glyph(glyph))
                    .paint(ui, area.left_center() + vec2(14., 0.), 16., color);
                list::line(
                    ui.painter(),
                    area.shrink2(vec2(30., 0.)),
                    &label,
                    FontId::proportional(14.),
                    c.ink,
                );
                if marked || linked {
                    ui.painter().text(
                        area.right_center() - vec2(14., 0.),
                        Align2::CENTER_CENTER,
                        if linked { icon::LINK } else { icon::CHECK },
                        FontId::proportional(16.),
                        color,
                    );
                }
                if linked {
                    r.on_hover_text("Из связанной заметки");
                } else if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    selected = Some(tag.clone());
                }
            }
        });
        if enter {
            let tag = &items[self.cursor];
            if !inherited.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                selected = Some(tag.clone());
            }
        }
        selected
    }
}

// Discard only the draft's generated links, leaving files in their original
// order. External links and pasted Markdown that happen to look alike stay put.
fn unplace(
    ctx: &Context,
    id: Id,
    draft: &mut Draft,
    padding: &mut std::collections::HashMap<String, (usize, usize)>,
) {
    if draft.inline.is_empty() {
        padding.clear();
        return;
    }
    padding.retain(|key, _| draft.inline.iter().any(|(_, token)| token == key));
    let spans = crate::store::inline_attachments(&draft.body)
        .filter_map(|(bytes, key)| padding.get(key).map(|&spaces| (bytes, spaces)))
        .collect::<Vec<_>>();
    padding.clear();
    draft.inline.clear();
    if spans.is_empty() {
        return;
    }
    let mut cursor = TextEdit::load_state(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .map_or_else(|| draft.body.chars().count(), |r| r.primary.index);
    for (mut span, (before, after)) in spans.into_iter().rev() {
        span.start -= draft.body[..span.start]
            .bytes()
            .rev()
            .take(before)
            .take_while(|&b| b == b'\n')
            .count();
        span.end += draft.body[span.end..]
            .bytes()
            .take(after)
            .take_while(|&b| b == b'\n')
            .count();
        let start = draft.body[..span.start].chars().count();
        cursor -= cursor
            .saturating_sub(start)
            .min(draft.body[span.clone()].chars().count());
        draft.body.replace_range(span, "");
    }
    // Undo must not reinsert an orphaned token into the source editor.
    text_edit::TextEditState::default().store(ctx, id);
    caret(ctx, id, cursor);
}
