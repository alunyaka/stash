//! Window chrome shared by the result list and the in-place preview.
use super::*;

fn count(n: usize, tags: bool) -> String {
    let forms = if tags {
        ["тег", "тега", "тегов"]
    } else {
        ["результат", "результата", "результатов"]
    };
    let form = match (n % 100, n % 10) {
        (11..=14, _) => 2,
        (_, 1) => 0,
        (_, 2..=4) => 1,
        _ => 2,
    };
    format!("{n} {}", forms[form])
}

fn tags(ui: &mut Ui, labels: &[String], removable: bool, c: Palette) -> Option<usize> {
    let mut chosen = None;
    for (i, tag) in labels.iter().enumerate() {
        let special = stash::tags::builtin(tag);
        let color = if stash::snippets::is_snippet(tag) {
            tasks::priority_color(3, &c)
        } else if removable || special {
            c.accent
        } else {
            c.muted
        };
        let text = format!("#{tag}");
        let font = if removable {
            bold_font(16.)
        } else {
            FontId::proportional(13.5)
        };
        let measured = ui
            .painter()
            .layout_no_wrap(text.clone(), font.clone(), color)
            .size()
            .x;
        let extra = if removable { 39. } else { 18. };
        let width = (measured + extra).min(213.);
        let (rect, response) = ui.allocate_exact_size(
            vec2(width, if removable { 32. } else { 28. }),
            Sense::click(),
        );
        let fill = if special || removable {
            theme::mix(c.panel, color, if c.dark { 20 } else { 10 })
        } else {
            c.pale
        };
        let hot = response.hovered() || response.has_focus();
        ui.painter().rect_filled(
            rect,
            7,
            if hot {
                theme::mix(fill, color, 14)
            } else {
                fill
            },
        );
        let mut line = rect.shrink2(vec2(9., 0.));
        if removable {
            line.max.x -= 19.;
            ui.painter().text(
                rect.right_center() - vec2(15., 0.),
                Align2::CENTER_CENTER,
                icon::X,
                FontId::proportional(14.),
                color,
            );
        }
        list::line(ui.painter(), line, &text, font, color);
        let hint = if removable {
            format!("Убрать фильтр {text}")
        } else {
            format!("Найти по тегу {text}")
        };
        if response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked()
        {
            chosen = Some(i);
        }
    }
    chosen
}

impl Finder {
    pub(super) fn row_height(&self) -> f32 {
        if self.tags.is_empty() {
            ROW
        } else {
            TAG_ROW
        }
    }

    pub(super) fn height(&self) -> f32 {
        if let Some(form) = &self.form {
            return form.popup_height();
        }
        if self.error.is_some() || !self.empty() && self.len() == 0 {
            return BAR + 116.;
        }
        if self.empty() {
            return BAR;
        }
        if self.preview {
            return BAR + PREVIEW + FOOTER;
        }
        let clipped = self.len().min(VISIBLE_ROWS) as f32;
        (BAR + 2. * GUTTER + clipped * self.row_height() + FOOTER).min(EXPANDED)
    }

    pub(super) fn header(
        &mut self,
        ui: &mut Ui,
        catalog: &[(String, usize)],
        c: Palette,
    ) -> Option<Action> {
        let mut action = None;
        let (_, mut bar) = ui.allocate_space(vec2(ui.available_width(), BAR - 1.));
        bar.min.x += 9.;
        bar.max.x -= 6.;
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(bar)
                .layout(Layout::right_to_left(Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 4.;
        if self.empty() && self.error.is_none() {
            if keycap(&mut right, "Esc")
                .on_hover_text("Закрыть поиск")
                .clicked()
            {
                action = Some(Action::Dismiss);
            }
        } else if tool(&mut right, icon::X, "Очистить поиск", c.muted).clicked() {
            self.filters.clear();
            self.set_text(ui.ctx(), String::new());
        }
        let nav = self.preview || self.len() > VISIBLE_ROWS;
        if self.error.is_none() && self.len() > 0 {
            if nav && self.len() > 1 {
                if tool(&mut right, icon::CARET_DOWN, "Следующий результат", c.muted).clicked()
                {
                    action = Some(Action::Next);
                }
                if tool(&mut right, icon::CARET_UP, "Предыдущий результат", c.muted).clicked()
                {
                    action = Some(Action::Previous);
                }
            }
            right.add_space(5.);
            let label = if nav {
                format!("{} из {}", self.selected + 1, self.len())
            } else {
                count(self.len(), !self.tags.is_empty())
            };
            right.label(small(label).color(c.muted));
        }
        bar.max.x = right.available_rect_before_wrap().right() - 7.;
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(bar)
                .layout(Layout::left_to_right(Align::Center)),
        );
        left.spacing_mut().item_spacing.x = 9.;
        let (r, glass) = left.allocate_exact_size(Vec2::splat(32.), Sense::click());
        left.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            icon::MAGNIFYING_GLASS,
            FontId::proportional(26.),
            c.accent,
        );
        if glass
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Поиск по всей библиотеке · Ctrl+Shift+F")
            .clicked()
        {
            action = Some(Action::Advanced);
        }
        if !self.filters.is_empty() {
            let cap = (left.available_width() - 160.).max(88.);
            let removed = ScrollArea::horizontal()
                .id_salt("finder-filters")
                .max_width(cap)
                .auto_shrink([true, false])
                .stick_to_right(true)
                .show(&mut left, |ui| tags(ui, &self.filters, true, c))
                .inner;
            if let Some(index) = removed {
                self.filters.remove(index);
                self.dirty = true;
            }
        }
        let id = Id::new("finder-input");
        let hint = if self.filters.is_empty() {
            "Поиск по тексту, файлам и #тегам"
        } else {
            "Уточнить поиск"
        };
        let input = left.add_sized(
            [left.available_width(), 38.],
            TextEdit::singleline(&mut self.query)
                .id(id)
                .font(bold_font(23.))
                .text_color(c.ink)
                .hint_text(
                    RichText::new(hint)
                        .font(FontId::proportional(19.))
                        .color(c.muted),
                )
                .vertical_align(Align::Center)
                .frame(false),
        );
        input.request_focus();
        if input.changed() {
            self.take_tags(ui.ctx(), catalog);
            self.dirty = true;
        }
        action
    }

