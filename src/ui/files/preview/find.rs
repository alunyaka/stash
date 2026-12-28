use super::{
    search::{Ranges, Search, MAX_QUERY},
    *,
};

const TYPING_DELAY: Duration = Duration::from_millis(120);

struct Pinned {
    label: String,
    color: Color32,
    search: Search,
    ranges: Option<Ranges>,
}

const COLORS: [Color32; 4] = [
    Color32::from_rgb(39, 177, 108),
    Color32::from_rgb(225, 83, 106),
    Color32::from_rgb(56, 154, 236),
    Color32::from_rgb(171, 106, 235),
];

#[derive(Default)]
pub(super) struct Find {
    query: String,
    regex: bool,
    filtering: bool,
    before: usize,
    after: usize,
    skip: usize,
    filter: Option<filter::Filter>,
    invalid: Option<String>,
    pinned: Vec<Pinned>,
    changed: Option<Instant>,
    search: Option<Search>,
    selected: u64,
    reveal: bool,
    ranges: Option<Ranges>,
}

fn field_id() -> Id {
    Id::new("file-find")
}

impl Preview {
    pub(crate) fn find(&mut self, ctx: &Context) {
        self.lines.cancel_go_to(ctx);
        let field = self.find.get_or_insert_with(Find::default);
        let id = field_id();
        let mut state = text_edit::TextEditState::default();
        state.cursor.set_char_range(Some(text::CCursorRange::two(
            text::CCursor::new(0),
            text::CCursor::new(field.query.chars().count()),
        )));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }

    pub(crate) fn dismiss_controls(&mut self, ctx: &Context) -> bool {
        self.lines.cancel_go_to(ctx) || self.close_find(ctx)
    }

    pub(super) fn close_find(&mut self, ctx: &Context) -> bool {
        if self.find.take().is_none() {
            return false;
        }
        ctx.memory_mut(|m| m.surrender_focus(field_id()));
        ctx.request_repaint();
        true
    }
}

impl Find {
    fn reset(&mut self, ctx: &Context) {
        self.search = None;
        self.skip = 0;
        self.filter = None;
        self.invalid = None;
        self.ranges = None;
        self.selected = 0;
        self.reveal = true;
        self.changed = (!self.query.is_empty()).then(Instant::now);
        ctx.request_repaint();
    }

