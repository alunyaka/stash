//! Global search owns its own query and selection. Showing or dismissing it
//! must not disturb the library, a pending edit, or the quick note.
use super::templates::{Destination, Form, Outcome, Prepared};
use super::*;
use crate::store::{Entry, Filter, Store};

const WIDTH: f32 = 620.;
const BAR: f32 = 72.;
const ROW: f32 = 58.;
const VISIBLE_ROWS: usize = 5;
const LIMIT: usize = 24;

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Open,
    Copy,
    Paste,
}

fn enter_action(modifiers: Modifiers) -> Option<Action> {
    if modifiers == Modifiers::NONE {
        Some(Action::Open)
    } else if modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd {
        Some(Action::Copy)
    } else if modifiers == Modifiers::SHIFT {
        Some(Action::Paste)
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FinderChoice {
    Entry(String, i64),
    Search(String),
}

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
    preview: bool,
    form: Option<Form>,
    #[cfg(windows)]
    paste: Option<crate::desktop::PasteRequest>,
    #[cfg(windows)]
    native: Option<crate::desktop::QuickWindow>,
}

impl Finder {
    #[cfg(windows)]
    pub fn open(&mut self) {
        // Reactivation can capture a different foreground paste target.
        self.form = None;
        self.paste = None;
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

    // Preserve the target of copy and paste while OCR indexes old screenshots.
    // A query with no matches can safely show its first result immediately.
    #[cfg(any(windows, test))]
    pub(crate) fn image_indexed(&mut self) {
        if self.visible && self.len() == 0 && !self.query.trim().is_empty() {
            self.invalidate();
        }
    }

    fn len(&self) -> usize {
        self.results.len() + self.tags.len()
    }

    fn height(&self) -> f32 {
        if let Some(form) = &self.form {
            form.popup_height()
        } else if self.query.trim().is_empty() {
            BAR
        } else if self.len() == 0 || self.error.is_some() {
            BAR + 54.
        } else if self.preview {
            BAR + ROW * VISIBLE_ROWS as f32 + 48.
        } else {
            BAR + ROW * self.len().min(VISIBLE_ROWS) as f32 + 48.
        }
    }

    fn update_results(&mut self, db: &Store, catalog: &[(String, usize)]) {
        self.dirty = false;
        self.error = None;
        self.preview = false;
        self.results.clear();
        self.tags.clear();
        self.selected = 0;
        if self.query.trim().is_empty() {
            return;
        }
        let last = crate::store::query_chunks(&self.query).last().unwrap_or("");
        if let Some(prefix) = last
            .strip_prefix('#')
            .filter(|s| !s.ends_with(char::is_whitespace))
        {
            let prefix = prefix.to_lowercase();
            let exact = catalog.iter().any(|(tag, _)| tag.to_lowercase() == prefix);
            if !exact {
                self.tags = catalog
                    .iter()
                    .filter(|(name, count)| *count > 0 && name.to_lowercase().starts_with(&prefix))
                    .cloned()
                    .collect();
                return;
            }
        }
        match db.list_page(&self.query, Filter::All, LIMIT, true, None) {
            Ok(notes) => self.results = notes,
            Err(e) => self.error = Some(format!("Ошибка поиска. {e}")),
        }
    }

    fn load_selection(&mut self, db: &Store) -> bool {
        let Some(row) = self.results.get_mut(self.selected) else {
            return false;
        };
        if let Err(e) = db.load_body(row) {
            self.error = Some(format!("Не удалось открыть запись. {e}"));
            return false;
        }
        true
    }

    fn compact_selection(&mut self) {
        if let Some(row) = self.results.get_mut(self.selected) {
            row.compact_body();
        }
    }

    fn step(&mut self, delta: isize) {
        if self.len() > 1 {
            self.compact_selection();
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

    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        db: &Store,
        tags: &[(String, usize)],
        thumbs: &mut Thumbnails,
        blocked: bool,
    ) -> Option<FinderChoice> {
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
    ) -> Option<FinderChoice> {
        let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if ctx.input(|i| i.viewport().close_requested())
            || (escape && !self.preview && self.form.is_none())
        {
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
        let old_height = self.height();
        if let Some(mut form) = self.form.take() {
            if !escape && !self.dirty {
                let outcome = CentralPanel::default()
                    .frame(popup_frame(ctx, palette(ctx)))
                    .show(ctx, |ui| form.draw(ui))
                    .inner;
                match outcome {
                    Outcome::Wait => self.form = Some(form),
                    Outcome::Cancel => {}
                    Outcome::Submit(value) => self.deliver(ctx, form.destination, Some(value)),
                }
            }
            if self.visible && self.form.is_none() {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, self.height())));
                ctx.memory_mut(|m| m.request_focus(id));
                ctx.request_repaint();
            }
            return None;
        }
        if escape {
            self.preview = false;
        }
        #[cfg(windows)]
        if let Some(request) = self.paste.take() {
            let interrupted = escape
                || self.dirty
                || ctx.input(|i| {
                    i.pointer.any_pressed()
                        || i.events.iter().any(|e| {
                            matches!(
                                e,
                                Event::Key {
                                    pressed: true,
                                    repeat: false,
                                    ..
                                } | Event::WindowFocused(false)
                                    | Event::Text(_)
                                    | Event::Copy
                                    | Event::Cut
                                    | Event::Paste(_)
                            )
                        })
                });
            if !interrupted {
                match request.poll() {
                    Some(Ok(())) => {
                        self.dismiss(ctx);
                        return None;
                    }
                    Some(Err(message)) => self.error = Some(message.into()),
                    None => {
                        self.paste = Some(request);
                        ctx.request_repaint_after(std::time::Duration::from_millis(16));
                    }
                }
            }
        }
        let colors = palette(ctx);
        let (up, down, action, tab) = ctx.input_mut(|i| {
            // egui's loose modifier matching lets plain Enter consume Shift+Enter.
            // Match the exact gesture and ignore held-key repeats for actions.
            let pressed = |key| {
                i.events.iter().find_map(|e| match e {
                    Event::Key {
                        key: actual,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if *actual == key => Some(*modifiers),
                    _ => None,
                })
            };
            let enter = pressed(Key::Enter);
            let tab = pressed(Key::Tab) == Some(Modifiers::NONE);
            if let Some(modifiers) = enter {
                i.consume_key(modifiers, Key::Enter);
            }
            if tab {
                i.consume_key(Modifiers::NONE, Key::Tab);
            }
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                enter.and_then(enter_action),
                tab,
            )
        });
        let mut close = false;
        let mut advanced =
            ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::F));
        let mut choose = action.is_some();
        CentralPanel::default()
            .frame(popup_frame(ctx, colors))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(12., 0.);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), BAR - 26.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        advanced |= tool(
                            ui,
                            icon::MAGNIFYING_GLASS,
                            "Поиск по всей библиотеке · Ctrl+Shift+F",
                            colors.accent,
                        )
                        .clicked();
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
                let scroll = self.dirty || up || down || tab || escape;
                if self.dirty {
                    // A refresh may reorder results. Never paste an unseen match.
                    if action == Some(Action::Paste) {
                        choose = false;
                    }
                    self.update_results(db, tags);
                }
                if !self.results.is_empty() && (up || down || tab || escape) {
                    self.error = None;
                }
                if up || down {
                    self.step(if up { -1 } else { 1 });
                }
                if tab {
                    if !self.tags.is_empty() {
                        choose = true;
                    } else if !self.results.is_empty() && self.error.is_none() {
                        self.preview = !self.preview;
                    }
                }
                if self.query.trim().is_empty() {
                    return;
                }
                if self.preview && self.error.is_none() && !self.load_selection(db) {
                    choose = false;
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
                if self.preview {
                    self.preview_note(ui, thumbs, colors);
                } else {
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
                }
                ui.separator();
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 38.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            small(format!("{} {}", icon::ARROW_UP, icon::ARROW_DOWN))
                                .color(colors.muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if self.tags.is_empty() {
                                ui.label(small("Enter  Открыть").color(colors.muted));
                                #[cfg(windows)]
                                ui.label(small("Shift+Enter  Вставить").color(colors.muted));
                                ui.label(small("Ctrl+Enter  Копировать").color(colors.muted));
                                let action = if self.preview {
                                    "Tab  К списку"
                                } else {
                                    "Tab  Просмотр"
                                };
                                let label = Label::new(small(action).color(colors.accent));
                                if ui
                                    .add(label.sense(Sense::click()))
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.preview = !self.preview;
                                    ctx.request_repaint();
                                }
                            } else {
                                ui.label(small("Tab   Подставить тег").color(colors.muted));
                            }
                        });
                    },
                );
            });
        if close {
            if self.preview {
                self.preview = false;
                ctx.request_repaint();
            } else {
                self.dismiss(ctx);
            }
        } else if advanced {
            if blocked {
                self.error = Some("Сначала завершите правки в библиотеке Stash".to_owned());
            } else {
                let query = self.query.trim().to_owned();
                self.dismiss(ctx);
                return Some(FinderChoice::Search(query));
            }
        } else if choose {
            if !self.tags.is_empty() {
                self.complete(ctx);
            } else if matches!(action, Some(Action::Copy | Action::Paste))
                && !self.load_selection(db)
            {
                // A failed read must never put the truncated list text on the clipboard.
                ctx.request_repaint();
            } else if let Some(entry) = self.results.get(self.selected) {
                if matches!(action, Some(Action::Copy | Action::Paste)) {
                    let destination = if action == Some(Action::Paste) {
                        Destination::Paste
                    } else {
                        Destination::Copy
                    };
                    if entry.template && !entry.body.is_empty() {
                        match Form::prepare(&entry.body, &entry.snippet_title, destination) {
                            Ok(Prepared::Ask(form)) => {
                                self.form = Some(form);
                                ctx.request_repaint();
                            }
                            Ok(Prepared::Ready(text)) => self.deliver(ctx, destination, Some(text)),
                            Err(message) => self.error = Some(message.into()),
                        }
                    } else {
                        self.deliver(ctx, destination, None);
                    }
                } else if blocked {
                    self.error = Some("Сначала завершите правки в библиотеке Stash".to_owned());
                } else {
                    let result = FinderChoice::Entry(self.query.trim().to_owned(), entry.id);
                    self.dismiss(ctx);
                    return Some(result);
                }
            }
        }
        if !self.preview {
            self.compact_selection();
        }
        if self.visible && old_height != self.height() {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, self.height())));
            ctx.request_repaint();
        }
        None
    }

    fn deliver(&mut self, ctx: &Context, destination: Destination, rendered: Option<String>) {
        let Some(entry) = self.results.get(self.selected) else {
            return;
        };
        #[cfg(windows)]
        if destination == Destination::Paste {
            match crate::desktop::PasteRequest::start(entry, self.native.as_ref(), rendered) {
                Ok(request) => {
                    self.paste = Some(request);
                    ctx.request_repaint();
                }
                Err(message) => self.error = Some(message.into()),
            }
            return;
        }
        #[cfg(not(windows))]
        let _ = destination;
        if let Some(text) = rendered {
            ctx.copy_text(text);
        } else if let Err(message) = crate::app::copy_entry(ctx, entry) {
            self.error = Some(message.into());
            return;
        }
        self.dismiss(ctx);
    }

    fn preview_note(&self, ui: &mut Ui, thumbs: &mut Thumbnails, colors: Palette) {
        let Some(entry) = self.results.get(self.selected) else {
            return;
        };
        ScrollArea::vertical()
            .id_salt(("finder-preview", entry.id))
            .max_height(ROW * VISIBLE_ROWS as f32)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    ui.label(small(list::date(entry.created_at)).color(colors.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(small(format!("{} из {}", self.selected + 1, self.len())));
                    });
                });
                note_syntax::heading(ui, &entry.snippet_title);
                if !entry.body.is_empty() {
                    // Empty task handles keep the preview read-only.
                    let end = entry.body.floor_char_boundary(16 * 1024);
                    if let Some(language) = entry.syntax.as_deref() {
                        note_syntax::read(ui, &entry.body[..end], language);
                    } else {
                        markdown::read_only(ui, &entry.body[..end], &[]);
                    }
                    if end < entry.body.len() {
                        ui.label(small("Enter  Открыть запись целиком").color(colors.muted));
                    }
                }
                for file in &entry.files {
                    if editor::is_image(&file.name) && ui.cursor().top() <= ui.clip_rect().bottom()
                    {
                        if let Some(texture) = thumbs.texture(ui.ctx(), &file.path) {
                            ui.add(Image::new(&texture).corner_radius(8));
                        }
                    }
                    let name = small(format!("{}  {}", icon::PAPERCLIP, file.name));
                    ui.add(Label::new(name).truncate())
                        .on_hover_text(file.name.as_str());
                }
                if !entry.tags.is_empty() {
                    ui.label(small(format!("#{}", entry.tags.join("   #"))).color(colors.accent));
                }
                ui.add_space(8.);
            });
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
            let (mut title, _) = markdown::cached_summary(p.ctx(), entry);
            if title.is_empty() {
                title = entry
                    .files
                    .first()
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| "Запись".to_owned());
            }
            let mut meta = list::date(entry.created_at);
            if entry.template {
                meta += "    Шаблон";
            }
            if !entry.files.is_empty() {
                meta += &format!("    {} {}", icon::PAPERCLIP, entry.files.len());
            }
            for tag in entry.tags.iter().take(4) {
                meta += &format!("    #{tag}");
            }
            (
                if entry.syntax.is_some() {
                    icon::CODE
                } else if entry.files.is_empty() {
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
    fn ocr_completion_does_not_change_the_note_being_previewed() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let mut finder = Finder {
            visible: true,
            query: "отчёт".into(),
            ..Default::default()
        };
        finder.update_results(&db, &[]);
        finder.image_indexed();
        assert!(finder.dirty);
        for body in ["отчёт 1", "отчёт 2"] {
            db.insert(&Draft {
                body: body.into(),
                ..Default::default()
            })
            .unwrap();
        }
        finder.update_results(&db, &[]);
        finder.step(1);
        finder.preview = true;
        finder.image_indexed();
        assert!(!finder.dirty && finder.preview);
        assert_eq!(finder.results[finder.selected].body, "отчёт 1");
    }

    #[test]
    fn only_shift_enter_requests_paste() {
        assert_eq!(enter_action(Modifiers::NONE), Some(Action::Open));
        assert_eq!(enter_action(Modifiers::CTRL), Some(Action::Copy));
        assert_eq!(enter_action(Modifiers::SHIFT), Some(Action::Paste));
        assert_eq!(enter_action(Modifiers::ALT | Modifiers::SHIFT), None);
        assert_eq!(enter_action(Modifiers::CTRL | Modifiers::SHIFT), None);
    }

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
    fn finder_can_mix_source_conditions_with_tag_completion() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let note = Draft {
            body: "Протокол #Отдел".into(),
            ..Draft::default()
        };
        let id = db
            .insert_captured(
                &note,
                &crate::store::CaptureSource {
                    app: "Google Chrome".into(),
                    title: "Заголовок #От".into(),
                    url: "https://docs.example.org/a".into(),
                },
            )
            .unwrap();
        db.insert(&note).unwrap();
        let tags = db.catalog().unwrap().tags;
        let mut finder = Finder {
            query: r#"source:"Заголовок #От"#.into(),
            ..Default::default()
        };
        finder.update_results(&db, &tags);
        assert!(finder.tags.is_empty());
        finder.query = r#"site:example.org app:"Google Chrome" про #от"#.into();
        finder.update_results(&db, &tags);
        assert_eq!(finder.tags, tags);
        finder.complete(&Context::default());
        finder.update_results(&db, &tags);
        assert_eq!(finder.results.len(), 1);
        assert_eq!(finder.results[0].id, id);
    }

    #[test]
    fn template_finder_prompts_only_on_opt_in_and_never_mutates_the_snippet() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let code = " ".repeat(1600) + "\n{{host}}::{{host}}:{{port}}\n";
        let id = db
            .insert(&Draft {
                body: code.clone(),
                snippet_title: "Сервер".into(),
                tags: vec!["snippets/text".into()],
                ..Default::default()
            })
            .unwrap();
        let ctx = Context::default();
        setup(&ctx);
        let mut thumbs = Thumbnails::default();
        let mut finder = Finder::default();
        let mut draw = |finder: &mut Finder, events| {
            if !finder.visible {
                finder.visible = true;
                finder.query = "Сервер".into();
                finder.update_results(&db, &[]);
            }
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 410.))),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                finder.draw(ctx, &db, &[], &mut thumbs, false);
            })
            .platform_output
            .commands
            .into_iter()
            .find_map(|cmd| {
                if let OutputCommand::CopyText(text) = cmd {
                    Some(text)
                } else {
                    None
                }
            })
        };
        let key = |key, modifiers| {
            [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key,
                    modifiers,
                    pressed,
                    physical_key: Some(key),
                    repeat: false,
                })
                .collect()
        };
        assert_eq!(
            draw(&mut finder, key(Key::Enter, Modifiers::CTRL)),
            Some(code.clone())
        );
        db.set_template(id, true).unwrap();
        assert!(draw(&mut finder, key(Key::Enter, Modifiers::SHIFT)).is_none());
        assert_eq!(
            finder.form.as_ref().unwrap().destination,
            Destination::Paste
        );
        assert!(draw(&mut finder, key(Key::Escape, Modifiers::NONE)).is_none());
        assert!(finder.visible && finder.form.is_none() && finder.query == "Сервер");
        assert!(draw(&mut finder, key(Key::Enter, Modifiers::CTRL)).is_none());
        draw(&mut finder, vec![Event::Text("old-value".into())]);
        finder.invalidate();
        assert!(draw(&mut finder, key(Key::Enter, Modifiers::NONE)).is_none());
        assert!(finder.visible && finder.form.is_none());
        draw(&mut finder, vec![]);
        assert!(draw(&mut finder, key(Key::Enter, Modifiers::CTRL)).is_none());
        assert!(draw(&mut finder, key(Key::Enter, Modifiers::NONE)).is_none());
        assert!(finder.form.is_some());
        draw(&mut finder, vec![Event::Text("host1".into())]);
        draw(&mut finder, key(Key::Tab, Modifiers::NONE));
        draw(&mut finder, vec![Event::Text("8080".into())]);
        assert_eq!(
            draw(&mut finder, key(Key::Enter, Modifiers::NONE)),
            Some(
                code.replace("{{host}}", "host1")
                    .replace("{{port}}", "8080")
            )
        );
        assert!(!finder.visible);
        assert_eq!(db.search("", false, 1).unwrap()[0].body, code);
    }

    #[test]
    fn named_snippets_show_their_name_but_copy_only_the_original_code() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let title = "Пример приветствия";
        let code = "  rule Hello {\n    condition: true\n}\n";
        db.insert(&Draft {
            snippet_title: title.into(),
            tags: vec!["snippets/yara".into()],
            body: code.into(),
            ..Draft::default()
        })
        .unwrap();
        let mut finder = Finder {
            visible: true,
            query: "привет".into(),
            ..Default::default()
        };
        finder.update_results(&db, &[]);
        let result = &mut finder.results[0];
        assert_eq!(
            markdown::entry_summary(result),
            (title.into(), "rule Hello { condition: true }".into())
        );
        let saved = std::mem::take(&mut result.snippet_title);
        assert_eq!(
            markdown::entry_summary(result),
            ("rule Hello {".into(), "condition: true }".into())
        );
        result.snippet_title = saved;
        let ctx = Context::default();
        setup(&ctx);
        let mut thumbs = Thumbnails::default();
        let mut draw = |finder: &mut Finder, events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 410.))),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                finder.draw(ctx, &db, &[], &mut thumbs, false);
            })
        };
        for preview in [false, true] {
            finder.preview = preview;
            let output = draw(&mut finder, vec![]);
            assert!(output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(label) if label.galley.text() == title)));
        }
        let copied = draw(
            &mut finder,
            vec![Event::Key {
                key: Key::Enter,
                modifiers: Modifiers::CTRL,
                physical_key: None,
                pressed: true,
                repeat: false,
            }],
        );
        assert!(copied
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if text == code)));
    }

    #[test]
    fn keyboard_picks_result_by_id_and_copy_leaves_library_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let body = |n| format!("Задача {n}\n{}\nКонец {n}", "текст ".repeat(240));
        for n in 1..=8 {
            db.insert(&Draft {
                body: body(n),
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
        assert!(finder.results.iter().all(|row| !row.has_full_body()));
        let (result, _) = key(&mut finder, Key::Tab, Modifiers::NONE, false);
        assert!(finder.preview && result.is_none() && finder.visible());
        assert_eq!(finder.query, "зад");
        assert_eq!(finder.results[7].body, body(1));
        key(&mut finder, Key::ArrowDown, Modifiers::NONE, false);
        assert!(finder.preview && finder.selected == 0);
        assert_eq!(finder.results[0].body, body(8));
        assert!(finder.results[1..].iter().all(|row| !row.has_full_body()));
        key(&mut finder, Key::Tab, Modifiers::NONE, false);
        assert!(!finder.preview && finder.visible());
        assert!(finder.results.iter().all(|row| !row.has_full_body()));
        key(&mut finder, Key::ArrowUp, Modifiers::NONE, false);
        key(&mut finder, Key::Tab, Modifiers::NONE, false);
        key(&mut finder, Key::Escape, Modifiers::NONE, false);
        assert!(!finder.preview && finder.visible() && finder.selected == 7);
        let (ignored, _) = key(
            &mut finder,
            Key::Enter,
            Modifiers::CTRL | Modifiers::SHIFT,
            false,
        );
        assert!(ignored.is_none() && finder.visible());
        let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, false);
        assert_eq!(result, Some(FinderChoice::Entry("зад".to_owned(), 1)));
        assert!(!finder.visible());
        finder.visible = true;
        finder.query = "ext:log задача".to_owned();
        let (result, _) = key(
            &mut finder,
            Key::F,
            Modifiers::CTRL | Modifiers::SHIFT,
            false,
        );
        assert_eq!(result, Some(FinderChoice::Search("ext:log задача".into())));
        assert!(!finder.visible());
        finder.visible = true;
        finder.query = "задача".to_owned();
        finder.invalidate();
        let (result, _) = key(&mut finder, Key::Enter, Modifiers::NONE, true);
        assert!(result.is_none() && finder.visible() && finder.error.is_some());
        key(&mut finder, Key::Tab, Modifiers::NONE, true);
        assert!(finder.preview);
        let (result, copied) = key(&mut finder, Key::Enter, Modifiers::CTRL, true);
        assert!(!finder.visible() && result.is_none());
        assert!(copied
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if *text == body(8))));
        // Direct copy without opening a preview must also read the entire note.
        finder.visible = true;
        finder.query = "задача".into();
        finder.invalidate();
        let (_, copied) = key(&mut finder, Key::Enter, Modifiers::CTRL, false);
        assert!(copied
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, OutputCommand::CopyText(text) if *text == body(8))));
        // A stale search hit must never copy the abbreviated row as a fallback.
        finder.visible = true;
        finder.query = "задача".into();
        finder.update_results(&db, &[]);
        finder.results[0].id = i64::MAX;
        let (_, failed) = key(&mut finder, Key::Enter, Modifiers::CTRL, false);
        assert!(finder.visible() && finder.error.is_some());
        assert!(!failed
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, OutputCommand::CopyText(_))));
    }
}