    pub(super) fn footer(&mut self, ui: &mut Ui, c: Palette) -> Option<Action> {
        let mut action = None;
        let (_, bar) = ui.allocate_space(vec2(ui.available_width(), FOOTER - 1.));
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(bar)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let (label, key, width) = if self.preview {
            ("Назад", "Esc", 104.)
        } else if self.tags.is_empty() {
            ("Открыть", "Enter", 130.)
        } else {
            ("Применить", "Enter", 149.)
        };
        let primary = popup_action(&mut right, label, key, width, c);
        if primary.clicked() {
            action = Some(if self.preview {
                Action::Toggle
            } else {
                Action::Open
            });
        }
        if self.tags.is_empty() && !self.preview {
            primary.on_hover_text(
                "Просмотр · Enter или Tab\nКопировать · Ctrl+Enter\nВставить · Shift+Enter",
            );
        }
        if self.preview
            && tool(
                &mut right,
                icon::ARROW_SQUARE_OUT,
                "Открыть в библиотеке · Enter",
                c.muted,
            )
            .clicked()
        {
            action = Some(Action::Open);
        }
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(right.available_rect_before_wrap())
                .layout(Layout::left_to_right(Align::Center)),
        );
        left.spacing_mut().item_spacing.x = 6.;
        if self.preview {
            if let Some(entry) = self.result(self.selected) {
                let picked = ScrollArea::horizontal()
                    .id_salt("finder-preview-tags")
                    .auto_shrink([true, false])
                    .show(&mut left, |ui| tags(ui, &entry.tags, false, c))
                    .inner;
                if let Some(index) = picked {
                    self.filters = vec![entry.tags[index].clone()];
                    self.set_text(ui.ctx(), String::new());
                }
            }
        } else {
            if self.len() > 1 {
                if keycap(&mut left, icon::ARROW_UP).clicked() {
                    action = Some(Action::Previous);
                }
                if keycap(&mut left, icon::ARROW_DOWN).clicked() {
                    action = Some(Action::Next);
                }
                left.label(small("Выбрать").color(c.muted));
                left.add_space(16.);
            }
            if self.tags.is_empty() {
                let key = keycap(&mut left, "#");
                let hint =
                    left.add(Label::new(small("По тегу").color(c.muted)).sense(Sense::click()));
                if key
                    .union(hint)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    self.set_text(
                        ui.ctx(),
                        format!("{} #", self.query.trim_end())
                            .trim_start()
                            .to_owned(),
                    );
                }
            }
        }
        action
    }
}

pub(super) fn divider(ui: &Ui, c: Palette) {
    ui.painter().hline(
        ui.max_rect().x_range().shrink(13.),
        ui.cursor().top(),
        Stroke::new(1_f32, c.line),
    );
}

pub(super) fn empty_state(ui: &mut Ui, c: Palette, error: Option<&str>) {
    ui.vertical_centered(|ui| {
        ui.add_space(15.);
        ui.label(
            RichText::new(icon::MAGNIFYING_GLASS)
                .size(27.)
                .color(c.muted),
        );
        ui.add_space(5.);
        if let Some(message) = error {
            ui.add(Label::new(RichText::new(message).color(c.red)).wrap());
        } else {
            ui.label(bold("Ничего не найдено", 17.));
            ui.add_space(5.);
            ui.label(
                RichText::new("Попробуйте другое слово или тег")
                    .size(14.)
                    .color(c.muted),
            );
        }
    });
}
