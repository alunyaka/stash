//! Global search owns its own query and selection. Showing or dismissing it
//! must not disturb the library, a pending edit, or the quick note.
mod bar;
mod preview;
mod query;
mod rows;

use super::templates::{Destination, Form, Outcome, Prepared};
use super::*;
use crate::store::{Entry, Filter, Store};

const WIDTH: f32 = 646.;
const BAR: f32 = 75.;
const ROW: f32 = 69.;
const TAG_ROW: f32 = 54.;
const VISIBLE_ROWS: usize = 4;
const PREVIEW: f32 = 284.;
const FOOTER: f32 = 66.;
const GUTTER: f32 = 10.;
pub(crate) const EXPANDED: f32 = BAR + ROW * VISIBLE_ROWS as f32 + 2. * GUTTER + FOOTER;
const LIMIT: usize = 24;

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Open,
    Previous,
    Next,
    Advanced,
    Toggle,
    Dismiss,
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
    File(i64, usize),
}

#[derive(Default)]
pub struct Finder {
    visible: bool,
    activate: bool,
    query: String,
    filters: Vec<String>,
    suggestions: Option<query::Suggestions>,
    dirty: bool,
    tags: Vec<(String, usize)>,
    results: Vec<Entry>,
    hits: Vec<query::Hit>,
    file_preview: Option<files::Preview>,
    selected: usize,
    reveal: bool,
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

    pub(crate) fn in_preview(&self) -> bool {
        self.preview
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
        self.suggestions = None;
        self.dirty = self.visible;
    }