    fn tools(&mut self, ui: &mut Ui, c: Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            if tab_button(ui, ".*", self.regex)
                .on_hover_text("Регулярное выражение по строкам. Пустые совпадения пропускаются")
                .clicked()
            {
                self.regex = !self.regex;
                self.reset(ui.ctx());
                ui.memory_mut(|m| m.request_focus(field_id()));
            }
            if tab_button(ui, "Фильтр", self.filtering)
                .on_hover_text("Только найденные строки и контекст вокруг них")
                .clicked()
            {
                self.filtering = !self.filtering;
                self.reset(ui.ctx());
            }
            if self.filtering {
                let before = ui
                    .add(
                        DragValue::new(&mut self.before)
                            .range(0..=100)
                            .prefix("До "),
                    )
                    .on_hover_text("Строк до совпадения")
                    .changed();
                let after = ui
                    .add(
                        DragValue::new(&mut self.after)
                            .range(0..=100)
                            .prefix("После "),
                    )
                    .on_hover_text("Строк после совпадения")
                    .changed();
                if before || after {
                    self.reset(ui.ctx());
                }
                return;
            }
            if let Some(color) = COLORS
                .iter()
                .find(|color| !self.pinned.iter().any(|p| p.color == **color))
            {
                let ready = self.search.as_ref().is_some_and(|s| s.total > 0);
                if ui
                    .add_enabled(
                        ready,
                        Button::new(RichText::new("+ Цвет").color(c.ink))
                            .fill(theme::mix(c.pale, *color, 35)),
                    )
                    .on_hover_text("Оставить подсветку и найти ещё одно выражение")
                    .clicked()
                {
                    let prefix = if self.regex { ".* " } else { "" };
                    self.pinned.push(Pinned {
                        label: format!("{prefix}{}", self.query),
                        color: *color,
                        search: self.search.take().unwrap(),
                        ranges: self.ranges.take(),
                    });
                    self.query.clear();
                    self.reset(ui.ctx());
                    ui.memory_mut(|m| m.request_focus(field_id()));
                }
            }
        });
        if !self.pinned.is_empty() {
            ui.horizontal_wrapped(|ui| {
                self.pinned.retain_mut(|p| {
                    if p.search.poll() {
                        ui.ctx().request_repaint_after(Duration::from_millis(45));
                    }
                    let color = theme::mix(c.pale, p.color, 38);
                    let mut label = p.label.chars().take(17).collect::<String>();
                    if label.len() < p.label.len() {
                        label.push('…');
                    }
                    let status = p
                        .search
                        .error
                        .as_deref()
                        .unwrap_or("Нажмите, чтобы убрать подсветку");
                    !ui.add(
                        Button::new(RichText::new(format!("{label}  ×")).color(c.ink)).fill(color),
                    )
                    .on_hover_text(format!("{}  ·  {}\n{status}", p.label, p.search.total))
                    .clicked()
                });
            });
        }
        let error = self
            .invalid
            .as_ref()
            .or_else(|| self.search.as_ref().and_then(|s| s.error.as_ref()));
        if let Some(message) = error {
            let short = if self.invalid.is_some() {
                "Некорректное выражение"
            } else {
                message
            };
            ui.add(Label::new(small(short).color(c.red)).truncate())
                .on_hover_text(message);
        }
    }

    fn refresh(&mut self, ctx: &Context, file: &Attachment) -> String {
        if let Some(changed) = self.changed {
            if self.query.len() > MAX_QUERY && self.query.chars().nth(MAX_QUERY).is_some() {
                return format!("До {MAX_QUERY} знаков");
            }
            if let Some(wait) = TYPING_DELAY.checked_sub(changed.elapsed()) {
                ctx.request_repaint_after(wait);
                return "Поиск…".into();
            }
            self.changed = None;
            if self.filtering {
                match expressions::compile(&self.query, self.regex) {
                    Ok(regex) => {
                        self.filter = Some(filter::Filter::start(
                            file,
                            regex,
                            self.before,
                            self.after,
                            self.skip,
                        ))
                    }
                    Err(err) => self.invalid = Some(err),
                }
            } else if self.regex {
                match expressions::compile(&self.query, true) {
                    Ok(regex) => self.search = Some(Search::expression(file, regex)),
                    Err(err) => self.invalid = Some(err),
                }
            } else {
                self.search = Some(Search::start(file, &self.query));
            }
        }
        if let Some(filter) = &mut self.filter {
            return filter.refresh(ctx);
        }
        let Some(search) = &mut self.search else {
            return String::new();
        };
        let running = search.poll();
        if running {
            ctx.request_repaint_after(Duration::from_millis(45));
        }
        if search.error.is_some() && search.total == 0 {
            "Ошибка".into()
        } else if search.total > 0 {
            let more = if running { "+" } else { "" };
            format!("{} / {}{more}", self.selected + 1, search.total)
        } else if running {
            "Поиск…".into()
        } else {
            "Не найдено".into()
        }
    }

    // Consume Enter before TextEdit can surrender focus, for repeated jumps.
    pub fn bar(&mut self, ui: &mut Ui, file: &Attachment, c: Palette) -> bool {
        let id = field_id();
        let status = self.refresh(ui.ctx(), file);
        let total = self.search.as_ref().map_or(0, |s| s.total);
        let focused = ui.memory(|m| m.has_focus(id));
        let previous = ui.is_enabled()
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::SHIFT, Key::F3)
                    || (focused && i.consume_key(Modifiers::SHIFT, Key::Enter))
            });
        let next = ui.is_enabled()
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::F3)
                    || (focused && i.consume_key(Modifiers::NONE, Key::Enter))
            });
        let mut close = false;
        Frame::new()
            .fill(c.pale)
            .stroke(Stroke::new(1_f32, if focused { c.accent } else { c.line }))
            .corner_radius(8)
            .inner_margin(Margin::symmetric(7, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    let count_width = ui
                        .painter()
                        .layout_no_wrap(status.clone(), FontId::proportional(13.), c.muted)
                        .size()
                        .x
                        .ceil()
                        + 4.;
                    let width = (ui.available_width() - 78. - count_width).max(78.);
                    let field = ui.add_sized(
                        [width, 22.],
                        TextEdit::singleline(&mut self.query)
                            .id(id)
                            .frame(false)
                            .hint_text("Найти в файле"),
                    );
                    if field.changed() {
                        self.reset(ui.ctx());
                    }
                    let error = self.search.as_ref().and_then(|s| s.error.as_deref());
                    let label =
                        Label::new(RichText::new(&status).size(13.).color(if error.is_some() {
                            c.red
                        } else {
                            c.muted
                        }))
                        .truncate();
                    ui.add_sized([(ui.available_width() - 75.).max(1.), 22.], label)
                        .on_hover_text(error.unwrap_or(&status));
                    ui.add_enabled_ui(total > 0, |ui| {
                        let up =
                            small_tool(ui, icon::CARET_UP, "Предыдущее  (Shift+Enter)", c.muted)
                                .clicked();
                        let down = small_tool(ui, icon::CARET_DOWN, "Следующее  (Enter)", c.muted)
                            .clicked();
                        if total > 0 && !field.changed() && (previous || next || up || down) {
                            let step = if previous || up { total - 1 } else { 1 };
                            self.selected = (self.selected + step) % total;
                            self.reveal = true;
                            field.request_focus();
                            ui.ctx().request_repaint();
                        }
                    });
                    close = small_tool(ui, icon::X, "Закрыть поиск  (Esc)", c.muted).clicked();
                });
            });
        self.tools(ui, c);
        ui.add_space(3.);
        close
    }

    pub fn filtered(&mut self, ui: &mut Ui, index: &mut lines::Index, c: Palette) -> bool {
        let Some(filter) = self.filter.as_mut() else {
            return false;
        };
        match filter.show(ui, c) {
            Some(filter::Jump::Line(n)) => {
                self.filtering = false;
                self.reset(ui.ctx());
                self.reveal = false;
                index.request = Some(n);
            }
            Some(filter::Jump::Previous(base)) => {
                self.reset(ui.ctx());
                self.skip = base;
            }
            None => (),
        }
        true
    }

    pub fn jump(&self, current: u64) -> Option<TextRequest> {
        if !self.reveal {
            return None;
        }
        let offset = self.search.as_ref()?.target(self.selected)?;
        (offset != current).then_some(TextRequest::Next(offset))
    }

    // Draw behind the original syntax galley. Only the visible hit rectangles
    // are painted, even for a one-letter query in a minified file.
    pub fn paint(&mut self, ui: &Ui, offset: u64, galley: &Galley, c: Palette) {
        for pin in &mut self.pinned {
            if pin.ranges.as_ref().is_none_or(|r| r.offset != offset) {
                pin.ranges = pin.search.ranges(offset, galley.text());
            }
            if let Some(ranges) = &pin.ranges {
                paint_ranges(ui, galley, c, ranges, None, pin.color);
            }
        }
        let Some(search) = &self.search else { return };
        if self.ranges.as_ref().is_none_or(|r| r.offset != offset) {
            self.ranges = search.ranges(offset, galley.text());
        }
        let Some(ranges) = &self.ranges else { return };
        let selected = self.selected.checked_sub(ranges.first).map(|i| i as usize);
        let origin = ui.next_widget_position().to_vec2();
        if self.reveal {
            if let Some(hit) = selected.and_then(|i| ranges.hits.get(i)) {
                let cursor = text::CCursor {
                    index: hit.start,
                    prefer_next_row: true,
                };
                let rect = galley.pos_from_ccursor(cursor).translate(origin);
                ui.scroll_to_rect(rect, Some(Align::Center));
                self.reveal = false;
            }
        }

        paint_ranges(ui, galley, c, ranges, selected, c.gold);
    }
}

