//! Local text tools. A worker only receives a snapshot and cannot write back.
//! Replacement is always an explicit edit in the original draft.
mod convert;
use super::*;
pub(crate) use convert::Op;
use eframe::egui::text::{CCursor, CCursorRange};
use std::{
    ops::Range,
    sync::{Arc, OnceLock},
    time::Duration,
};

type Reply = Arc<OnceLock<Result<String, String>>>;

pub(crate) struct Dialog {
    source: Arc<str>,
    label: &'static str,
    editor: Option<Editor>,
    op: Op,
    pattern: String,
    replacement: String,
    focus_pattern: bool,
    pending: Option<Instant>,
    worker: Option<Reply>,
}

struct Editor {
    field: Id,
    entry: Option<i64>,
    range: Range<usize>,
    whole: bool,
}

impl Editor {
    fn capture<'a>(app: &'a App, ctx: &Context) -> (Self, &'a str) {
        let (body, field, entry) = match &app.edit {
            Some(e) => (&e.draft.body, Id::new("edit-body"), Some(e.original.id)),
            None => (&app.draft.body, Id::new("draft"), None),
        };
        let selection = TextEdit::load_state(ctx, field)
            .and_then(|s| s.cursor.char_range())
            .filter(|r| r.primary.index != r.secondary.index);
        let range = selection.map_or(0..body.len(), |r| {
            let [start, end] = r.sorted();
            body.byte_index_from_char_index(start.index)..body.byte_index_from_char_index(end.index)
        });
        let source = &body[range.clone()];
        (
            Self {
                field,
                entry,
                range,
                whole: selection.is_none(),
            },
            source,
        )
    }

    fn replace(&self, app: &mut App, ctx: &Context, source: &str, value: &str) {
        if app.page != Page::Compose || app.edit.as_ref().map(|e| e.original.id) != self.entry {
            return;
        }
        let body = &mut app.active_draft().body;
        if body.get(self.range.clone()) != Some(source)
            || (self.whole && body.len() != source.len())
        {
            app.say("Текст изменился. Откройте преобразование заново");
            return;
        }
        let start = body[..self.range.start].chars().count();
        let selection = |s: &str| {
            CCursorRange::two(CCursor::new(start), CCursor::new(start + s.chars().count()))
        };
        let mut state = TextEdit::load_state(ctx, self.field).unwrap_or_default();
        let mut undo = state.undoer();
        undo.add_undo(&(selection(source), body.clone()));
        body.replace_range(self.range.clone(), value);
        let cursor = selection(value);
        state.set_undoer(undo);
        state.cursor.set_char_range(Some(cursor));
        state.store(ctx, self.field);
        app.draft_changed();
    }
}

fn request_id() -> Id {
    Id::new("transform-selection")
}

pub(crate) fn menu(ui: &mut Ui, text: &str) {
    if ui
        .button(format!("{}   Преобразовать текст…", icon::MAGIC_WAND))
        .clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(request_id(), text.to_owned()));
        ui.close_menu();
    }
}

pub(super) fn available(app: &App) -> bool {
    match app.page {
        Page::Compose => !app
            .edit
            .as_ref()
            .map_or(&app.draft, |e| &e.draft)
            .body
            .is_empty(),
        Page::List | Page::Detail => {
            app.selection.is_none()
                && app
                    .rows
                    .get(app.selected)
                    .is_some_and(|row| !row.body.is_empty())
        }
        Page::Files => app
            .file_browser
            .preview
            .as_ref()
            .and_then(|p| p.page_text())
            .is_some(),
        _ => false,
    }
}

