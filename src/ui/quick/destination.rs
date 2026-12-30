//! The destination belongs to quick notes only. The choice never changes the
//! draft, and choosing “new” does not pin the note that is about to be saved.
use super::*;
use std::time::Duration;

const NEW: &str = "Новая запись";
const PAGE: usize = 50;

pub(super) struct Destination {
    selected: Option<(i64, String)>,
    remembered: Option<Instant>,
    timeout: Duration,
    picker: Picker,
}

impl Default for Destination {
    fn default() -> Self {
        Self {
            selected: None,
            remembered: None,
            timeout: Duration::from_secs(u64::from(stash::location::DEFAULT_QUICK_MINUTES) * 60),
            picker: Picker::default(),
        }
    }
}

impl Destination {
    pub(super) fn set_minutes(&mut self, minutes: u32) {
        self.timeout = Duration::from_secs(u64::from(minutes) * 60);
        if minutes == 0 {
            self.remembered = None;
        }
    }

    pub(super) fn id(&self) -> Option<i64> {
        self.selected.as_ref().map(|(id, _)| *id)
    }

    pub(super) fn remember(&mut self) {
        self.remembered = self.selected.as_ref().map(|_| Instant::now());
    }

    // Only expire a selection when opening the editor. Let the user finish
    // typing into the note they chose even if it takes longer than the timeout.
    pub(super) fn reopen(&mut self, db: &Store, now: Instant) -> anyhow::Result<()> {
        let Some(id) = self.id() else { return Ok(()) };
        if self
            .remembered
            .is_none_or(|at| now.duration_since(at) >= self.timeout)
        {
            self.selected = None;
        } else {
            let (_, title, _) = db.quick_targets("", Some(id), 1)?.pop().ok_or_else(|| {
                anyhow::anyhow!(
                    "Эта заметка больше недоступна. Выберите другую или создайте новую."
                )
            })?;
            self.selected = Some((id, title));
        }
        self.remembered = self.selected.as_ref().map(|_| now);
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui, db: &Store, compact: bool, colors: Palette) -> bool {
        let title = self
            .selected
            .as_ref()
            .map_or(NEW, |(_, title)| title.as_str());
        let font = FontId::proportional(14.);
        let natural = ui
            .painter()
            .layout_no_wrap(title.to_owned(), font.clone(), colors.ink)
            .size()
            .x;
        let width = (natural + 34.).min(if compact { 150. } else { 335. });
        let (area, button) = ui.allocate_exact_size(vec2(width, 32.), Sense::click());
        if button.hovered() || button.has_focus() {
            ui.painter().rect_filled(area, 8, colors.hover);
        }
        let mut line = area.shrink2(vec2(6., 0.));
        line.max.x -= 20.;
        list::line(
            ui.painter(),
            line,
            title,
            font,
            if self.selected.is_some() {
                colors.accent
            } else {
                colors.muted
            },
        );
        ui.painter().text(
            area.right_center() - vec2(12., 0.),
            Align2::CENTER_CENTER,
            icon::CARET_DOWN,
            FontId::proportional(15.),
            colors.muted,
        );
        let button = button
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("{title}\nВыбрать заметку для дополнения"));
        let popup = popup_id();
        if button.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
            self.picker = Picker::default();
            text_edit::TextEditState::default().store(ui.ctx(), popup.with("search"));
        }
        let selected = self.id();
        let picked = popup_above_or_below_widget(
            ui,
            popup,
            &button,
            AboveOrBelow::Below,
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| self.picker.show(ui, db, selected, colors),
        )
        .flatten();
        if let Some(selection) = picked {
            self.selected = selection;
            self.remember();
            ui.memory_mut(|m| m.close_popup());
            ui.ctx().request_repaint();
            return true;
        }
        false
    }
}

pub(super) fn popup_id() -> Id {
    Id::new("quick-destination")
}

#[derive(Default)]
struct Picker {
    query: String,
    limit: usize,
    rows: Vec<(i64, String, i64)>,
    cursor: usize,
    error: Option<String>,
}

impl Picker {
    fn search(&mut self, db: &Store, limit: usize) {
        self.limit = limit;
        self.error = None;
        match db.quick_targets(&self.query, None, limit + 1) {
            Ok(rows) => self.rows = rows,
            Err(err) => {
                self.rows.clear();
                self.error = Some(err.to_string());
            }
        }
    }

