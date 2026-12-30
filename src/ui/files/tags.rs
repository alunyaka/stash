//! Only explicit labels are editable here. Other attachments stay untouched.
use super::*;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub struct FileTags {
    item: Arc<GalleryItem>,
    input: String,
    focus: bool,
    error: Option<String>,
}

pub(super) fn summary(item: &GalleryItem) -> String {
    item.tags
        .iter()
        .map(|s| format!("#{s}"))
        .collect::<Vec<_>>()
        .join("  ")
}

impl FileTags {
    pub(super) fn new(item: &GalleryItem) -> Self {
        let mut input = summary(item);
        if !input.is_empty() {
            input.push(' ');
        }
        Self {
            item: Arc::new(item.clone()),
            input,
            focus: true,
            error: None,
        }
    }

    pub(in crate::ui) fn show(mut self, app: &mut App, ctx: &Context) {
        let c = palette(ctx);
        let mut apply = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("file-tags"))
            .frame(border(c).corner_radius(14).inner_margin(20))
            .show(ctx, |ui| {
                ui.set_width(408.);
                ui.label(bold("Теги файла", 20.));
                ui.add(Label::new(small(&self.item.file.name).color(c.muted)).truncate())
                    .on_hover_text(&self.item.file.name);
                ui.add_space(5.);
                let id = Id::new("file-tag-input");
                if self.focus {
                    text_edit::TextEditState::default().store(ctx, id);
                }
                let active = self.focus || ctx.memory(|m| m.has_focus(id));
                let field = Frame::new()
                    .stroke(Stroke::new(1_f32, if active { c.accent } else { c.line }))
                    .inner_margin(Margin::symmetric(10, 5))
                    .corner_radius(9)
                    .show(ui, |ui| {
                        // Task tag completion excludes both reserved type roots.
                        suggest::tags(
                            ui,
                            id,
                            &mut self.input,
                            ui.available_width(),
                            &app.catalog.tags,
                            true,
                        )
                    })
                    .inner;
                if self.focus {
                    field.request_focus();
                    self.focus = ui.is_sizing_pass();
                }
                if field.changed() {
                    self.error = None;
                }
                if let Some(error) = &self.error {
                    ui.label(small(error).color(c.red));
                } else {
                    ui.label(
                        small("Теги записи и других вложений останутся без изменений.")
                            .color(c.muted),
                    );
                }
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    if !self.input.trim().is_empty() && compact_button(ui, "Убрать все").clicked()
                    {
                        self.input.clear();
                        self.focus = true;
                        self.error = None;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        apply = primary(ui, "Применить").clicked();
                        cancel = button(ui, "Отмена").clicked();
                    });
                });
                apply |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
        if cancel || modal.should_close() {
            app.confirm = None;
            return;
        }
        if apply {
            match app.set_file_tags(&self.item, &self.input) {
                Ok(()) => {
                    app.confirm = None;
                    ctx.request_repaint();
                    return;
                }
                Err(error) => {
                    self.error = Some(format!("{error:#}"));
                    self.focus = true;
                }
            }
        }
        app.confirm = Some(Confirm::FileTags(self));
    }
}