pub(super) fn open(app: &mut App, ctx: &Context, op: Option<Op>, selection: Option<String>) {
    let (editor, text, label) = match app.page {
        Page::Compose => {
            let (editor, text) = Editor::capture(app, ctx);
            if selection.as_deref().is_some_and(|s| s != text) {
                app.say("Выделите фрагмент заново");
                return;
            }
            let label = if editor.whole {
                "Весь текст"
            } else {
                "Выделение"
            };
            (Some(editor), text, label)
        }
        _ if selection.is_some() => (None, selection.as_deref().unwrap(), "Выделение"),
        Page::List | Page::Detail => {
            let Some(row) = app.rows.get(app.selected) else {
                return;
            };
            (None, row.body.as_str(), "Весь текст")
        }
        Page::Files => {
            let Some(page) = app
                .file_browser
                .preview
                .as_ref()
                .and_then(|p| p.page_text())
            else {
                return;
            };
            (None, page, "Страница файла")
        }
        _ => return,
    };
    if text.is_empty() || text.len() > convert::MAX_INPUT {
        app.say("Выделите фрагмент до 2 МБ");
        return;
    }
    let op = op.unwrap_or_else(|| Op::guess(text));
    app.transform = Some(Dialog {
        editor,
        source: Arc::from(text),
        label,
        op,
        pattern: String::new(),
        replacement: String::new(),
        focus_pattern: op == Op::Regex,
        pending: Some(Instant::now()),
        worker: None,
    });
    ctx.request_repaint();
}

impl Dialog {
    pub(crate) fn result(&self) -> Option<&Result<String, String>> {
        self.worker
            .as_ref()?
            .get()
            .filter(|_| self.pending.is_none())
    }