    // None keeps the menu open. Some(None) explicitly selects a new note.
    fn show(
        &mut self,
        ui: &mut Ui,
        db: &Store,
        selected: Option<i64>,
        c: Palette,
    ) -> Option<Option<(i64, String)>> {
        ui.set_width(440.);
        ui.spacing_mut().item_spacing.y = 2.;
        let key = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let (up, down, enter) = (key(Key::ArrowUp), key(Key::ArrowDown), key(Key::Enter));
        let field = Frame::new()
            .fill(c.pale)
            .corner_radius(7)
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .color(c.muted)
                            .size(16.),
                    );
                    ui.add(
                        TextEdit::singleline(&mut self.query)
                            .id(popup_id().with("search"))
                            .frame(false)
                            .hint_text("Найти заметку по тексту или #тегу")
                            .desired_width(ui.available_width()),
                    )
                })
                .inner
            })
            .inner;
        if self.limit == 0 {
            field.request_focus();
        }
        let reset = self.limit == 0 || field.changed();
        if reset {
            self.search(db, PAGE);
            self.cursor = if self.query.trim().is_empty() {
                self.rows
                    .iter()
                    .take(self.limit)
                    .position(|row| Some(row.0) == selected)
                    .map_or(0, |i| i + 1)
            } else {
                usize::from(!self.rows.is_empty())
            };
        }
        if down {
            self.cursor = (self.cursor + 1).min(self.rows.len());
            if self.cursor > self.limit {
                self.search(db, self.limit + PAGE);
                self.cursor = self.cursor.min(self.rows.len());
            }
        } else if up {
            self.cursor = self.cursor.saturating_sub(1);
        }

        let mut picked = None;
        let new = ui
            .scope(|ui| {
                ui.visuals_mut().selection.bg_fill = c.selected;
                ui.visuals_mut().selection.stroke.color = c.accent;
                ui.selectable_label(self.cursor == 0, format!("{}   {NEW}", icon::PLUS))
            })
            .inner
            .on_hover_cursor(CursorIcon::PointingHand);
        if new.clicked() || (enter && self.cursor == 0 && self.query.is_empty()) {
            picked = Some(None);
        }
        if let Some(error) = &self.error {
            ui.colored_label(c.red, error);
        } else if self.rows.is_empty() {
            ui.label(small("Нет подходящих заметок").color(c.muted));
        }
        let mut more = false;
        let mut choose = None;
        let mut scroll = ScrollArea::vertical()
            .id_salt("note-targets")
            .max_height(119.);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.).animated(false);
        }
        scroll.show(ui, |ui| {
            for (index, (_, title, created)) in self.rows.iter().take(self.limit).enumerate() {
                let active = self.cursor == index + 1;
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
                if active && (up || down || reset) {
                    response.scroll_to_me(None);
                }
                let response = response.on_hover_cursor(CursorIcon::PointingHand);
                if response.clicked() || (enter && active) {
                    choose = Some(index);
                }
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if active || response.hovered() {
                    ui.painter()
                        .rect_filled(rect, 6, if active { c.selected } else { c.hover });
                }
                let mut line = rect.shrink2(vec2(7., 0.));
                line.max.x -= 120.;
                list::line(ui.painter(), line, title, FontId::proportional(14.), c.ink);
                ui.painter().text(
                    rect.right_center() - vec2(12., 0.),
                    Align2::RIGHT_CENTER,
                    list::date(*created),
                    FontId::proportional(12.5),
                    c.muted,
                );
            }
            if self.rows.len() > self.limit {
                more = compact_button(ui, "Показать ещё").clicked();
            }
        });
        if let Some(index) = choose {
            let (id, title, _) = &self.rows[index];
            picked = Some(Some((*id, title.clone())));
        } else if more {
            self.search(db, self.limit + PAGE);
            field.request_focus();
        }
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_respects_default_custom_and_disabled_timeouts() {
        let temp = tempfile::tempdir().unwrap();
        let mut db = Store::open(temp.path()).unwrap();
        let id = db
            .insert(&Draft {
                body: "Рабочая".into(),
                ..Draft::default()
            })
            .unwrap();
        let mut choice = Destination::default();
        for (minutes, elapsed, keep) in [
            (None, 29, true),
            (None, 30, false),
            (Some(90), 80, true),
            (Some(2), 3, false),
            (Some(0), 0, false),
        ] {
            if let Some(minutes) = minutes {
                choice.set_minutes(minutes);
            }
            choice.selected = Some((id, "Прежняя".into()));
            let start = Instant::now();
            choice.remembered = Some(start);
            let now = start + Duration::from_secs(elapsed * 60);
            choice.reopen(&db, now).unwrap();
            assert_eq!(choice.id(), keep.then_some(id));
            if keep {
                assert_eq!(choice.selected.as_ref().unwrap().1, "Рабочая");
                assert_eq!(choice.remembered, Some(now));
            }
        }
    }
}