    // Preserve the target of copy and paste while OCR indexes old screenshots.
    // A query with no matches can safely show its first result immediately.
    #[cfg(any(windows, test))]
    pub(crate) fn image_indexed(&mut self) {
        if self.visible && self.len() == 0 && !self.empty() {
            self.invalidate();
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
            || (escape && !self.preview && self.form.is_none() && self.prefix().is_none())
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
            if !self.preview {
                self.cancel_prefix(ctx);
            }
            self.error = None;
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
        let mut action = if up {
            Some(Action::Previous)
        } else if down {
            Some(Action::Next)
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::F)) {
            Some(Action::Advanced)
        } else if tab {
            Some(Action::Toggle)
        } else {
            action
        };
        if self.query.trim().is_empty()
            && !self.filters.is_empty()
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace))
        {
            self.filters.pop();
            self.query.clear();
            self.dirty = true;
        }
        CentralPanel::default()
            .frame(popup_frame(ctx, colors).inner_margin(Margin::symmetric(9, 0)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(8., 0.);
                action = self.header(ui, tags, colors).or(action.take());
                let scroll = std::mem::take(&mut self.reveal) || self.dirty || escape;
                if self.dirty {
                    // Never paste an unseen match when the results have just changed.
                    if action == Some(Action::Paste) {
                        action = None;
                    }
                    self.update_results(db, tags);
                    ctx.request_repaint();
                }
                if self.empty() && self.error.is_none() {
                    return;
                }
                bar::divider(ui, colors);
                if self.preview && self.error.is_none() && !self.load_selection(db) {
                    action = None;
                }
                if self.len() == 0 || self.error.is_some() {
                    bar::empty_state(ui, colors, self.error.as_deref());
                    return;
                }
                if self.preview {
                    Frame::new()
                        .inner_margin(Margin::symmetric(13, 0))
                        .show(ui, |ui| {
                            self.preview_note(ui, thumbs, colors);
                        });
                } else if let Some(i) = self.list(ui, thumbs, colors, scroll) {
                    self.selected = i;
                    action = Some(Action::Open);
                }
                bar::divider(ui, colors);
                Frame::new()
                    .inner_margin(Margin::symmetric(13, 0))
                    .show(ui, |ui| {
                        action = self.footer(ui, colors).or(action.take());
                    });
            });
        if let Some(action) = action {
            if let Some(choice) = self.apply(ctx, db, action, blocked) {
                self.dismiss(ctx);
                return Some(choice);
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

    fn list(
        &self,
        ui: &mut Ui,
        thumbs: &mut Thumbnails,
        c: Palette,
        scroll: bool,
    ) -> Option<usize> {
        let height = self.row_height();
        ui.add_space(GUTTER);
        let mut choice = None;
        ScrollArea::vertical()
            .id_salt("finder-results")
            .max_height(VISIBLE_ROWS as f32 * height)
            .min_scrolled_height(height)
            .auto_shrink([false, true])
            .show_rows(ui, height, self.len(), |ui, visible| {
                if scroll {
                    let offset = (self.selected as f32 - visible.start as f32) * height;
                    let top = ui.max_rect().left_top() + vec2(0., offset);
                    ui.scroll_to_rect(
                        Rect::from_min_size(top, vec2(ui.available_width(), height)),
                        None,
                    );
                }
                for i in visible {
                    let (area, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    let selected = self.selected == i;
                    if response.clicked() {
                        choice = Some(i);
                    }
                    if !ui.is_rect_visible(area) {
                        continue;
                    }
                    if selected || response.hovered() {
                        let fill = if selected && response.hovered() {
                            theme::mix(c.selected, c.accent, 6)
                        } else if selected {
                            c.selected
                        } else {
                            c.hover
                        };
                        ui.painter()
                            .rect_filled(area.shrink2(vec2(0., 1.)), 11, fill);
                    }
                    self.row(ui, area, i, thumbs, c);
                }
            });
        ui.add_space(GUTTER);
        choice
    }

    fn apply(
        &mut self,
        ctx: &Context,
        db: &Store,
        action: Action,
        blocked: bool,
    ) -> Option<FinderChoice> {
        match action {
            Action::Dismiss => self.dismiss(ctx),
            Action::Previous | Action::Next => {
                self.step(if action == Action::Previous { -1 } else { 1 });
                self.error = None;
                if self.preview {
                    self.load_selection(db);
                }
                self.reveal = true;
            }
            Action::Advanced if !blocked => {
                return Some(FinderChoice::Search(self.search_text().trim().to_owned()));
            }
            Action::Advanced => {
                self.error = Some("Сначала завершите правки в библиотеке Stash".into())
            }
            _ if !self.tags.is_empty() => self.complete(ctx),
            _ if self.hits.is_empty() => {}
            Action::Toggle | Action::Open if !self.preview => {
                self.error = None;
                self.preview = self.load_selection(db);
            }
            Action::Toggle => {
                self.preview = false;
                self.error = None;
                self.reveal = true;
            }
            Action::Open if blocked => {
                self.error = Some("Сначала завершите правки в библиотеке Stash".into())
            }
            Action::Open => {
                let entry = self.result(self.selected)?;
                return Some(if let Some(index) = self.file_index(self.selected) {
                    FinderChoice::File(entry.id, index)
                } else {
                    FinderChoice::Entry(self.search_text().trim().to_owned(), entry.id)
                });
            }
            Action::Copy | Action::Paste => {
                if self.load_selection(db) {
                    let entry = self.result(self.selected)?;
                    let destination = if action == Action::Paste {
                        Destination::Paste
                    } else {
                        Destination::Copy
                    };
                    if self.file_index(self.selected).is_none()
                        && entry.template
                        && !entry.body.is_empty()
                    {
                        match Form::prepare(&entry.body, &entry.snippet_title, destination) {
                            Ok(Prepared::Ask(form)) => self.form = Some(form),
                            Ok(Prepared::Ready(text)) => self.deliver(ctx, destination, Some(text)),
                            Err(message) => self.error = Some(message.into()),
                        }
                    } else {
                        self.deliver(ctx, destination, None);
                    }
                }
            }
        }
        ctx.request_repaint();
        None
    }

    fn content(&self) -> Option<(&str, &[crate::store::Attachment])> {
        let entry = self.result(self.selected)?;
        if let Some(index) = self.file_index(self.selected) {
            return Some(("", std::slice::from_ref(entry.files.get(index)?)));
        }
        Some((&entry.body, &entry.files))
    }

    fn deliver(&mut self, ctx: &Context, destination: Destination, rendered: Option<String>) {
        let Some((body, files)) = self.content() else {
            return;
        };
        #[cfg(windows)]
        if destination == Destination::Paste {
            match crate::desktop::PasteRequest::start(body, files, self.native.as_ref(), rendered) {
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
        } else if let Err(message) = crate::app::copy_content(ctx, body, files) {
            self.error = Some(message.into());
            return;
        }
        self.dismiss(ctx);
    }
}

#[cfg(test)]
mod tests;