    // At most one job per dialog, with a short debounce for regex typing.
    fn process(&mut self, ctx: &Context) {
        let Some(deadline) = self.pending else {
            return;
        };
        if self
            .worker
            .as_ref()
            .is_some_and(|reply| reply.get().is_none())
        {
            return;
        }
        if let Some(wait) = deadline.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(wait);
            return;
        }
        self.pending = None;
        let slot = Reply::default();
        let reply = slot.clone();
        let (op, source, pattern, replacement) = (
            self.op,
            self.source.clone(),
            self.pattern.clone(),
            self.replacement.clone(),
        );
        let ctx = ctx.clone();
        let thread = std::thread::Builder::new()
            .name("stash-transform".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| op.apply(&source, &pattern, &replacement))
                    .map_err(|_| "Не удалось преобразовать текст".to_string())
                    .and_then(|v| v.map_err(|e| e.to_string()));
                let _ = reply.set(result);
                ctx.request_repaint();
            });
        if thread.is_err() {
            let _ = slot.set(Err("Не удалось запустить обработку".to_string()));
        }
        self.worker = Some(slot);
    }

    fn controls(&mut self, ui: &mut Ui, c: Palette) {
        let op = self.op;
        ComboBox::from_id_salt("transform-operation")
            .selected_text(self.op.title())
            .width(ui.available_width())
            .height(340.)
            .show_ui(ui, |ui| {
                for &option in Op::ALL {
                    ui.selectable_value(&mut self.op, option, option.title());
                }
            });
        if self.op != op {
            self.pending = Some(Instant::now());
            self.focus_pattern = self.op == Op::Regex;
        }
        match self.op {
            Op::Regex => {
                let field = ui.add(
                    TextEdit::singleline(&mut self.pattern)
                        .desired_width(f32::INFINITY)
                        .hint_text("Найти по регулярному выражению"),
                );
                if self.focus_pattern {
                    field.request_focus();
                    self.focus_pattern = false;
                }
                let replacement = ui.add(
                    TextEdit::singleline(&mut self.replacement)
                        .desired_width(f32::INFINITY)
                        .hint_text("Заменить на…   ·   $1, ${name}   ·   Пусто — удалить"),
                );
                if field.changed() || replacement.changed() {
                    self.pending = Some(Instant::now() + Duration::from_millis(160));
                }
            }
            Op::UnixDate => {
                ui.label(small("12 и более цифр — миллисекунды, иначе секунды").color(c.muted));
            }
            Op::DateUnix => {
                ui.label(
                    small("Без часового пояса — UTC. С долями секунды — миллисекунды")
                        .color(c.muted),
                );
            }
            _ => {}
        }
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    if let Some(text) = ctx.data_mut(|d| d.remove_temp::<String>(request_id())) {
        open(app, ctx, None, Some(text));
    }
    let Some(mut dialog) = app.transform.take() else {
        return;
    };
    let c = palette(ctx);
    // The palette may still own the top modal layer on the first frame.
    let mut close = !ctx.memory(|m| m.any_popup_open())
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let mut copy = false;
    let mut replace = false;
    let modal = Modal::new(Id::new("transform"))
        .frame(border(c).corner_radius(17).inner_margin(16))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 70.).clamp(290., 660.));
            ui.spacing_mut().item_spacing.y = 8.;
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::MAGIC_WAND).size(20.).color(c.accent));
                ui.label(bold("Преобразовать текст", 18.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close |= tool(ui, icon::X, "Закрыть  (Esc)", c.muted).clicked();
                });
            });
            ui.horizontal(|ui| {
                ui.label(small(dialog.label).color(c.accent));
                let source = dialog
                    .source
                    .chars()
                    .take(120)
                    .collect::<String>()
                    .replace(['\r', '\n'], " ");
                ui.add(Label::new(small(source).color(c.muted)).truncate());
            });
            let (replace_key, copy_key) = ctx.input_mut(|i| {
                (
                    i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Enter),
                    i.consume_key(Modifiers::CTRL, Key::Enter),
                )
            });
            dialog.controls(ui, c);
            dialog.process(ctx);
            let result = dialog.result();
            ui.separator();
            let height = (ctx.screen_rect().height() - 340.).clamp(76., 350.);
            ScrollArea::both()
                .id_salt(("transform-preview", dialog.op.title()))
                .auto_shrink([false, false])
                .max_height(height)
                .show(ui, |ui| match result {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(message)) => {
                        ui.colored_label(c.red, message);
                    }
                    Some(Ok(s)) if s.is_empty() => {
                        ui.label(small("Пустая строка").color(c.muted));
                    }
                    Some(Ok(s)) => {
                        let end = s.char_indices().nth(8192).map_or(s.len(), |(i, _)| i);
                        ui.add(
                            Label::new(RichText::new(&s[..end]).font(fonts::code(ctx, 14.)))
                                .extend()
                                .selectable(true),
                        );
                    }
                });
            ui.separator();
            let value = result.and_then(|v| v.as_deref().ok());
            if value.is_some_and(|s| s.chars().take(8193).count() > 8192) {
                ui.label(
                    small("Показано начало. Действия применяются ко всему результату")
                        .color(c.muted),
                );
            }
            ui.horizontal_wrapped(|ui| {
                copy = ui
                    .add_enabled_ui(value.is_some_and(|s| !s.is_empty()), |ui| {
                        primary(ui, "Скопировать")
                            .on_hover_text("Ctrl+Enter")
                            .clicked()
                            || copy_key && ui.is_enabled()
                    })
                    .inner;
                if let Some(target) = &dialog.editor {
                    let title = if target.whole {
                        "Заменить весь текст"
                    } else {
                        "Заменить выделение"
                    };
                    replace = ui
                        .add_enabled_ui(value.is_some_and(|s| s != &*dialog.source), |ui| {
                            button(ui, title)
                                .on_hover_text("Ctrl+Shift+Enter   ·   Отмена через Ctrl+Z")
                                .clicked()
                                || replace_key && ui.is_enabled()
                        })
                        .inner;
                }
                close |= button(ui, "Отмена").clicked();
            });
            if ui.available_width() >= 500. {
                let keys = if dialog.editor.is_some() {
                    "Ctrl+Enter  Копировать    Ctrl+Shift+Enter  Заменить    Esc  Закрыть"
                } else {
                    "Ctrl+Enter  Копировать    Esc  Закрыть"
                };
                ui.label(small(keys).color(c.muted));
            }
        });
    if let Some(Ok(value)) = dialog.result() {
        if copy {
            ctx.copy_text(value.clone());
            app.say("Результат скопирован");
            close = true;
        } else if replace {
            if let Some(target) = &dialog.editor {
                target.replace(app, ctx, &dialog.source, value);
                close = true;
            }
        }
    }
    if close || modal.should_close() {
        if let Some(target) = dialog.editor {
            app.focus = true;
            ctx.memory_mut(|m| m.request_focus(target.field));
        }
        ctx.request_repaint();
    } else {
        app.transform = Some(dialog);
    }
}
