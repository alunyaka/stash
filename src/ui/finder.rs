//! Global search owns its own query and selection. Showing or dismissing it
//! must not disturb the library, a pending edit, or the quick note.
use super::*;
use crate::store::{Entry, Store};

const WIDTH: f32 = 620.;
const BAR: f32 = 72.;
const ROW: f32 = 58.;
const VISIBLE_ROWS: usize = 5;
const LIMIT: usize = 24;

#[derive(Default)]
pub struct Finder {
    visible: bool,
    activate: bool,
    query: String,
    dirty: bool,
    tags: Vec<(String, usize)>,
    results: Vec<Entry>,
    selected: usize,
    error: Option<String>,
    #[cfg(windows)]
    native: Option<crate::desktop::QuickWindow>,
}

impl Finder {
    #[cfg(windows)]
    pub fn open(&mut self) {
        if self.visible {
            if let Some(window) = &mut self.native {
                window.prepare();
            }
            self.activate = true;
            return;
        }
        let mut window = crate::desktop::QuickWindow::search();
        window.prepare();
        self.native = Some(window);
        self.visible = true;
        self.activate = true;
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn dismiss(&mut self, ctx: &Context) {
        if !self.visible {
            return;
        }
        #[cfg(windows)]
        if let Some(mut window) = self.native.take() {
            window.close();
        }
        *self = Self::default();
        text_edit::TextEditState::default().store(ctx, Id::new("finder-input"));
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    pub fn invalidate(&mut self) {
        self.dirty = self.visible;
    }

    fn len(&self) -> usize {
        self.results.len() + self.tags.len()
    }

    fn height(&self) -> f32 {
        if self.query.trim().is_empty() {
            BAR
        } else if self.len() == 0 || self.error.is_some() {
            BAR + 54.
        } else {
            BAR + ROW * self.len().min(VISIBLE_ROWS) as f32 + 48.
        }
    }

    fn update_results(&mut self, db: &Store, catalog: &[(String, usize)]) {
        self.dirty = false;
        self.error = None;
        self.results.clear();
        self.tags.clear();
        self.selected = 0;
        if self.query.trim().is_empty() {
            return;
        }
        let last = self.query.rsplit(char::is_whitespace).next().unwrap_or("");
        if let Some(prefix) = last.strip_prefix('#') {
            let prefix = prefix.to_lowercase();
            let exact = catalog.iter().any(|(tag, _)| tag.to_lowercase() == prefix);
            if !exact {
                self.tags = catalog
                    .iter()
                    .filter(|(name, _)| name.to_lowercase().starts_with(&prefix))
                    .cloned()
                    .collect();
                return;
            }
        }
        match db.search_tags(&self.query, false, LIMIT, true) {
            Ok(notes) => self.results = notes,
            Err(e) => self.error = Some(format!("Ошибка поиска. {e}")),
        }
    }

    fn step(&mut self, delta: isize) {
        if self.len() > 0 {
            self.selected =
                (self.selected as isize + delta).rem_euclid(self.len() as isize) as usize;
        }
    }

    fn complete(&mut self, ctx: &Context) {
        if let (Some((tag, _)), Some(start)) = (self.tags.get(self.selected), self.query.rfind('#'))
        {
            self.query.replace_range(start + 1.., tag);
            self.query.push(' ');
            let id = Id::new("finder-input");
            let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(text::CCursorRange::one(text::CCursor::new(
                    self.query.chars().count(),
                ))));
            state.store(ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            self.dirty = true;
            ctx.request_repaint();
        }
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        db: &Store,
        tags: &[(String, usize)],
        thumbs: &mut Thumbnails,
        blocked: bool,
    ) -> Option<(String, i64)> {
        let builder = ViewportBuilder::default()
            .with_title("Stash — Поиск")
            .with_taskbar(false)
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_always_on_top()
            .with_drag_and_drop(false)
            .with_inner_size([WIDTH, self.height()]);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("finder"), builder, |ctx, _| {
            self.draw(ctx, db, tags, thumbs, blocked)
        })
    }

    fn draw(
        &mut self,
        ctx: &Context,
        db: &Store,
        tags: &[(String, usize)],
        thumbs: &mut Thumbnails,
        blocked: bool,
    ) -> Option<(String, i64)> {
        if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
            self.dismiss(ctx);
            return None;
        }
        let id = Id::new("finder-input");
        if std::mem::take(&mut self.activate) {
            #[cfg(windows)]
            if let Some(native) = &mut self.native {
                native.activate();
            }
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.memory_mut(|m| m.request_focus(id));
        }
        let colors = palette(ctx);
        let (up, down, enter, copy, tab) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::CTRL, Key::Enter),
                !self.tags.is_empty() && i.consume_key(Modifiers::NONE, Key::Tab),
            )
        });
        let mut close = false;
        let mut choose = enter || copy || tab;
        let old_height = self.height();
        CentralPanel::default()
            .frame(popup_frame(ctx, colors))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(12., 0.);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), BAR - 26.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(icon::MAGNIFYING_GLASS)
                                .size(27.)
                                .color(colors.accent),
                        );
                        let input = ui.add_sized(
                            [ui.available_width() - 62., 37.],
                            TextEdit::singleline(&mut self.query)
                                .id(id)
                                .font(FontId::proportional(21.))
                                .hint_text("Поиск по записям, файлам и #тегам")
                                .frame(false),
                        );
                        input.request_focus();
                        self.dirty |= input.changed();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close = keycap(ui, "Esc").clicked();
                        });
                    },
                );
                let scroll = self.dirty || up || down;
                if self.dirty {
                    self.update_results(db, tags);
                }
                if up || down {
                    self.step(if up { -1 } else { 1 });
                }
                if self.query.trim().is_empty() {
                    return;
                }
                ui.separator();
                if self.len() == 0 || self.error.is_some() {
                    let error = self.error.as_deref();
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 44.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(error.unwrap_or("Ничего не найдено")).color(
                                        if error.is_some() {
                                            colors.red
                                        } else {
                                            colors.muted
                                        },
                                    ),
                                )
                                .truncate(),
                            );
                        },
                    );
                    return;
                }
                ScrollArea::vertical()
                    .id_salt("finder-results")
                    .max_height(VISIBLE_ROWS as f32 * ROW)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for i in 0..self.len() {
                            let (area, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), ROW),
                                Sense::click(),
                            );
                            let response = response.on_hover_cursor(CursorIcon::PointingHand);
                            let selected = self.selected == i;
                            if scroll && selected {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                self.selected = i;
                                choose = true;
                            }
                            if !ui.is_rect_visible(area) {
                                continue;
                            }
                            if selected || response.hovered() {
                                ui.painter().rect_filled(
                                    area.shrink2(vec2(0., 1.)),
                                    10,
                                    if selected && response.hovered() {
                                        theme::mix(colors.selected, colors.accent, 12)
                                    } else if selected {
                                        colors.selected
                                    } else {
                                        theme::mix(colors.panel, colors.ink, 8)
                                    },
                                );
                            }
                            self.row(ui, area, i, thumbs, colors);
                        }
                    });
                ui.separator();
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 38.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            small(format!("{} {}   Выбрать", icon::ARROW_UP, icon::ARROW_DOWN))
                                .color(colors.muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if self.tags.is_empty() {
                                ui.label(small("Enter   Открыть").color(colors.muted));
                                ui.label(small("Ctrl + Enter   Скопировать").color(colors.muted));
                            } else {
                                ui.label(small("Tab   Подставить тег").color(colors.muted));
                            }
                        });
                    },
                );
            });
        if close {
            self.dismiss(ctx);
        } else if choose {
            if !self.tags.is_empty() {
                self.complete(ctx);
            } else if let Some(entry) = self.results.get(self.selected) {
                if copy {
                    match crate::app::copy_entry(ctx, entry) {
                        Ok(_) => self.dismiss(ctx),
                        Err(e) => self.error = Some(e.into()),
                    }
                } else if blocked {
                    self.error = Some("Сначала завершите правки в библиотеке Stash".to_owned());
                } else {
                    let result = (self.query.trim().to_owned(), entry.id);
                    self.dismiss(ctx);
                    return Some(result);
                }
            }
        }
        if self.visible && old_height != self.height() {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, self.height())));
            ctx.request_repaint();
        }
        None
    }

    fn row(&self, ui: &Ui, area: Rect, i: usize, thumbs: &mut Thumbnails, colors: Palette) {
        let p = ui.painter();
        let center = area.left_center() + vec2(29., 0.);
        let badge = Rect::from_center_size(center, vec2(36., 36.));
        let mut starred = false;
        let mut image = None;
        let (glyph, title, subtitle) = if let Some((tag, count)) = self.tags.get(i) {
            (
                icon::HASH,
                format!("#{tag}"),
                format!("Записей с тегом — {count}"),
            )
        } else {
            let entry = &self.results[i];
            starred = entry.starred;
            let photo = entry.files.iter().find(|file| editor::is_image(&file.name));
            image = photo.and_then(|f| thumbs.texture(ui.ctx(), &f.path));
            let (mut title, _) = markdown::entry_summary(entry);
            if title.is_empty() {
                title = entry
                    .files
                    .first()
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| "Запись".to_owned());
            }
            let mut meta = list::date(entry.created_at);
            if !entry.files.is_empty() {
                meta += &format!("    {} {}", icon::PAPERCLIP, entry.files.len());
            }
            for tag in entry.tags.iter().take(4) {
                meta += &format!("    #{tag}");
            }
            (
                if entry.files.is_empty() {
                    icon::NOTE
                } else {
                    icon::FILE_TEXT
                },
                title,
                meta,
            )
        };
        if let Some(texture) = image {
            let size = texture.size_vec2();
            let scale = (badge.width() / size.x).min(badge.height() / size.y);
            Image::new(&texture)
                .corner_radius(6)
                .paint_at(ui, Rect::from_center_size(center, size * scale));
        } else {
            p.rect_filled(
                badge,
                9,
                if self.selected == i {
                    colors.panel
                } else {
                    colors.tint
                },
            );
            let mark = self
                .tags
                .get(i)
                .and_then(|(tag, _)| tag_icons::get(ui.ctx(), tag));
            mark.unwrap_or(tag_icons::Mark::Glyph(glyph))
                .paint(ui, center, 21., colors.accent);
        }
        let text = |dy: f32, content: &str, font, color| {
            let start = area.left_center() + vec2(60., dy);
            let line = Rect::from_min_size(start, vec2(area.width() - 100., 20.));
            list::line(p, line, content, font, color);
        };
        text(-21., &title, bold_font(16.), colors.ink);
        text(1., &subtitle, FontId::proportional(13.), colors.muted);
        if starred {
            p.text(
                area.right_center() - vec2(22., 0.),
                Align2::CENTER_CENTER,
                "★",
                FontId::proportional(17.),
                colors.gold,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Draft;

    #[test]
    fn empty_finder_is_private_and_tag_completion_preserves_the_query() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let id = db
            .insert(&Draft {
                body: "Протокол совещания #Отдел/ИТ".into(),
                ..Draft::default()
            })
            .unwrap();
        let tags = db.catalog().unwrap().tags;
        let ctx = Context::default();
        let mut finder = Finder {
            visible: true,
            ..Default::default()
        };
        finder.update_results(&db, &tags);
        assert_eq!(finder.len(), 0);
        assert_eq!(finder.height(), BAR);
        finder.query = "совещ #от".into();
        finder.update_results(&db, &tags);
        assert_eq!(finder.tags, tags);
        assert_eq!(finder.tags[0].0, "Отдел");
        finder.step(1);
        finder.complete(&ctx);
        assert_eq!(finder.query, "совещ #Отдел/ИТ ");
        finder.update_results(&db, &tags);
        assert_eq!(finder.results[0].id, id);
        finder.dismiss(&ctx);
        assert!(!finder.visible() && finder.query.is_empty() && finder.len() == 0);
    }

    #[test]
    fn keyboard_picks_result_by_id_and_copy_leaves_library_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        for n in 1..=8 {
            db.insert(&Draft {
                body: format!("Задача {n}"),
                ..Draft::default()
            })
            .unwrap();
        }
        let ctx = Context::default();
        setup(&ctx);
        let mut finder = Finder {
            visible: true,
            dirty: true,
            query: "зад".into(),
            ..Default::default()
        };
        let mut thumbs = Thumbnails::default();
        let mut key = |finder: &mut Finder, key, modifiers, blocked| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 410.))),
                events: [true, false]
                    .into_iter()
                    .map(|pressed| Event::Key {
                        key,
                        pressed,
                        modifiers,
                        repeat: false,
                        physical_key: Some(key),
                    })
                    .collect(),
                modifiers,
                ..Default::default()
            };
            let mut chosen = None;
            let output = ctx.run(input, |ctx| {
                chosen = finder.draw(ctx, &db, &[], &mut thumbs, blocked);
            });
            (chosen, output)
        };
        key(&mut finder, Key::ArrowUp, Modifiers::NONE, false);
        assert_eq!(finder.selected, 7);
        assert_eq!(finder.height(), 410.);
        let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, false);
        assert_eq!(result, Some(("зад".to_owned(), 1)));
        assert!(!finder.visible());
        finder.visible = true;
        finder.query = "задача".to_owned();
        finder.invalidate();
        let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, true);
        assert!(result.is_none() && finder.visible() && finder.error.is_some());
        let (result, copied) = key(&mut finder, Key::Enter, Modifiers::CTRL, true);
        assert!(!finder.visible() && result.is_none());
        assert!(copied
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if text == "Задача 8")));
    }
}
