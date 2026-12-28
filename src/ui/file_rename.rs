//! Rename a logical attachment, keeping the extension and internal path fixed.
use super::*;
use crate::store::{valid_file_name, Attachment};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Eq)]
pub struct FileRename {
    pub id: i64,
    pub position: usize,
    pub path: PathBuf,
    original: String,
    stem: String,
    focus: bool,
    error: Option<String>,
}

impl FileRename {
    pub(crate) fn new(id: i64, position: usize, file: &Attachment) -> Self {
        let stem = Path::new(&file.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file.name);
        Self {
            id,
            position,
            path: file.path.clone(),
            original: file.name.clone(),
            stem: stem.to_owned(),
            focus: true,
            error: None,
        }
    }

    fn proposed(&self, suffix: &str) -> anyhow::Result<String> {
        anyhow::ensure!(!self.stem.trim().is_empty(), "Введите имя файла");
        let name = format!("{}{suffix}", self.stem);
        valid_file_name(&name)?;
        anyhow::ensure!(
            Path::new(&name).extension() == Path::new(&self.original).extension(),
            "У этого файла нет расширения. Укажите имя без расширения."
        );
        Ok(name)
    }

    pub(super) fn show(mut self, app: &mut App, ctx: &Context) {
        let c = palette(ctx);
        let mut apply = None;
        let mut cancel = false;
        let suffix = Path::new(&self.original)
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy()))
            .unwrap_or_default();
        let response = Modal::new(Id::new("rename-file"))
            .frame(border(c).corner_radius(14).inner_margin(20))
            .show(ctx, |ui| {
                ui.set_width(400.);
                ui.label(bold("Переименовать файл", 20.));
                ui.add(Label::new(small(&self.original).color(c.muted)).truncate())
                    .on_hover_text(&self.original);
                let id = Id::new("file-name");
                if self.focus {
                    let mut state = text_edit::TextEditState::default();
                    state.cursor.set_char_range(Some(text::CCursorRange::two(
                        text::CCursor::new(0),
                        text::CCursor::new(self.stem.chars().count()),
                    )));
                    state.store(ctx, id);
                }
                let active = self.focus || ctx.memory(|m| m.has_focus(id));
                let field = Frame::new()
                    .stroke(Stroke::new(1_f32, if active { c.accent } else { c.line }))
                    .corner_radius(9)
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut width = ui.available_width();
                            if !suffix.is_empty() {
                                let label = ui.painter().layout_no_wrap(
                                    suffix.clone(),
                                    FontId::proportional(15.),
                                    c.muted,
                                );
                                width -=
                                    label.size().x.min(112.) + ui.spacing().item_spacing.x + 4.;
                            }
                            let input = ui.add(
                                TextEdit::singleline(&mut self.stem)
                                    .id(id)
                                    .margin(Margin::ZERO)
                                    .frame(false)
                                    .hint_text("Новое имя")
                                    .desired_width(width),
                            );
                            if !suffix.is_empty() {
                                ui.add(
                                    Label::new(RichText::new(&suffix).color(c.muted)).truncate(),
                                )
                                .on_hover_text(&suffix);
                            }
                            input
                        })
                        .inner
                    })
                    .inner;
                if self.focus {
                    field.request_focus();
                    self.focus = ui.is_sizing_pass();
                }
                if field.changed() {
                    self.error = None;
                }
                let proposal = self.proposed(&suffix);
                let enabled = proposal.as_ref().is_ok_and(|name| *name != self.original);
                if let Some(error) = self.error.as_ref() {
                    ui.label(small(error).color(c.red));
                } else if let Err(error) = &proposal {
                    ui.label(small(error.to_string()).color(c.red));
                } else {
                    ui.label(
                        small("Имя изменится в Stash. Исходный файл останется без изменений.")
                            .color(c.muted),
                    );
                }
                ui.add_space(4.);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 35.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        let save = ui
                            .add_enabled_ui(enabled, |ui| primary(ui, "Переименовать"))
                            .inner
                            .clicked();
                        cancel = button(ui, "Отмена").clicked();
                        let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                        if enabled && (enter || save) {
                            apply = proposal.ok();
                        } else if enter {
                            field.request_focus();
                        }
                    },
                );
            });
        if cancel || response.should_close() {
            app.confirm = None;
            return;
        }
        if let Some(name) = apply {
            match app.rename_file(&self, &name) {
                Ok(()) => {
                    app.confirm = None;
                    ctx.request_repaint();
                    return;
                }
                Err(err) => {
                    self.error = Some(format!("{err:#}"));
                    self.focus = true;
                }
            }
        }
        app.confirm = Some(Confirm::RenameFile(self));
    }
}