fn paint_ranges(
    ui: &Ui,
    galley: &Galley,
    c: Palette,
    ranges: &Ranges,
    selected: Option<usize>,
    color: Color32,
) {
    let origin = ui.next_widget_position().to_vec2();
    let clip = ui.clip_rect().translate(-origin);
    let background = theme::mix(c.pale, color, 34);
    let active = theme::mix(c.pale, c.accent, 34);
    let mut start = 0;
    for row in &galley.rows {
        if row.min_y() > clip.bottom() {
            break;
        }
        if row.max_y() >= clip.top() {
            let left = start + row.glyphs.partition_point(|g| g.max_x() < clip.left());
            let right = start + row.glyphs.partition_point(|g| g.pos.x <= clip.right());
            let first = ranges.hits.partition_point(|r| r.end <= left);
            for (i, hit) in ranges.hits.iter().enumerate().skip(first) {
                if hit.start >= right {
                    break;
                }
                let a = row.x_offset(hit.start.saturating_sub(start));
                let b = row.x_offset(hit.end - start);
                let rect = Rect::from_min_max(pos2(a, row.min_y()), pos2(b, row.max_y()))
                    .translate(origin);
                if selected == Some(i) {
                    ui.painter().rect(
                        rect,
                        2,
                        active,
                        Stroke::new(1_f32, c.accent),
                        StrokeKind::Inside,
                    );
                } else {
                    ui.painter().rect_filled(rect, 1, background);
                }
            }
        }
        start += row.char_count_including_newline();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_to_highlight_and_preserves_the_syntax_galley() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("0.log");
        let text = "DEBUG\n".repeat(70) + &"x".repeat(170) + " ERROR error";
        std::fs::write(&path, &text).unwrap();
        let file = Attachment {
            path,
            name: "t.log".into(),
            size: text.len() as u64,
            width_pct: None,
        };
        for mut wrap in [false, true] {
            let ctx = Context::default();
            crate::ui::setup(&ctx);
            let mut preview = Preview::open(&ctx, 0, &file);
            preview.find(&ctx);
            let find = preview.find.as_mut().unwrap();
            find.query = "Error".into();
            find.changed = Some(Instant::now() - TYPING_DELAY);
            find.reveal = true;
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let output = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(306., 360.))),
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            preview.show(
                                ui,
                                &file,
                                &mut wrap,
                                palette(ctx),
                                crate::store::links::Target::File(1, 0),
                            );
                        });
                    },
                );
                let c = palette(&ctx);
                let active = theme::mix(c.pale, c.accent, 34);
                let other = theme::mix(c.pale, c.gold, 34);
                let visible = |color| {
                    output.shapes.iter().any(|s| matches!(&s.shape,
                    Shape::Rect(rect) if rect.fill == color && s.clip_rect.contains(rect.rect.center())
                ))
                };
                if visible(active) && visible(other) {
                    for label in ["1 / 2", icon::CARET_UP, icon::CARET_DOWN, &text] {
                        assert!(output.shapes.iter().any(|s| matches!(&s.shape,
                            Shape::Text(t) if t.galley.text() == label
                                && s.clip_rect.intersects(t.galley.rect.translate(t.pos.to_vec2()))
                        )), "Missing {label}");
                    }
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "highlights missing with wrap={wrap}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
